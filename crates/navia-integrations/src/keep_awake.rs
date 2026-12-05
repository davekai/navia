
use std::collections::HashMap;
use std::time::{Duration, Instant};

use zbus::blocking::{Connection, Proxy};
use zbus::zvariant::{OwnedFd, OwnedObjectPath, Value};

use crate::{Integration, PlaybackState, PlayerSnapshot};

const REASON: &str = "Playing music";
const SUSPEND: u32 = 4;
const RETRY: Duration = Duration::from_secs(60);

enum Hold {
    Portal(OwnedObjectPath),
    Logind(#[allow(dead_code)] OwnedFd),
}

pub struct KeepAwake {
    app_id: String,
    session: Option<Connection>,
    hold: Option<Hold>,
    failed_at: Option<Instant>,
}

impl KeepAwake {
    pub fn new(app_id: &str) -> Self {
        Self { app_id: app_id.to_string(), session: None, hold: None, failed_at: None }
    }

    fn take(&mut self) {
        if let Some(hold) = self.portal().or_else(logind) {
            self.hold = Some(hold);
            self.failed_at = None;
        } else {
            log::info!("keep awake: neither the Inhibit portal nor logind is available");
            self.failed_at = Some(Instant::now());
        }
    }

    fn portal(&mut self) -> Option<Hold> {
        if self.session.is_none() {
            self.session = Connection::session().ok();
            // must come before any other portal call on this connection, refused where there's no desktop entry.
            if let Some(connection) = &self.session {
                let none: HashMap<&str, Value> = HashMap::new();
                let _ = connection.call_method(Some("org.freedesktop.portal.Desktop"), "/org/freedesktop/portal/desktop", Some("org.freedesktop.host.portal.Registry"), "Register", &(self.app_id.as_str(), none));
            }
        }
        let connection = self.session.as_ref()?;
        let proxy = Proxy::new(connection, "org.freedesktop.portal.Desktop", "/org/freedesktop/portal/desktop", "org.freedesktop.portal.Inhibit").ok()?;
        let mut options: HashMap<&str, Value> = HashMap::new();
        options.insert("reason", Value::from(REASON));
        match proxy.call::<_, _, OwnedObjectPath>("Inhibit", &("", SUSPEND, options)) {
            Ok(handle) => Some(Hold::Portal(handle)),
            Err(e) => {
                log::info!("keep awake: Inhibit portal: {e}");
                None
            }
        }
    }

    fn release(&mut self) {
        match self.hold.take() {
            Some(Hold::Portal(handle)) => {
                if let Some(connection) = &self.session
                    && let Err(e) = connection.call_method(Some("org.freedesktop.portal.Desktop"), handle.as_str(), Some("org.freedesktop.portal.Request"), "Close", &())
                {
                    log::warn!("keep awake: releasing: {e}");
                }
            }
            // dropping the descriptor releases logind's lock.
            Some(Hold::Logind(_)) | None => {}
        }
    }
}

fn logind() -> Option<Hold> {
    let connection = Connection::system().ok()?;
    let proxy = Proxy::new(&connection, "org.freedesktop.login1", "/org/freedesktop/login1", "org.freedesktop.login1.Manager").ok()?;
    // "idle" holds off only the system's own sleep when idle, a sleep the listener asks for still happens.
    match proxy.call::<_, _, OwnedFd>("Inhibit", &("idle", "Navia", REASON, "block")) {
        Ok(fd) => Some(Hold::Logind(fd)),
        Err(e) => {
            log::info!("keep awake: logind: {e}");
            None
        }
    }
}

impl Integration for KeepAwake {
    fn update(&mut self, snapshot: &PlayerSnapshot) {
        let playing = snapshot.state == PlaybackState::Playing;
        if playing && self.hold.is_none() && self.failed_at.is_none_or(|at| at.elapsed() >= RETRY) {
            self.take();
        } else if !playing && self.hold.is_some() {
            self.release();
        }
    }
}

impl Drop for KeepAwake {
    fn drop(&mut self) {
        self.release();
    }
}
