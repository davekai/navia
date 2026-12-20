
use std::sync::{Condvar, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use tokio::sync::Notify;

use crate::error::{Error, Result};

pub(crate) const FIRST_ANSWER_WAIT: Duration = Duration::from_secs(5);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum State {
    Unchecked,
    Accepted,
    Refused,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Verdict {
    Accepted,
    Refused,
    Unknown,
}

impl Verdict {
    pub(crate) fn of<T>(result: &Result<T>) -> Self {
        match result {
            Ok(_) => Verdict::Accepted,
            Err(e) if e.refuses_login() => Verdict::Refused,
            Err(_) => Verdict::Unknown,
        }
    }
}

struct Gate {
    state: State,
    checking_since: Option<Instant>,
}

pub(crate) struct LoginGate {
    gate: Mutex<Gate>,
    turned: Notify,
    turned_blocking: Condvar,
}

impl Default for LoginGate {
    fn default() -> Self {
        Self { gate: Mutex::new(Gate { state: State::Unchecked, checking_since: None }), turned: Notify::new(), turned_blocking: Condvar::new() }
    }
}

impl LoginGate {
    fn lock(&self) -> MutexGuard<'_, Gate> {
        self.gate.lock().expect("login gate")
    }

    pub(crate) fn refused(&self) -> bool {
        self.lock().state == State::Refused
    }

    /// lets one request check a refused login again, for a retry someone asked for. one check
    /// can't trip the server's lockout, and a refusal latches again.
    pub(crate) fn recheck(&self) {
        let mut gate = self.lock();
        if gate.state == State::Refused {
            *gate = Gate { state: State::Unchecked, checking_since: None };
        }
    }

    pub(crate) fn check(&self, endpoint: &str) -> Result<()> {
        if self.refused() { Err(refused(endpoint)) } else { Ok(()) }
    }

    fn decide(gate: &mut Gate, endpoint: &str) -> Result<Option<Duration>> {
        match gate.state {
            State::Accepted => Ok(None),
            State::Refused => Err(refused(endpoint)),
            State::Unchecked => match gate.checking_since {
                None => {
                    gate.checking_since = Some(Instant::now());
                    Ok(None)
                }
                Some(at) => match FIRST_ANSWER_WAIT.checked_sub(at.elapsed()) {
                    Some(left) if !left.is_zero() => Ok(Some(left)),
                    _ => {
                        gate.state = State::Accepted;
                        Ok(None)
                    }
                },
            },
        }
    }

    pub(crate) async fn turn(&self, endpoint: &str) -> Result<()> {
        loop {
            let turned = self.turned.notified();
            tokio::pin!(turned);
            turned.as_mut().enable();
            let wait = Self::decide(&mut self.lock(), endpoint)?;
            match wait {
                None => return Ok(()),
                Some(left) => {
                    let _ = tokio::time::timeout(left, turned).await;
                }
            }
        }
    }

    pub(crate) fn turn_blocking(&self, endpoint: &str) -> Result<()> {
        let mut gate = self.lock();
        loop {
            match Self::decide(&mut gate, endpoint)? {
                None => return Ok(()),
                Some(left) => gate = self.turned_blocking.wait_timeout(gate, left).expect("login gate").0,
            }
        }
    }

    /// a refusal from `/auth/login`. a proxy can answer there in the server's place, so it says nothing about a login the
    /// server has accepted itself.
    pub(crate) fn refused_natively(&self) {
        if self.lock().state != State::Accepted {
            self.settle(Verdict::Refused);
        }
    }

    pub(crate) fn settle(&self, verdict: Verdict) {
        {
            let mut gate = self.lock();
            match verdict {
                Verdict::Refused if gate.state != State::Refused => {
                    gate.state = State::Refused;
                    tracing::warn!("the server refused this login, nothing more is sent with it");
                }
                Verdict::Accepted if gate.state == State::Unchecked => gate.state = State::Accepted,
                Verdict::Unknown if gate.state == State::Unchecked => gate.checking_since = None,
                _ => return,
            }
        }
        self.turned.notify_waiters();
        self.turned_blocking.notify_all();
    }
}

fn refused(endpoint: &str) -> Error {
    Error::LoginRefused { endpoint: endpoint.to_string() }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn waiting_requests_learn_the_first_answer() {
        let gate = std::sync::Arc::new(LoginGate::default());
        gate.turn("ping").await.unwrap();
        let waiter = tokio::spawn({
            let gate = gate.clone();
            async move { gate.turn("getCoverArt").await }
        });
        tokio::time::sleep(Duration::from_millis(50)).await;
        assert!(!waiter.is_finished(), "a second request waits while the first checks the login");
        gate.settle(Verdict::Refused);
        assert!(matches!(waiter.await.unwrap(), Err(Error::LoginRefused { .. })));
        assert!(matches!(gate.turn_blocking("stream"), Err(Error::LoginRefused { .. })));
    }

    #[tokio::test]
    async fn an_unknown_answer_lets_the_next_request_check() {
        let gate = std::sync::Arc::new(LoginGate::default());
        gate.turn("ping").await.unwrap();
        let waiter = tokio::spawn({
            let gate = gate.clone();
            async move { gate.turn("getAlbum").await }
        });
        tokio::time::sleep(Duration::from_millis(50)).await;
        gate.settle(Verdict::Unknown);
        waiter.await.unwrap().unwrap();
        assert!(gate.lock().checking_since.is_some(), "the waiter is now the one checking");
        gate.settle(Verdict::Accepted);
        gate.turn("getAlbum").await.unwrap();
        gate.settle(Verdict::Refused);
        assert!(gate.refused(), "a refusal after an acceptance (a changed password) still holds");
    }

    #[tokio::test]
    async fn a_recheck_sends_one_request_and_a_refusal_latches_again() {
        let gate = std::sync::Arc::new(LoginGate::default());
        gate.settle(Verdict::Refused);
        gate.recheck();
        gate.turn("ping").await.unwrap();
        let waiter = tokio::spawn({
            let gate = gate.clone();
            async move { gate.turn("getAlbum").await }
        });
        tokio::time::sleep(Duration::from_millis(50)).await;
        assert!(!waiter.is_finished(), "only the recheck goes out");
        gate.settle(Verdict::Refused);
        assert!(matches!(waiter.await.unwrap(), Err(Error::LoginRefused { .. })));
    }
}
