//! shortcuts that work while another app is in front. Windows registers the keys recorded in the Keyboard
//! Shortcuts list. Linux leaves the keys to the desktop through the GlobalShortcuts portal and shows what it assigned.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};

use crate::i18n::n_;
use crate::shell::Shell;
use gpui::Context;
pub use navia_core::global_keys::{Combo, GlobalAction as Action, GlobalGroup};
#[cfg(windows)]
pub use navia_core::global_keys::{KeyKind, Mods, Verdict};

/// the server has favorites off: the favorite shortcut isn't bound or handled.
static FAVORITES_OFF: AtomicBool = AtomicBool::new(false);

pub fn title(action: Action) -> &'static str {
    match action {
        Action::VolumeUp => n_("Increase Volume"),
        Action::VolumeDown => n_("Decrease Volume"),
        Action::Mute => n_("Mute"),
        Action::PlayPause => n_("Play or Pause"),
        Action::Next => n_("Next"),
        Action::Previous => n_("Previous"),
        Action::Shuffle => n_("Shuffle"),
        Action::Repeat => n_("Repeat"),
        Action::Autoplay => n_("Autoplay"),
        Action::PrivateMode => n_("Private Mode"),
        Action::Equalizer => n_("Equalizer"),
        Action::Reverb => n_("Reverb"),
        Action::Discord => n_("Discord Status"),
        Action::Favorite => n_("Favorite"),
        Action::SuggestLess => n_("Suggest Less"),
        Action::SeekBack => n_("Seek Back 10 Seconds"),
        Action::SeekForward => n_("Seek Forward 10 Seconds"),
        Action::MiniPlayer => n_("Mini Player"),
        Action::FullScreenPlayer => n_("Full Screen Player"),
        Action::PlayerPosition => n_("Right Dock or Bottom Bar"),
    }
}

pub fn note(action: Action) -> Option<&'static str> {
    match action {
        Action::PlayPause => Some(n_("For keyboards without media keys")),
        Action::Repeat => Some(n_("Goes from Off to All to One")),
        _ => None,
    }
}

pub fn group_title(group: GlobalGroup) -> &'static str {
    match group {
        GlobalGroup::Basics => n_("Basics"),
        GlobalGroup::Switches => n_("Switches"),
        GlobalGroup::CurrentSong => n_("Current Song"),
        GlobalGroup::Windows => n_("Windows"),
    }
}

/// the media key actions stay with the system's media controls on Linux while they handle them.
fn media_left_out(action: Action, media_keys_handled: bool) -> bool {
    cfg!(target_os = "linux") && media_keys_handled && action.media_key()
}

pub fn offered(media_keys_handled: bool) -> Vec<Action> {
    Action::ALL.into_iter().filter(|a| !media_left_out(*a, media_keys_handled) && live(*a)).collect()
}

/// whether it's bound now: the favorite shortcut only while the server has favorites.
fn live(action: Action) -> bool {
    action != Action::Favorite || !FAVORITES_OFF.load(Ordering::Acquire)
}

/// follows the server's favorites setting: binds the favorite shortcut again, or without it.
fn set_favorites(on: bool) {
    if FAVORITES_OFF.swap(!on, Ordering::AcqRel) != !on {
        imp::rebind();
    }
}

/// where the list shows a section for these at all.
pub fn available() -> bool {
    imp::available()
}

/// Linux: the desktop's dialog can be opened, to bind the shortcuts first or change their keys.
pub fn can_configure() -> bool {
    imp::can_configure()
}

pub fn configure() {
    imp::configure();
}

/// Linux: asks the desktop again which keys it assigned.
pub fn refresh_assigned() {
    imp::refresh();
}

pub struct Pressed {
    pub action: Action,
    pub token: Option<String>,
}

pub enum Event {
    Pressed(Pressed),
    /// the keys the desktop shows for each action, in its own words.
    #[cfg_attr(windows, allow(dead_code))]
    Assigned(HashMap<Action, String>),
}

/// the list's state: Windows' recording, Linux's assigned keys.
#[derive(Default)]
pub struct GlobalKeys {
    pub recording: Option<Action>,
    pub problem: Option<(Action, String)>,
    pub assigned: HashMap<Action, String>,
    /// a key a recording field took: GPUI still hands it to the window's first key listener, which skips it.
    pub swallow: Option<gpui::Keystroke>,
}

/// the keys saved in `Prefs::global_keys`, the ones not readable dropped.
pub fn saved_keys(saved: &std::collections::BTreeMap<String, String>) -> Vec<(Action, Combo)> {
    Action::ALL.into_iter().filter_map(|a| Some((a, Combo::parse(saved.get(a.id())?)?))).collect()
}

pub fn start(media_keys_handled: bool, keys: Vec<(Action, Combo)>, cx: &mut Context<Shell>) {
    static STARTED: std::sync::Once = std::sync::Once::new();
    let mut first = false;
    STARTED.call_once(|| first = true);
    if !first {
        return;
    }
    let (tx, mut rx) = futures::channel::mpsc::unbounded::<Event>();
    imp::start(offered(media_keys_handled), keys.into_iter().filter(|(a, _)| live(*a)).collect(), tx);
    cx.spawn(async move |this, cx| {
        use futures::StreamExt as _;
        while let Some(event) = rx.next().await {
            let done = this.update(cx, |shell, cx| match event {
                Event::Pressed(pressed) => shell.on_global_shortcut(pressed, cx),
                Event::Assigned(assigned) => {
                    shell.global_keys.assigned = assigned;
                    cx.notify();
                }
            });
            if done.is_err() {
                return;
            }
        }
    })
    .detach();
}

impl Shell {
    fn on_global_shortcut(&mut self, pressed: Pressed, cx: &mut Context<Self>) {
        use navia_integrations::PlayerCommand;
        if !live(pressed.action) {
            return;
        }
        const SEEK: std::time::Duration = std::time::Duration::from_secs(10);
        match pressed.action {
            Action::VolumeUp => self.change_volume(crate::shell::VOLUME_STEP, cx),
            Action::VolumeDown => self.change_volume(-crate::shell::VOLUME_STEP, cx),
            Action::Mute => self.toggle_mute(cx),
            Action::PlayPause => self.on_control_command(PlayerCommand::PlayPause, cx),
            Action::Next => self.on_control_command(PlayerCommand::Next, cx),
            Action::Previous => self.on_control_command(PlayerCommand::Previous, cx),
            Action::Shuffle if self.player.station.is_none() => self.toggle_shuffle(cx),
            Action::Repeat if self.player.station.is_none() => self.toggle_repeat(cx),
            Action::Shuffle | Action::Repeat => {}
            Action::Autoplay => self.toggle_autoplay(cx),
            Action::PrivateMode => self.set_private_mode(!self.private_mode, cx),
            Action::Equalizer => self.toggle_equalizer(cx),
            Action::Reverb => self.toggle_reverb(cx),
            Action::Discord => self.toggle_discord_status(cx),
            Action::Favorite => {
                if self.player.station.is_some() {
                    self.show_toast(crate::i18n::tr(crate::ui::STATION_NO_STAR), cx);
                } else if let Some(song) = self.player.song_ix {
                    self.toggle_song_star(song as u32, cx);
                }
            }
            Action::SuggestLess => {
                if self.player.station.is_none()
                    && let Some(song) = self.current_song()
                {
                    let (id, title) = (song.id.clone(), song.title.clone());
                    self.toggle_recommending(navia_core::library::not_recommended::NotRecommendedKind::Song, id, title, cx);
                }
            }
            Action::SeekBack => self.on_control_command(PlayerCommand::SeekBackward(SEEK), cx),
            Action::SeekForward => self.on_control_command(PlayerCommand::SeekForward(SEEK), cx),
            Action::MiniPlayer => {
                crate::desktop::take_over_activation(pressed.token);
                self.toggle_mini_player(cx);
            }
            Action::FullScreenPlayer => {
                if self.current_song().is_some() {
                    crate::desktop::take_over_activation(pressed.token);
                    self.show_main_window(cx);
                    self.toggle_full_screen_player(cx);
                }
            }
            Action::PlayerPosition => {
                let mode = if self.prefs.mode == crate::persist::PlayerMode::Dock { crate::persist::PlayerMode::Bar } else { crate::persist::PlayerMode::Dock };
                self.set_mode(mode, cx);
            }
        }
    }

    /// the server turned favorites on or off: the favorite shortcut follows, wherever its keys are held.
    pub fn global_favorites(&mut self, on: bool) {
        set_favorites(on);
        if !on && self.global_keys.recording == Some(Action::Favorite) {
            self.global_keys.recording = None;
            self.global_keys.problem = None;
        }
        self.apply_global_keys();
    }

    /// the saved keys, registered again with the system unless a field is recording.
    pub fn apply_global_keys(&mut self) {
        let keys = if self.global_keys.recording.is_some() { Vec::new() } else { saved_keys(&self.prefs.global_keys).into_iter().filter(|(a, _)| live(*a)).collect() };
        imp::set_keys(keys);
    }
}

#[cfg(target_os = "linux")]
mod imp {
    use super::{Action, Combo, Event, Pressed};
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
        tx: UnboundedSender<Event>,
    }

    static PORTAL: OnceLock<Portal> = OnceLock::new();

    /// the desktop's name for each action. the first seven keep the names earlier versions bound.
    fn portal_id(action: Action) -> &'static str {
        match action {
            Action::Favorite => "favorite-current-song",
            Action::MiniPlayer => "mini-player",
            Action::VolumeUp => "volume-up",
            Action::VolumeDown => "volume-down",
            Action::PlayPause => "play-pause",
            Action::Next => "next",
            Action::Previous => "previous",
            Action::Mute => "mute",
            Action::Shuffle => "shuffle",
            Action::Repeat => "repeat",
            Action::Autoplay => "autoplay",
            Action::PrivateMode => "private-mode",
            Action::Equalizer => "equalizer",
            Action::Reverb => "reverb",
            Action::Discord => "discord-status",
            Action::SuggestLess => "suggest-less",
            Action::SeekBack => "seek-back",
            Action::SeekForward => "seek-forward",
            Action::FullScreenPlayer => "full-screen-player",
            Action::PlayerPosition => "player-position",
        }
    }

    /// as the desktop's own shortcut settings list them, where they stand without Navia's headings.
    fn description(action: Action) -> String {
        use crate::i18n::tr;
        match action {
            Action::Favorite => tr("Favorite the current song"),
            Action::MiniPlayer => tr("Show the Mini Player"),
            Action::SuggestLess => tr("Suggest less of the current song"),
            action => tr(super::title(action)),
        }
        .to_string()
    }

    pub fn available() -> bool {
        PORTAL.get().is_some()
    }

    pub fn can_configure() -> bool {
        PORTAL.get().is_some_and(|p| !p.bound.load(Ordering::Acquire) || p.version >= 2)
    }

    pub fn set_keys(_keys: Vec<(Action, Combo)>) {}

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

    pub fn refresh() {
        let Some(portal) = PORTAL.get().filter(|p| p.bound.load(Ordering::Acquire)) else { return };
        let _ = std::thread::Builder::new().name("navia-shortcuts-list".into()).spawn(move || send_assigned(portal));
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

    pub fn start(actions: Vec<Action>, _keys: Vec<(Action, Combo)>, tx: UnboundedSender<Event>) {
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
            .filter(|a| super::live(**a))
            .map(|a| {
                let mut d: HashMap<&str, Value> = HashMap::new();
                d.insert("description", Value::from(description(*a)));
                (portal_id(*a), d)
            })
            .collect();
        let result = request(&portal.connection, &handle_token, || {
            let mut options: HashMap<&str, Value> = HashMap::new();
            options.insert("handle_token", Value::from(handle_token.as_str()));
            proxy.call::<_, _, OwnedObjectPath>("BindShortcuts", &(&session, shortcuts, "", options)).map(drop)
        });
        match result {
            Ok(results) => {
                *portal.session.lock().unwrap() = Some(session);
                portal.bound.store(true, Ordering::Release);
                if let Some(list) = results.get("shortcuts").and_then(|v| shortcut_list(v).ok()) {
                    send_list(portal, &list);
                }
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

    type ShortcutList = Vec<(String, HashMap<String, OwnedValue>)>;

    fn shortcut_list(value: &OwnedValue) -> zbus::Result<ShortcutList> {
        value.try_clone().map_err(zbus::Error::from)?.try_into().map_err(zbus::Error::from)
    }

    fn list(portal: &Portal, session: &OwnedObjectPath) -> zbus::Result<ShortcutList> {
        let proxy = Proxy::new(&portal.connection, DESKTOP, PATH, SHORTCUTS)?;
        let handle_token = token("list");
        let results = request(&portal.connection, &handle_token, || {
            let mut options: HashMap<&str, Value> = HashMap::new();
            options.insert("handle_token", Value::from(handle_token.as_str()));
            proxy.call::<_, _, OwnedObjectPath>("ListShortcuts", &(session, options)).map(drop)
        })?;
        match results.get("shortcuts") {
            Some(list) => shortcut_list(list),
            None => Ok(Vec::new()),
        }
    }

    /// the desktop's words for each assigned key. unassigned ones come with an empty description, or none.
    fn send_list(portal: &Portal, list: &ShortcutList) {
        let assigned = list
            .iter()
            .filter_map(|(id, props)| {
                let action = portal.actions.iter().copied().find(|a| portal_id(*a) == id)?;
                let keys = props.get("trigger_description").and_then(|v| String::try_from(v.clone()).ok()).filter(|k| !k.trim().is_empty())?;
                Some((action, keys))
            })
            .collect();
        let _ = portal.tx.unbounded_send(Event::Assigned(assigned));
    }

    fn send_assigned(portal: &Portal) {
        let Some(session) = portal.session.lock().unwrap().clone() else { return };
        match list(portal, &session) {
            Ok(list) => send_list(portal, &list),
            Err(e) => eprintln!("navia: global shortcuts: {e}"),
        }
    }

    fn run(actions: Vec<Action>, tx: UnboundedSender<Event>) -> zbus::Result<()> {
        // a connection of its own: registering must come before any other portal call on it.
        let connection = Connection::session()?;
        let none: HashMap<&str, Value> = HashMap::new();
        // ties the shortcuts to Navia's desktop entry, refused where there's none, and the portal then tells by the process.
        if let Err(e) = connection.call_method(Some(DESKTOP), PATH, Some("org.freedesktop.host.portal.Registry"), "Register", &(navia_core::client::APP_ID, &none)) {
            eprintln!("navia: global shortcuts: not registered as {}: {e}", navia_core::client::APP_ID);
        }
        let version: u32 = Proxy::new(&connection, DESKTOP, PATH, SHORTCUTS)?.get_property("version")?;
        // listening before anything is bound, so a press right after can't slip past.
        let rule = zbus::MatchRule::builder().msg_type(zbus::message::Type::Signal).interface(SHORTCUTS)?.build();
        let signals = MessageIterator::for_match_rule(rule, &connection, Some(16))?;
        let portal = Portal { connection, version, actions, session: Mutex::new(None), bound: AtomicBool::new(false), busy: AtomicBool::new(false), tx };
        let session = new_session(&portal)?;
        let earlier = list(&portal, &session).unwrap_or_default();
        let again = earlier.iter().any(|(id, _)| portal.actions.iter().any(|a| portal_id(*a) == id));
        *portal.session.lock().unwrap() = Some(session);
        let portal = PORTAL.get_or_init(|| portal);
        if again {
            portal.busy.store(true, Ordering::Release);
            if let Err(e) = bind(portal) {
                eprintln!("navia: global shortcuts: {e}");
            }
            portal.busy.store(false, Ordering::Release);
        }

        for message in signals {
            let Ok(message) = message else { continue };
            let header = message.header();
            let Some(member) = header.member() else { continue };
            match member.as_str() {
                "Activated" => {
                    let Ok((session, id, _time, options)) = message.body().deserialize::<(OwnedObjectPath, String, u64, HashMap<String, OwnedValue>)>() else { continue };
                    if portal.session.lock().unwrap().as_ref() != Some(&session) {
                        continue;
                    }
                    let Some(action) = portal.actions.iter().copied().find(|a| portal_id(*a) == id && super::live(*a)) else { continue };
                    let token = options.get("activation_token").and_then(|v| String::try_from(v.clone()).ok());
                    if portal.tx.unbounded_send(Event::Pressed(Pressed { action, token })).is_err() {
                        break;
                    }
                }
                "ShortcutsChanged" => {
                    let Ok((session, list)) = message.body().deserialize::<(OwnedObjectPath, ShortcutList)>() else { continue };
                    if portal.session.lock().unwrap().as_ref() == Some(&session) {
                        send_list(portal, &list);
                    }
                }
                _ => {}
            }
        }
        Ok(())
    }
}

#[cfg(windows)]
pub use imp::{display, free, key_of, reserved};

#[cfg(windows)]
mod imp {
    use super::{Action, Combo, Event, KeyKind, Mods, Pressed};
    use futures::channel::mpsc::UnboundedSender;
    use std::sync::{Mutex, OnceLock};
    use windows_sys::Win32::System::Threading::GetCurrentThreadId;
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::*;
    use windows_sys::Win32::UI::WindowsAndMessaging::{GetMessageW, MSG, PM_NOREMOVE, PeekMessageW, PostThreadMessageW, WM_APP, WM_HOTKEY};

    static THREAD: OnceLock<u32> = OnceLock::new();
    static WANTED: Mutex<Vec<(Action, Combo)>> = Mutex::new(Vec::new());
    /// an id apart from the actions' for `free`'s trial.
    const TRIAL_ID: i32 = 0xB000;

    pub fn available() -> bool {
        true
    }

    pub fn can_configure() -> bool {
        false
    }

    pub fn configure() {}

    pub fn refresh() {}

    pub fn rebind() {}

    fn modifiers(mods: Mods) -> HOT_KEY_MODIFIERS {
        let mut flags = MOD_NOREPEAT;
        for (on, flag) in [(mods.ctrl, MOD_CONTROL), (mods.alt, MOD_ALT), (mods.shift, MOD_SHIFT), (mods.meta, MOD_WIN)] {
            if on {
                flags |= flag;
            }
        }
        flags
    }

    /// a thread of its own holds the hot keys and gets their presses, so GPUI's window procedure never has to.
    pub fn start(_actions: Vec<Action>, keys: Vec<(Action, Combo)>, tx: UnboundedSender<Event>) {
        *WANTED.lock().unwrap() = keys;
        let (ready_tx, ready) = std::sync::mpsc::channel();
        let _ = std::thread::Builder::new().name("navia-hotkeys".into()).spawn(move || {
            let mut msg: MSG = unsafe { std::mem::zeroed() };
            // makes the thread's message queue before anything is posted to it.
            unsafe { PeekMessageW(&mut msg, std::ptr::null_mut(), 0, 0, PM_NOREMOVE) };
            let _ = THREAD.set(unsafe { GetCurrentThreadId() });
            let _ = ready_tx.send(());
            let mut registered: Vec<i32> = Vec::new();
            register(&mut registered);
            while unsafe { GetMessageW(&mut msg, std::ptr::null_mut(), 0, 0) } > 0 {
                match msg.message {
                    WM_HOTKEY => {
                        let Some(action) = Action::ALL.get(msg.wParam).copied() else { continue };
                        if tx.unbounded_send(Event::Pressed(Pressed { action, token: None })).is_err() {
                            break;
                        }
                    }
                    WM_APP => register(&mut registered),
                    _ => {}
                }
            }
        });
        let _ = ready.recv_timeout(std::time::Duration::from_secs(1));
    }

    fn register(registered: &mut Vec<i32>) {
        for id in registered.drain(..) {
            unsafe { UnregisterHotKey(std::ptr::null_mut(), id) };
        }
        for (action, combo) in WANTED.lock().unwrap().iter() {
            let Some(id) = Action::ALL.iter().position(|a| a == action) else { continue };
            if unsafe { RegisterHotKey(std::ptr::null_mut(), id as i32, modifiers(combo.mods), combo.code) } != 0 {
                registered.push(id as i32);
            } else {
                eprintln!("navia: global shortcut {} is taken by another app", action.id());
            }
        }
    }

    pub fn set_keys(keys: Vec<(Action, Combo)>) {
        *WANTED.lock().unwrap() = keys;
        if let Some(thread) = THREAD.get() {
            unsafe { PostThreadMessageW(*thread, WM_APP, 0, 0) };
        }
    }

    /// no other app holds these keys: registering them for a moment works.
    pub fn free(combo: Combo) -> bool {
        let ok = unsafe { RegisterHotKey(std::ptr::null_mut(), TRIAL_ID, modifiers(combo.mods), combo.code) } != 0;
        if ok {
            unsafe { UnregisterHotKey(std::ptr::null_mut(), TRIAL_ID) };
        }
        ok
    }

    fn down(vk: VIRTUAL_KEY) -> bool {
        (unsafe { GetAsyncKeyState(vk as i32) } as u16 & 0x8000) != 0
    }

    /// a key as GPUI names it, as the virtual key Windows registers and the kind the rule needs. a shifted character
    /// GPUI reports without Shift gets it back, and keypad keys are told apart by which key is down.
    pub fn key_of(key: &str, mut mods: Mods) -> Option<(Combo, KeyKind)> {
        let (vk, kind) = match key {
            "escape" => (VK_ESCAPE, KeyKind::Escape),
            "space" => (VK_SPACE, KeyKind::Typing),
            "enter" => (VK_RETURN, KeyKind::Typing),
            "tab" => (VK_TAB, KeyKind::Typing),
            "backspace" => (VK_BACK, KeyKind::Typing),
            "delete" => (VK_DELETE, KeyKind::Free),
            "insert" => (VK_INSERT, KeyKind::Free),
            "home" => (VK_HOME, KeyKind::Free),
            "end" => (VK_END, KeyKind::Free),
            "pageup" => (VK_PRIOR, KeyKind::Free),
            "pagedown" => (VK_NEXT, KeyKind::Free),
            "up" => (VK_UP, KeyKind::Free),
            "down" => (VK_DOWN, KeyKind::Free),
            "left" => (VK_LEFT, KeyKind::Free),
            "right" => (VK_RIGHT, KeyKind::Free),
            "shift" | "control" | "alt" | "platform" | "function" => (0, KeyKind::Modifier),
            _ if key.len() > 1 && key.starts_with('f') && key[1..].parse::<u16>().is_ok_and(|n| (1..=24).contains(&n)) => (VK_F1 + key[1..].parse::<u16>().ok()? - 1, KeyKind::Free),
            _ => {
                let mut chars = key.chars();
                let (Some(c), None) = (chars.next(), chars.next()) else { return None };
                let pad = match c {
                    '0'..='9' => Some(VK_NUMPAD0 + (c as u16 - '0' as u16)),
                    '*' => Some(VK_MULTIPLY),
                    '+' => Some(VK_ADD),
                    '-' => Some(VK_SUBTRACT),
                    '.' | ',' => Some(VK_DECIMAL),
                    '/' => Some(VK_DIVIDE),
                    _ => None,
                };
                match pad.filter(|p| down(*p)) {
                    Some(pad) => (pad, KeyKind::Free),
                    None => {
                        let scan = unsafe { VkKeyScanW(c as u16) };
                        if scan == -1 {
                            return None;
                        }
                        if (scan as u16 >> 8) & 1 != 0 {
                            mods.shift = true;
                        }
                        (scan as u16 & 0xFF, KeyKind::Typing)
                    }
                }
            }
        };
        Some((Combo { mods, code: vk as u32 }, kind))
    }

    /// keys Windows keeps for itself: the Windows key's own shortcuts, switching apps, the secure keys, and F12, which
    /// the debugger holds.
    pub fn reserved(combo: Combo) -> bool {
        let m = combo.mods;
        let vk = combo.code as VIRTUAL_KEY;
        let others = [m.ctrl, m.alt, m.shift].iter().filter(|on| **on).count();
        if m.meta && (others != 2 || (m.ctrl && m.shift && vk == u16::from(b'B'))) {
            return true;
        }
        (vk == VK_TAB && m.alt)
            || (vk == VK_ESCAPE && (m.alt || m.ctrl))
            || (vk == VK_F4 && m.alt && !m.ctrl && !m.shift)
            || (vk == VK_SPACE && m.alt && !m.ctrl && !m.shift)
            || (vk == VK_DELETE && m.ctrl && m.alt)
            || (vk == VK_F12 && !m.ctrl && !m.alt && !m.shift && !m.meta)
    }

    /// the key's name, the modifiers first.
    pub fn display(combo: Combo) -> String {
        use crate::i18n::{tr, trf};
        let m = combo.mods;
        let mut parts: Vec<String> = [(m.ctrl, crate::i18n::n_("Ctrl")), (m.alt, crate::i18n::n_("Alt")), (m.shift, crate::i18n::n_("Shift")), (m.meta, crate::i18n::n_("Win"))].into_iter().filter(|(on, _)| *on).map(|(_, k)| tr(k).to_string()).collect();
        let vk = combo.code as VIRTUAL_KEY;
        let pad = |c: &str| trf("Keypad {key}", &[("key", c)]).to_string();
        let name = match vk {
            VK_SPACE => tr("Space").to_string(),
            VK_RETURN => tr("Enter").to_string(),
            VK_TAB => tr("Tab").to_string(),
            VK_BACK => tr("Backspace").to_string(),
            VK_DELETE => tr("Delete||key").to_string(),
            VK_INSERT => tr("Insert").to_string(),
            VK_HOME => tr("Home||key").to_string(),
            VK_END => tr("End||key").to_string(),
            VK_PRIOR => tr("Page Up").to_string(),
            VK_NEXT => tr("Page Down").to_string(),
            VK_ESCAPE => tr("Esc").to_string(),
            VK_UP => "↑".into(),
            VK_DOWN => "↓".into(),
            VK_LEFT => "←".into(),
            VK_RIGHT => "→".into(),
            _ if (VK_F1..=VK_F24).contains(&vk) => format!("F{}", vk - VK_F1 + 1),
            _ if (VK_NUMPAD0..=VK_NUMPAD9).contains(&vk) => pad(&(vk - VK_NUMPAD0).to_string()),
            VK_MULTIPLY => pad("*"),
            VK_ADD => pad("+"),
            VK_SUBTRACT => pad("-"),
            VK_DECIMAL => pad("."),
            VK_DIVIDE => pad("/"),
            _ => {
                let c = unsafe { MapVirtualKeyW(vk as u32, MAPVK_VK_TO_CHAR) } & 0xFFFF;
                char::from_u32(c).filter(|c| !c.is_control()).map(|c| c.to_uppercase().to_string()).unwrap_or_else(|| format!("#{vk}"))
            }
        };
        parts.push(name);
        parts.join("+")
    }
}

#[cfg(not(any(target_os = "linux", windows)))]
mod imp {
    use super::{Action, Combo, Event};
    use futures::channel::mpsc::UnboundedSender;

    pub fn available() -> bool {
        false
    }

    pub fn can_configure() -> bool {
        false
    }

    pub fn configure() {}

    pub fn refresh() {}

    pub fn rebind() {}

    pub fn set_keys(_keys: Vec<(Action, Combo)>) {}

    pub fn start(_actions: Vec<Action>, _keys: Vec<(Action, Combo)>, _tx: UnboundedSender<Event>) {}
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn media_keys_are_left_to_the_media_controls_only_on_linux_and_only_while_they_work() {
        assert_eq!(offered(true).iter().any(|a| a.media_key()), !cfg!(target_os = "linux"));
        assert_eq!(offered(false).len(), Action::ALL.len());
    }
}
