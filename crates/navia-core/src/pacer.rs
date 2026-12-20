//! requests to a public service, spaced at least a pace apart across every caller.

use std::time::Duration;

use tokio::time::Instant;

pub(crate) struct Pacer {
    next: tokio::sync::Mutex<Instant>,
    pub(crate) pace: Duration,
}

impl Pacer {
    pub(crate) fn new(pace: Duration) -> Self {
        Self { next: tokio::sync::Mutex::new(Instant::now()), pace }
    }

    /// when the next request could go, without taking the turn.
    pub(crate) async fn free_at(&self) -> Instant {
        (*self.next.lock().await).max(Instant::now())
    }

    /// takes the next turn, or `None` when it would come at or after `deadline`. sleep until the time returned.
    pub(crate) async fn claim(&self, deadline: Instant) -> Option<Instant> {
        let mut next = self.next.lock().await;
        let at = (*next).max(Instant::now());
        if at >= deadline {
            return None;
        }
        *next = at + self.pace;
        Some(at)
    }
}

/// one request at a time, `gap` apart, the newest caller waiting going first and callers that can wait after all the
/// others. a caller whose answer is no longer wanted leaves the line before it asks.
pub(crate) struct Turns {
    state: std::sync::Mutex<TurnState>,
    moved: tokio::sync::Notify,
    gap: Duration,
}

#[derive(Default)]
struct TurnState {
    ticket: u64,
    waiting: Vec<u64>,
    busy: bool,
    free_at: Option<Instant>,
}

/// the turn, held while the request runs. the next one may go `gap` after it's dropped.
pub(crate) struct Turn<'a>(&'a Turns);

impl Drop for Turn<'_> {
    fn drop(&mut self) {
        let mut st = self.0.state.lock().expect("turns");
        st.busy = false;
        st.free_at = Some(Instant::now() + self.0.gap);
        drop(st);
        self.0.moved.notify_waiters();
    }
}

/// how often a waiting caller looks again, in case a wake-up was missed.
const RECHECK: Duration = Duration::from_millis(250);

impl Turns {
    pub(crate) const fn new(gap: Duration) -> Self {
        Self { state: std::sync::Mutex::new(TurnState { ticket: 0, waiting: Vec::new(), busy: false, free_at: None }), moved: tokio::sync::Notify::const_new(), gap }
    }

    /// waits for the turn, or `None` once `wanted` says the answer is no longer needed.
    pub(crate) async fn take(&self, wanted: impl Fn() -> bool) -> Option<Turn<'_>> {
        let me = {
            let mut st = self.state.lock().expect("turns");
            st.ticket += 1;
            let t = st.ticket;
            st.waiting.push(t);
            t
        };
        loop {
            let moved = self.moved.notified();
            if !wanted() {
                self.state.lock().expect("turns").waiting.retain(|t| *t != me);
                self.moved.notify_waiters();
                return None;
            }
            let until = {
                let mut st = self.state.lock().expect("turns");
                let next = st.waiting.iter().max().copied();
                if !st.busy && next == Some(me) {
                    match st.free_at.filter(|at| *at > Instant::now()) {
                        Some(at) => Some(at),
                        None => {
                            st.busy = true;
                            st.waiting.retain(|t| *t != me);
                            return Some(Turn(self));
                        }
                    }
                } else {
                    None
                }
            };
            match until {
                Some(at) => tokio::time::sleep_until(at.min(Instant::now() + RECHECK)).await,
                None => {
                    let _ = tokio::time::timeout(RECHECK, moved).await;
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, Ordering};

    #[tokio::test]
    async fn the_newest_caller_goes_first_and_one_no_longer_wanted_never_asks() {
        let turns = Arc::new(Turns::new(Duration::from_millis(50)));
        let order = Arc::new(std::sync::Mutex::new(Vec::new()));
        let first = turns.take(|| true).await.expect("free");
        let dropped = Arc::new(AtomicBool::new(false));
        let mut tasks = Vec::new();
        for name in ["old", "skipped", "new"] {
            let (turns, order, dropped) = (turns.clone(), order.clone(), dropped.clone());
            tasks.push(tokio::spawn(async move {
                let wanted = move || name != "skipped" || !dropped.load(Ordering::SeqCst);
                if let Some(_turn) = turns.take(wanted).await {
                    order.lock().unwrap().push(name);
                }
            }));
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        dropped.store(true, Ordering::SeqCst);
        drop(first);
        for t in tasks {
            t.await.unwrap();
        }
        assert_eq!(*order.lock().unwrap(), ["new", "old"]);
    }
}
