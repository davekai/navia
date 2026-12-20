//! the desktop's global menu on Linux: the menus given to `cx.set_menus`, served on the
//! session bus as `com.canonical.dbusmenu`, with the main window pointed at them through KDE Plasma's app menu
//! protocol. desktops without a global menu never ask for it.

use gpui::{App, Context, Menu, MenuItem, Window};

use crate::i18n::tr;
use crate::persist::{DockView, PlayerMode};
use crate::shell::{
    CheckForUpdates, CloseWindow, GetInfo, GoBack, GoForward, GoToPage, ImportPlaylists, NextSong, OpenSettings, PlayPause, PreviousSong, Quit, RepeatAll, RepeatOff, RepeatOne, Shell, ShowKeyboardShortcuts, ToggleFullScreenPlayer, ToggleLyrics,
    ToggleMiniPlayer, ToggleQueue, ToggleShuffle, ToggleSidebar, VolumeDown, VolumeUp,
};
use navia_core::audio::player::Repeat;

/// what the menus show that changes while Navia runs.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct MenuState {
    pub mini_open: bool,
    pub has_song: bool,
    pub playing: bool,
    pub station: bool,
    pub shuffle: bool,
    pub repeat: Repeat,
    pub signing_in: bool,
    pub sidebar_shown: bool,
    pub lyrics_shown: bool,
    pub queue_shown: bool,
    pub expanded: bool,
    pub may_have_lyrics: bool,
    pub can_go_back: bool,
    pub can_go_forward: bool,
    pub favorites: bool,
}

impl MenuState {
    pub fn next_enabled(&self) -> bool {
        self.has_song && !self.station
    }

    pub fn modes_enabled(&self) -> bool {
        !self.station
    }

    pub fn lyrics_enabled(&self) -> bool {
        self.has_song && self.may_have_lyrics && !self.station
    }
}

/// the Mac menu bar's own items, laid out the way Linux apps have them.
pub fn menus(state: MenuState) -> Vec<Menu> {
    let repeat = |label: &'static str, mode: Repeat, action: Box<dyn gpui::Action>| MenuItem::Action { name: label.into(), action, os_action: None, checked: state.repeat == mode, disabled: !state.modes_enabled() };
    // the Liked Songs page leaves the menu while the server has favorites off, as it leaves the sidebar.
    let pages = crate::view_sidebar::go_pages().into_iter().enumerate().filter(|(_, (_, route))| state.favorites || *route != crate::pages::Route::Liked).map(|(i, (label, _))| MenuItem::action(label, GoToPage(i)).disabled(state.signing_in));
    vec![
        Menu::new(tr("File")).items([
            MenuItem::action(tr("Import Playlists\u{2026}"), ImportPlaylists),
            MenuItem::separator(),
            MenuItem::action(tr("Get Info"), GetInfo),
            MenuItem::action(tr("Settings…"), OpenSettings),
            MenuItem::separator(),
            MenuItem::action(tr("Close"), CloseWindow),
            MenuItem::action(tr("Quit"), Quit),
        ]),
        Menu::new(tr("View")).items([
            MenuItem::action(if state.sidebar_shown { tr("Hide Sidebar") } else { tr("Show Sidebar") }, ToggleSidebar).disabled(state.signing_in),
            MenuItem::separator(),
            MenuItem::action(tr("Lyrics"), ToggleLyrics).checked(state.lyrics_shown).disabled(!state.lyrics_enabled()),
            MenuItem::action(tr("Queue"), ToggleQueue).checked(state.queue_shown).disabled(!state.has_song),
            MenuItem::action(tr("Full Screen Player"), ToggleFullScreenPlayer).checked(state.expanded).disabled(!state.has_song),
        ]),
        Menu::new(tr("Playback")).items([
            MenuItem::action(if state.playing { tr("Pause") } else { tr("Play") }, PlayPause).disabled(!state.has_song),
            MenuItem::action(tr("Next"), NextSong).disabled(!state.next_enabled()),
            MenuItem::action(tr("Previous"), PreviousSong).disabled(!state.next_enabled()),
            MenuItem::separator(),
            MenuItem::action(tr("Shuffle"), ToggleShuffle).checked(state.shuffle).disabled(!state.modes_enabled()),
            MenuItem::submenu(Menu::new(tr("Repeat")).items([
                repeat(tr("Off"), Repeat::Off, Box::new(RepeatOff)),
                repeat(tr("All||repeat"), Repeat::All, Box::new(RepeatAll)),
                repeat(tr("One||repeat"), Repeat::One, Box::new(RepeatOne)),
            ])),
            MenuItem::separator(),
            MenuItem::action(tr("Increase Volume"), VolumeUp),
            MenuItem::action(tr("Decrease Volume"), VolumeDown),
        ]),
        Menu::new(tr("Go")).items(
            [MenuItem::action(tr("Back"), GoBack).disabled(!state.can_go_back || state.signing_in), MenuItem::action(tr("Forward"), GoForward).disabled(!state.can_go_forward || state.signing_in), MenuItem::separator()]
                .into_iter()
                .chain(pages),
        ),
        Menu::new(tr("Window")).items([MenuItem::action(tr("Mini Player"), ToggleMiniPlayer).checked(state.mini_open).disabled(!state.mini_open && !state.has_song)]),
        Menu::new(tr("Help")).items([MenuItem::action(tr("Keyboard Shortcuts"), ShowKeyboardShortcuts).disabled(state.signing_in), MenuItem::action(tr("Check for Updates…"), CheckForUpdates)]),
    ]
}

#[cfg(target_os = "linux")]
fn toggle_type(action: &dyn gpui::Action) -> Option<&'static str> {
    let name = action.name();
    let is = |other: &dyn gpui::Action| name == other.name();
    if is(&RepeatOff) || is(&RepeatAll) || is(&RepeatOne) {
        Some("radio")
    } else if is(&ToggleMiniPlayer) || is(&ToggleShuffle) || is(&ToggleLyrics) || is(&ToggleQueue) || is(&ToggleFullScreenPlayer) {
        Some("checkmark")
    } else {
        None
    }
}

#[cfg(target_os = "linux")]
pub use imp::AppMenu;

#[cfg(target_os = "linux")]
mod imp {
    use std::borrow::Cow;
    use std::collections::HashMap;
    use std::sync::{Arc, Mutex};

    use futures::channel::mpsc::UnboundedSender;
    use gpui::{Action, App, KeyBinding, OwnedMenu, OwnedMenuItem, Window};
    use zbus::blocking::Connection;
    use zbus::blocking::connection::Builder;
    use zbus::zvariant::{OwnedValue, StructureBuilder, Value};

    type Props = HashMap<Cow<'static, str>, OwnedValue>;
    /// dbusmenu's `(ia{sv}av)`: an item, its properties and its children, each child the same as a variant.
    type Layout = (i32, Props, Vec<OwnedValue>);

    const PATH: &str = "/MenuBar";
    const INTERFACE: &str = "com.canonical.dbusmenu";

    /// one entry; id 0 is the root, whose children are the menu bar's menus.
    #[derive(Default, Clone)]
    struct Item {
        label: String,
        separator: bool,
        enabled: bool,
        checked: Option<(&'static str, bool)>,
        shortcut: Option<Vec<String>>,
        children: Vec<i32>,
    }

    #[derive(Default)]
    struct Tree {
        revision: u32,
        items: Vec<Item>,
    }

    impl Tree {
        fn properties(&self, id: i32, names: &[String]) -> Option<Props> {
            let item = self.items.get(usize::try_from(id).ok()?)?;
            let mut props = Props::new();
            let mut put = |name: &'static str, value: Value<'_>| {
                if names.is_empty() || names.iter().any(|n| n == name) {
                    if let Ok(value) = value.try_to_owned() {
                        props.insert(name.into(), value);
                    }
                }
            };
            if item.separator {
                put("type", Value::from("separator"));
                return Some(props);
            }
            if id != 0 {
                // an underscore marks the access key in dbusmenu labels.
                put("label", Value::from(item.label.replace('_', "__")));
            }
            if !item.enabled {
                put("enabled", Value::from(false));
            }
            if let Some((kind, checked)) = item.checked {
                put("toggle-type", Value::from(kind));
                put("toggle-state", Value::from(i32::from(checked)));
            }
            if let Some(keys) = &item.shortcut {
                put("shortcut", Value::from(vec![keys.clone()]));
            }
            if !item.children.is_empty() {
                put("children-display", Value::from("submenu"));
            }
            Some(props)
        }

        fn layout(&self, id: i32, depth: i32, names: &[String]) -> Option<Layout> {
            let item = self.items.get(usize::try_from(id).ok()?)?;
            let children = if depth == 0 { Vec::new() } else { item.children.iter().filter_map(|c| self.layout(*c, depth - 1, names)).filter_map(as_value).collect() };
            Some((id, self.properties(id, names)?, children))
        }
    }

    struct DbusMenu {
        tree: Arc<Mutex<Tree>>,
        clicks: UnboundedSender<i32>,
    }

    #[zbus::interface(name = "com.canonical.dbusmenu")]
    impl DbusMenu {
        fn get_layout(&self, parent_id: i32, recursion_depth: i32, property_names: Vec<String>) -> zbus::fdo::Result<(u32, Layout)> {
            let tree = self.tree.lock().unwrap();
            let layout = tree.layout(parent_id, recursion_depth, &property_names).ok_or_else(|| zbus::fdo::Error::InvalidArgs("parentId not found".into()))?;
            Ok((tree.revision, layout))
        }

        fn get_group_properties(&self, ids: Vec<i32>, property_names: Vec<String>) -> Vec<(i32, Props)> {
            let tree = self.tree.lock().unwrap();
            let all: Vec<i32> = if ids.is_empty() { (0..tree.items.len() as i32).collect() } else { ids };
            all.into_iter().filter_map(|id| tree.properties(id, &property_names).map(|p| (id, p))).collect()
        }

        fn get_property(&self, id: i32, name: String) -> zbus::fdo::Result<OwnedValue> {
            let tree = self.tree.lock().unwrap();
            tree.properties(id, std::slice::from_ref(&name)).and_then(|mut p| p.remove(name.as_str())).ok_or_else(|| zbus::fdo::Error::InvalidArgs("no such property".into()))
        }

        fn event(&self, id: i32, event_id: String, _data: OwnedValue, _timestamp: u32) {
            if event_id == "clicked" {
                self.clicks.unbounded_send(id).ok();
            }
        }

        fn event_group(&self, events: Vec<(i32, String, OwnedValue, u32)>) -> Vec<i32> {
            for (id, event_id, ..) in events {
                if event_id == "clicked" {
                    self.clicks.unbounded_send(id).ok();
                }
            }
            Vec::new()
        }

        /// the layout is always current, so nothing needs updating before a menu opens.
        fn about_to_show(&self, _id: i32) -> bool {
            false
        }

        fn about_to_show_group(&self, _ids: Vec<i32>) -> (Vec<i32>, Vec<i32>) {
            (Vec::new(), Vec::new())
        }

        #[zbus(property)]
        fn version(&self) -> u32 {
            3
        }

        #[zbus(property)]
        fn text_direction(&self) -> &str {
            "ltr"
        }

        #[zbus(property)]
        fn status(&self) -> &str {
            "normal"
        }

        #[zbus(property)]
        fn icon_theme_path(&self) -> Vec<String> {
            Vec::new()
        }
    }

    /// the served menus and the action behind each id.
    pub struct AppMenu {
        conn: Connection,
        tree: Arc<Mutex<Tree>>,
        actions: Vec<Option<Box<dyn Action>>>,
    }

    impl AppMenu {
        pub fn start(clicks: UnboundedSender<i32>) -> Option<Self> {
            let tree = Arc::new(Mutex::new(Tree::default()));
            let conn = Builder::session().ok()?.serve_at(PATH, DbusMenu { tree: tree.clone(), clicks }).ok()?.build().ok()?;
            Some(Self { conn, tree, actions: Vec::new() })
        }

        /// points the window's global menu here.
        pub fn attach(&self, window: &Window) {
            if let Some(name) = self.conn.unique_name() {
                window.set_app_menu_address(name.as_str(), PATH);
            }
        }

        /// serves what `cx.set_menus` was last given.
        pub fn publish(&mut self, cx: &App) {
            let Some(menus) = cx.get_menus() else { return };
            let keymap = cx.key_bindings();
            let keymap = keymap.borrow();
            let mut items = vec![Item { enabled: true, ..Item::default() }];
            let mut actions: Vec<Option<Box<dyn Action>>> = vec![None];
            let mut add = |item: Item, action: Option<Box<dyn Action>>| {
                items.push(item);
                actions.push(action);
                (items.len() - 1) as i32
            };
            fn walk(menu: &OwnedMenu, keymap: &gpui::Keymap, add: &mut dyn FnMut(Item, Option<Box<dyn Action>>) -> i32) -> i32 {
                let mut children = Vec::new();
                for entry in &menu.items {
                    let id = match entry {
                        OwnedMenuItem::Separator => add(Item { separator: true, ..Item::default() }, None),
                        OwnedMenuItem::Submenu(sub) => walk(sub, keymap, add),
                        OwnedMenuItem::SystemMenu(_) => continue,
                        OwnedMenuItem::Action { name, action, checked, disabled, .. } => {
                            let shortcut = keymap.bindings_for_action(action.as_ref()).last().and_then(shortcut);
                            let checked = super::toggle_type(action.as_ref()).map(|kind| (kind, *checked));
                            add(Item { label: name.clone(), enabled: !disabled, checked, shortcut, ..Item::default() }, Some(action.boxed_clone()))
                        }
                    };
                    children.push(id);
                }
                add(Item { label: menu.name.to_string(), enabled: !menu.disabled, children, ..Item::default() }, None)
            }
            let roots: Vec<i32> = menus.iter().map(|m| walk(m, &keymap, &mut add)).collect();
            items[0].children = roots;
            let revision = {
                let mut tree = self.tree.lock().unwrap();
                tree.revision += 1;
                tree.items = items;
                tree.revision
            };
            self.actions = actions;
            self.conn.emit_signal(None::<&str>, PATH, INTERFACE, "LayoutUpdated", &(revision, 0i32)).ok();
        }

        pub fn action(&self, id: i32) -> Option<Box<dyn Action>> {
            self.actions.get(usize::try_from(id).ok()?)?.as_ref().map(|a| a.boxed_clone())
        }
    }

    fn as_value((id, props, children): Layout) -> Option<OwnedValue> {
        Value::from(StructureBuilder::new().add_field(id).add_field(props).add_field(children).build().ok()?).try_to_owned().ok()
    }

    /// Qt's key names, which Plasma's menu reads.
    fn shortcut(binding: &KeyBinding) -> Option<Vec<String>> {
        let [stroke] = binding.keystrokes() else { return None };
        let m = stroke.modifiers();
        let mut keys: Vec<String> = [(m.control, "Control"), (m.alt, "Alt"), (m.shift, "Shift"), (m.platform, "Super")].into_iter().filter(|(on, _)| *on).map(|(_, k)| k.to_string()).collect();
        let key = stroke.key();
        keys.push(match key {
            "left" | "right" | "up" | "down" | "space" => {
                let mut name = key.chars();
                name.next().map(|c| c.to_uppercase().chain(name).collect()).unwrap_or_default()
            }
            _ if key.len() > 1 && key.starts_with('f') && key[1..].parse::<u8>().is_ok() => key.to_uppercase(),
            _ if key.chars().count() == 1 => key.to_uppercase(),
            _ => return None,
        });
        Some(keys)
    }
}

impl Shell {
    /// refreshes the served menus when what they show changed.
    pub fn app_menu_sync(&mut self, window: &Window, cx: &mut App) {
        let state = self.menu_state(window);
        if self.app_menu_state == Some(state) {
            return;
        }
        self.app_menu_state = Some(state);
        cx.set_menus(menus(state));
        #[cfg(target_os = "linux")]
        if let Some(menu) = self.app_menu.as_mut() {
            menu.publish(cx);
        }
    }

    pub fn menu_state(&self, window: &Window) -> MenuState {
        let tokens_w = self.window_tokens_w(window);
        let has_song = self.current_song().is_some();
        let station = self.player.station.is_some();
        let view_shown = has_song && (self.expanded || (self.prefs.mode == PlayerMode::Dock && tokens_w >= crate::theme::size::DOCK_MIN_WINDOW));
        let view = self.shown_view();
        MenuState {
            mini_open: self.mini.is_open(),
            has_song,
            playing: self.player.playing,
            station,
            shuffle: self.player.shuffle,
            repeat: self.player.repeat,
            signing_in: self.connect.is_some(),
            sidebar_shown: self.sidebar_shown(tokens_w),
            lyrics_shown: view_shown && view == DockView::Lyrics && !station,
            queue_shown: view_shown && view == DockView::Queue,
            expanded: self.expanded,
            may_have_lyrics: self.may_have_lyrics(),
            can_go_back: self.history_pos > 0,
            can_go_forward: self.history_pos + 1 < self.history.len(),
            favorites: self.favorites_on,
        }
    }

    pub fn sidebar_shown(&self, tokens_w: f32) -> bool {
        if tokens_w >= crate::theme::size::SIDEBAR_MIN_WINDOW { self.prefs.sidebar_open } else { self.sidebar_drawer }
    }

    pub fn window_tokens_w(&self, window: &Window) -> f32 {
        f32::from(self.edge.content_size(window.viewport_size()).width) / (crate::theme::BASE_SCALE * self.theme.zoom)
    }

    pub fn shortcut_blocked(&self) -> bool {
        self.connect.is_some() || self.dialog_open() || (!self.app_menu_click && (self.focused_target().is_some() || self.menu.is_some() || self.controls.select.is_some()))
    }

    pub fn menu_command(&mut self, window: &mut Window, cx: &mut Context<Self>, enabled: impl Fn(&MenuState) -> bool, run: impl FnOnce(&mut Self, &mut Window, &mut Context<Self>)) {
        if self.shortcut_blocked() || !enabled(&self.menu_state(window)) {
            cx.propagate();
            return;
        }
        run(self, window, cx);
    }

    pub fn menu_play_pause(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.app_menu_click && self.roundup_takeover(&navia_integrations::PlayerCommand::PlayPause, cx) {
            return;
        }
        let keyboard_button = !self.app_menu_click && crate::focus::keyboard() && crate::focus::focused_kind(window, cx) == Some(crate::focus::StopKind::Button);
        let taken = !self.app_menu_click && (self.roundup_open() || self.menu.is_some() || self.controls.select.is_some() || self.focused_target().is_some());
        if self.connect.is_some() || keyboard_button || taken || (self.app_menu_click && self.dialog_open()) {
            cx.propagate();
            return;
        }
        self.toggle_play(cx);
    }

    pub fn toggle_player_view(&mut self, view: DockView, window: &mut Window, cx: &mut Context<Self>) {
        let state = self.menu_state(window);
        let showing = match view {
            DockView::Lyrics => state.lyrics_shown,
            DockView::Queue => state.queue_shown,
            DockView::Artwork => false,
        };
        if showing {
            self.set_view(DockView::Artwork, cx);
            return;
        }
        let shown = self.expanded || (self.prefs.mode == PlayerMode::Dock && self.window_tokens_w(window) >= crate::theme::size::DOCK_MIN_WINDOW);
        if shown {
            self.set_view(view, cx);
        } else {
            let can_dock = self.window_tokens_w(window) >= crate::theme::size::DOCK_MIN_WINDOW;
            self.open_side_view(view, can_dock, cx);
        }
    }

    pub fn toggle_full_screen_player(&mut self, cx: &mut Context<Self>) {
        self.expanded = !self.expanded;
        cx.notify();
    }

    pub fn go_to_page(&mut self, ix: usize, cx: &mut Context<Self>) {
        let Some((_, route)) = crate::view_sidebar::go_pages().into_iter().nth(ix) else { return };
        self.navigate(route, cx);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn state() -> MenuState {
        MenuState {
            mini_open: false,
            has_song: true,
            playing: true,
            station: false,
            shuffle: false,
            repeat: Repeat::All,
            signing_in: false,
            sidebar_shown: true,
            lyrics_shown: false,
            queue_shown: true,
            expanded: false,
            may_have_lyrics: true,
            can_go_back: false,
            can_go_forward: false,
            favorites: true,
        }
    }

    fn item<'a>(menus: &'a [Menu], menu: &str, label: &str) -> &'a MenuItem {
        let menu = menus.iter().find(|m| m.name == menu).expect("menu");
        menu.items.iter().find(|i| matches!(i, MenuItem::Action { name, .. } if name == label)).expect("item")
    }

    fn enabled(item: &MenuItem) -> bool {
        matches!(item, MenuItem::Action { disabled: false, .. })
    }

    #[test]
    fn a_station_has_no_next_shuffle_or_repeat() {
        let menus = menus(MenuState { station: true, ..state() });
        assert!(!enabled(item(&menus, "Playback", "Next")));
        assert!(!enabled(item(&menus, "Playback", "Shuffle")));
        assert!(!enabled(item(&menus, "View", "Lyrics")));
        assert!(enabled(item(&menus, "Playback", "Pause")));
        assert!(enabled(item(&menus, "Playback", "Increase Volume")));
    }

    #[test]
    fn go_lists_back_forward_and_every_sidebar_page() {
        let menus = menus(state());
        let go = menus.iter().find(|m| m.name == "Go").unwrap();
        let pages = crate::view_sidebar::go_pages();
        assert_eq!(go.items.len(), 3 + pages.len());
        assert!(!enabled(item(&menus, "Go", "Back")));
        assert!(enabled(item(&menus, "Go", "All Playlists")));
        assert!(matches!(item(&menus, "View", "Queue"), MenuItem::Action { checked: true, .. }));
        assert!(matches!(item(&menus, "View", "Hide Sidebar"), MenuItem::Action { .. }));
    }
}
