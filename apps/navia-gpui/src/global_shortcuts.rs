
use std::sync::atomic::{AtomicBool, Ordering};

use crate::shell::Shell;
use gpui::Context;

/// the server has favorites off: the favorite shortcut isn't bound or handled.
static FAVORITES_OFF: AtomicBool = AtomicBool::new(false);

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Action {
    Favorite,
    MiniPlayer,
    VolumeUp,
    VolumeDown,
    PlayPause,
    Next,
    Previous,
}

impl Action {
    const ALL: [Action; 7] = [Action::Favorite, Action::MiniPlayer, Action::VolumeUp, Action::VolumeDown, Action::PlayPause, Action::Next, Action::Previous];

    #[cfg_attr(not(target_os = "linux"), allow(dead_code))]
    fn id(self) -> &'static str {
        match self {
            Action::Favorite => "favorite-current-song",
            Action::MiniPlayer => "mini-player",
            Action::VolumeUp => "volume-up",
            Action::VolumeDown => "volume-down",
            Action::PlayPause => "play-pause",
            Action::Next => "next",
            Action::Previous => "previous",
        }
    }

    #[cfg_attr(not(target_os = "linux"), allow(dead_code))]
    fn description(self) -> String {
        use crate::i18n::tr;
        match self {
            Action::Favorite => tr("Favorite the current song"),
            Action::MiniPlayer => tr("Show the Mini Player"),
            Action::VolumeUp => tr("Increase Volume"),
            Action::VolumeDown => tr("Decrease Volume"),
            Action::PlayPause => tr("Play/Pause"),
            Action::Next => tr("Next"),
            Action::Previous => tr("Previous"),
        }
        .to_string()
    }

    fn media_key(self) -> bool {
        matches!(self, Action::PlayPause | Action::Next | Action::Previous)
    }

    pub fn offered(media_keys_handled: bool) -> Vec<Action> {
        Self::ALL.into_iter().filter(|a| !(media_keys_handled && a.media_key())).collect()
    }

    /// whether it's bound now: the favorite shortcut only while the server has favorites.
    #[cfg_attr(not(target_os = "linux"), allow(dead_code))]
    fn live(self) -> bool {
        self != Action::Favorite || !FAVORITES_OFF.load(Ordering::Acquire)
    }
}

/// follows the server's favorites setting: binds the favorite shortcut again, or without it.
pub fn set_favorites(on: bool) {
    if FAVORITES_OFF.swap(!on, Ordering::AcqRel) != !on {
        imp::rebind();
    }
}

/// what Settings says the shortcuts do.
pub fn hint() -> String {
    use crate::i18n::tr;
    if FAVORITES_OFF.load(Ordering::Acquire) {
        tr("Show the mini player or change the volume while another app is in front.").to_string()
    } else {
        tr("Favorite the current song, show the mini player or change the volume while another app is in front.").to_string()
    }
}

pub struct Pressed {
    pub action: Action,
    pub token: Option<String>,
}

pub fn start(media_keys_handled: bool, cx: &mut Context<Shell>) {
    static STARTED: std::sync::Once = std::sync::Once::new();
    let mut first = false;
    STARTED.call_once(|| first = true);
    if !first {
        return;
    }
    let (tx, mut rx) = futures::channel::mpsc::unbounded::<Pressed>();
    imp::start(Action::offered(media_keys_handled), tx);
    cx.spawn(async move |this, cx| {
        use futures::StreamExt as _;
        while let Some(pressed) = rx.next().await {
            if this.update(cx, |shell, cx| shell.on_global_shortcut(pressed, cx)).is_err() {
                return;
            }
        }
    })
    .detach();
}

pub fn can_configure() -> bool {
    imp::can_configure()
}

pub fn configure() {
    imp::configure();
}

impl Shell {
    fn on_global_shortcut(&mut self, pressed: Pressed, cx: &mut Context<Self>) {
        use navia_integrations::PlayerCommand;
        match pressed.action {
            Action::Favorite => {
                if self.player.station.is_some() {
                    self.show_toast(crate::i18n::tr(crate::ui::STATION_NO_STAR), cx);
                } else if let Some(song) = self.player.song_ix {
                    self.toggle_song_star(song as u32, cx);
                }
            }
            Action::MiniPlayer => {
                crate::desktop::take_over_activation(pressed.token);
                self.toggle_mini_player(cx);
            }
            Action::VolumeUp => self.change_volume(crate::shell::VOLUME_STEP, cx),
            Action::VolumeDown => self.change_volume(-crate::shell::VOLUME_STEP, cx),
            Action::PlayPause => self.on_control_command(PlayerCommand::PlayPause, cx),
            Action::Next => self.on_control_command(PlayerCommand::Next, cx),
            Action::Previous => self.on_control_command(PlayerCommand::Previous, cx),
        }
    }
}

#[cfg(target_os = "linux")]
mod imp {
    use super::{Action, Pressed};
    use futures::channel::mpsc::UnboundedSender;
    use std::collections::HashMap;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::{Mutex, OnceLock};
    use zbus::blocking::{Connection, MessageIterator, Proxy};
    use zbus::zvariant::{OwnedObjectPath, OwnedValue, Value};

    const DESKTOP: &str = "org.freedesktop.portal.Desktop";
    const PATH: &str = "/org/freedesktop/portal/desktop";
    const SHORTCUTS: &str = "org.freedesktop.portal.GlobalShortcuts";

    struct Portal {
        connection: Connection,
        version: u32,
        actions: Vec<Action>,
        session: Mutex<Option<OwnedObjectPath>>,
        bound: AtomicBool,
        busy: AtomicBool,
    }

    static PORTAL: OnceLock<Portal> = OnceLock::new();

    pub fn can_configure() -> bool {
        PORTAL.get().is_some_and(|p| !p.bound.load(Ordering::Acquire) || p.version >= 2)
    }

    pub fn configure() {
        let Some(portal) = PORTAL.get() else { return };
        if portal.busy.swap(true, Ordering::AcqRel) {
            return;
        }
        let _ = std::thread::Builder::new().name("navia-shortcuts-dialog".into()).spawn(move || {
            let result = if portal.bound.load(Ordering::Acquire) { open_dialog(portal) } else { bind(portal) };
            if let Err(e) = result {
                eprintln!("navia: global shortcuts: {e}");
            }
            portal.busy.store(false, Ordering::Release);
        });
    }

    /// binds the live shortcuts again in a fresh session, once they were bound.
    pub fn rebind() {
        let Some(portal) = PORTAL.get().filter(|p| p.bound.load(Ordering::Acquire)) else { return };
        if portal.busy.swap(true, Ordering::AcqRel) {
            return;
        }
        let _ = std::thread::Builder::new().name("navia-shortcuts-rebind".into()).spawn(move || {
            // a session binds once, so the old one closes and a new one binds.
            if let Some(old) = portal.session.lock().unwrap().take() {
                let _ = portal.connection.call_method(Some(DESKTOP), old.as_str(), Some("org.freedesktop.portal.Session"), "Close", &());
            }
            portal.bound.store(false, Ordering::Release);
            if let Err(e) = bind(portal) {
                eprintln!("navia: global shortcuts: {e}");
            }
            portal.busy.store(false, Ordering::Release);
        });
    }

    pub fn start(actions: Vec<Action>, tx: UnboundedSender<Pressed>) {
        let _ = std::thread::Builder::new().name("navia-shortcuts".into()).spawn(move || {
            if let Err(e) = run(actions, tx) {
                eprintln!("navia: global shortcuts unavailable: {e}");
            }
        });
    }

    fn failure(text: &str) -> zbus::Error {
        zbus::Error::Failure(text.into())
    }

    fn request(connection: &Connection, token: &str, call: impl FnOnce() -> zbus::Result<()>) -> zbus::Result<HashMap<String, OwnedValue>> {
        let sender = connection.unique_name().ok_or_else(|| failure("no bus name"))?.trim_start_matches(':').replace('.', "_");
        let path = format!("{PATH}/request/{sender}/{token}");
        let rule = zbus::MatchRule::builder().msg_type(zbus::message::Type::Signal).interface("org.freedesktop.portal.Request")?.member("Response")?.path(path)?.build();
        let responses = MessageIterator::for_match_rule(rule, connection, Some(4))?;
        call()?;
        if let Some(message) = responses.into_iter().next() {
            let (code, results): (u32, HashMap<String, OwnedValue>) = message?.body().deserialize()?;
            return if code == 0 { Ok(results) } else { Err(failure(if code == 1 { "canceled" } else { "refused" })) };
        }
        Err(failure("no answer"))
    }

    fn token(what: &str) -> String {
        use std::sync::atomic::AtomicU32;
        static N: AtomicU32 = AtomicU32::new(0);
        format!("navia_{what}_{}_{}", std::process::id(), N.fetch_add(1, Ordering::Relaxed))
    }

    fn new_session(portal: &Portal) -> zbus::Result<OwnedObjectPath> {
        let proxy = Proxy::new(&portal.connection, DESKTOP, PATH, SHORTCUTS)?;
        let (handle_token, session_token) = (token("request"), token("session"));
        let results = request(&portal.connection, &handle_token, || {
            let mut options: HashMap<&str, Value> = HashMap::new();
            options.insert("handle_token", Value::from(handle_token.as_str()));
            options.insert("session_handle_token", Value::from(session_token.as_str()));
            proxy.call::<_, _, OwnedObjectPath>("CreateSession", &(options,)).map(drop)
        })?;
        let handle = results.get("session_handle").and_then(|v| String::try_from(v.clone()).ok()).ok_or_else(|| failure("no session"))?;
        OwnedObjectPath::try_from(handle).map_err(zbus::Error::from)
    }

    fn bind(portal: &Portal) -> zbus::Result<()> {
        let session = portal.session.lock().unwrap().take();
        let session = match session {
            Some(session) => session,
            None => new_session(portal)?,
        };
        let proxy = Proxy::new(&portal.connection, DESKTOP, PATH, SHORTCUTS)?;
        let handle_token = token("bind");
        let shortcuts: Vec<(&str, HashMap<&str, Value>)> = portal
            .actions
            .iter()
            .filter(|a| a.live())
            .map(|a| {
                let mut d: HashMap<&str, Value> = HashMap::new();
                d.insert("description", Value::from(a.description()));
                (a.id(), d)
            })
            .collect();
        let result = request(&portal.connection, &handle_token, || {
            let mut options: HashMap<&str, Value> = HashMap::new();
            options.insert("handle_token", Value::from(handle_token.as_str()));
            proxy.call::<_, _, OwnedObjectPath>("BindShortcuts", &(&session, shortcuts, "", options)).map(drop)
        });
        match result {
            Ok(_) => {
                *portal.session.lock().unwrap() = Some(session);
                portal.bound.store(true, Ordering::Release);
                Ok(())
            }
            Err(e) => {
                let _ = portal.connection.call_method(Some(DESKTOP), session.as_str(), Some("org.freedesktop.portal.Session"), "Close", &());
                Err(e)
            }
        }
    }

    fn open_dialog(portal: &Portal) -> zbus::Result<()> {
        let session = portal.session.lock().unwrap().clone().ok_or_else(|| failure("no session"))?;
        let options: HashMap<&str, Value> = HashMap::new();
        portal.connection.call_method(Some(DESKTOP), PATH, Some(SHORTCUTS), "ConfigureShortcuts", &(&session, "", options)).map(drop)
    }

    fn bound_before(portal: &Portal, session: &OwnedObjectPath) -> zbus::Result<bool> {
        let proxy = Proxy::new(&portal.connection, DESKTOP, PATH, SHORTCUTS)?;
        let handle_token = token("list");
        let results = request(&portal.connection, &handle_token, || {
            let mut options: HashMap<&str, Value> = HashMap::new();
            options.insert("handle_token", Value::from(handle_token.as_str()));
            proxy.call::<_, _, OwnedObjectPath>("ListShortcuts", &(session, options)).map(drop)
        })?;
        let Some(list) = results.get("shortcuts") else { return Ok(false) };
        let list: Vec<(String, HashMap<String, OwnedValue>)> = list.try_clone().map_err(zbus::Error::from)?.try_into().map_err(zbus::Error::from)?;
        Ok(list.iter().any(|(id, _)| portal.actions.iter().any(|a| a.id() == id)))
    }

    fn run(actions: Vec<Action>, tx: UnboundedSender<Pressed>) -> zbus::Result<()> {
        // a connection of its own: registering must come before any other portal call on it.
        let connection = Connection::session()?;
        let none: HashMap<&str, Value> = HashMap::new();
        // ties the shortcuts to Navia's desktop entry, refused where there's none, and the portal then tells by the process.
        if let Err(e) = connection.call_method(Some(DESKTOP), PATH, Some("org.freedesktop.host.portal.Registry"), "Register", &(navia_core::client::APP_ID, &none)) {
            eprintln!("navia: global shortcuts: not registered as {}: {e}", navia_core::client::APP_ID);
        }
        let version: u32 = Proxy::new(&connection, DESKTOP, PATH, SHORTCUTS)?.get_property("version")?;
        // listening before anything is bound, so a press right after can't slip past.
        let rule = zbus::MatchRule::builder().msg_type(zbus::message::Type::Signal).interface(SHORTCUTS)?.member("Activated")?.build();
        let activations = MessageIterator::for_match_rule(rule, &connection, Some(16))?;
        let portal = Portal { connection, version, actions, session: Mutex::new(None), bound: AtomicBool::new(false), busy: AtomicBool::new(false) };
        let session = new_session(&portal)?;
        let again = bound_before(&portal, &session).unwrap_or(false);
        *portal.session.lock().unwrap() = Some(session);
        let portal = PORTAL.get_or_init(|| portal);
        if again {
            portal.busy.store(true, Ordering::Release);
            if let Err(e) = bind(portal) {
                eprintln!("navia: global shortcuts: {e}");
            }
            portal.busy.store(false, Ordering::Release);
        }

        for message in activations {
            let Ok(message) = message else { continue };
            let Ok((session, id, _time, options)) = message.body().deserialize::<(OwnedObjectPath, String, u64, HashMap<String, OwnedValue>)>() else { continue };
            if portal.session.lock().unwrap().as_ref() != Some(&session) {
                continue;
            }
            let Some(action) = portal.actions.iter().copied().find(|a| a.id() == id && a.live()) else { continue };
            let token = options.get("activation_token").and_then(|v| String::try_from(v.clone()).ok());
            if tx.unbounded_send(Pressed { action, token }).is_err() {
                break;
            }
        }
        Ok(())
    }
}

#[cfg(not(target_os = "linux"))]
mod imp {
    use super::{Action, Pressed};
    use futures::channel::mpsc::UnboundedSender;

    pub fn can_configure() -> bool {
        false
    }

    pub fn configure() {}

    pub fn rebind() {}

    pub fn start(_actions: Vec<Action>, _tx: UnboundedSender<Pressed>) {}
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn media_keys_are_offered_only_when_nothing_else_handles_them() {
        assert!(!Action::offered(true).iter().any(|a| a.media_key()));
        assert_eq!(Action::offered(false).len(), Action::ALL.len());
    }
}
