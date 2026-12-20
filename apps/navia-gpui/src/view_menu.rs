//! Floating glass menus and their submenus. One menu is open at a time, drawn above everything.

use crate::ui::Tipped;
use crate::i18n::{tr, trf};
use std::rc::Rc;

use gpui::prelude::*;
use std::cell::RefCell;

use gpui::{AnyElement, Bounds, Context, Pixels, Point, ScrollHandle, SharedString, Window, anchored, deferred, div, point, px, relative};

use crate::pages::{Block, Route};
use crate::persist::PlayerMode;
use crate::shell::{Layout, Shell};
use crate::ui_controls::track_bounds;
use crate::theme::size::*;
use crate::ui::{glass_edge, icon};

pub type MenuAction = Rc<dyn Fn(&mut Shell, &mut Context<Shell>)>;

#[derive(Clone)]
pub enum MenuRow {
    Item {
        label: SharedString,
        icon: Option<MenuIcon>,
        checked: Option<bool>,
        /// A smaller second line under the label: why the row is disabled, or a detail like a receiver's model.
        reason: Option<SharedString>,
        /// Shows a spinner where the check would be.
        busy: bool,
        action: Option<MenuAction>,
        /// Drawn as a switch, and the menu stays open when it's flipped. Needs `checked`.
        toggle: bool,
        /// A keyboard shortcut shown dim at the end.
        shortcut: Option<SharedString>,
        /// How many songs a choice matches, shown dim before its check.
        count: Option<SharedString>,
        /// Opens this submenu beside the row on hover, click, Enter, Space or →.
        submenu: Option<Rc<Submenu>>,
        /// an icon button in the row above the list; the label is its tooltip.
        quick: bool,
    },
    Divider,
    /// Who is signed in, above the account menu's rows.
    Header { initial: SharedString, name: SharedString, host: SharedString },
    /// A section heading, like the Output menu's AirPlay, with a spinner while it fills. Not pressable.
    Heading { label: SharedString, icon: Option<&'static str>, busy: bool },
}

/// how a row reads: a menu's, or a select list's (taller, no icon, the chosen one marked at its end in the accent, lit
/// only as the list's active row).
#[derive(Clone, Copy, PartialEq)]
pub enum RowLook {
    /// lit only by the menu's state, so one row is lit at a time.
    Menu,
    /// a list that tracks no pointed row, lit by the pointer's hover.
    List,
    Select,
}

/// a row's icon: a named glyph, or the filled download mark of something downloaded.
#[derive(Clone, Copy)]
pub enum MenuIcon {
    Named(&'static str),
    Downloaded,
}

/// lead rows the filter never hides, then a list it narrows.
pub struct Submenu {
    pub lead: Vec<MenuRow>,
    pub items: Vec<MenuRow>,
    /// typing anywhere in the submenu goes to it.
    pub find: Option<&'static str>,
    /// Shown in place of the list when the filter matches nothing.
    pub empty: Option<&'static str>,
}

/// The open submenu: its parent row, its filter, and keyboard position.
pub struct SubmenuState {
    pub row: usize,
    pub query: String,
    /// The focused row among the shown ones, lead rows first. None when the field has focus or the pointer opened it.
    pub focused: Option<usize>,
    /// `focused` came from the pointer, so it shows without a key press.
    pub pointed: bool,
    pub scroll: ScrollHandle,
    bounds: Rc<RefCell<Bounds<Pixels>>>,
}

impl MenuRow {
    fn new_item(label: SharedString, icon: Option<&'static str>, checked: Option<bool>, reason: Option<SharedString>, action: Option<MenuAction>, toggle: bool) -> Self {
        MenuRow::Item { label, icon: icon.map(MenuIcon::Named), checked, reason, busy: false, action, toggle, shortcut: None, count: None, submenu: None, quick: false }
    }

    pub fn item(label: impl Into<SharedString>, icon: &'static str, action: impl Fn(&mut Shell, &mut Context<Shell>) + 'static) -> Self {
        Self::new_item(label.into(), Some(icon), None, None, Some(Rc::new(action)), false)
    }

    /// A row without an icon, such as a playlist in Add to Playlist's submenu.
    pub fn plain(label: impl Into<SharedString>, action: impl Fn(&mut Shell, &mut Context<Shell>) + 'static) -> Self {
        Self::new_item(label.into(), None, None, None, Some(Rc::new(action)), false)
    }

    pub fn submenu(label: impl Into<SharedString>, icon: &'static str, submenu: Submenu) -> Self {
        // never run; it marks the row as enabled for the keyboard.
        MenuRow::Item { label: label.into(), icon: Some(MenuIcon::Named(icon)), checked: None, reason: None, busy: false, action: Some(Rc::new(|_, _| {})), toggle: false, shortcut: None, count: None, submenu: Some(Rc::new(submenu)), quick: false }
    }

    pub fn toggle(label: impl Into<SharedString>, icon: &'static str, on: bool, action: impl Fn(&mut Shell, &mut Context<Shell>) + 'static) -> Self {
        Self::new_item(label.into(), Some(icon), Some(on), None, Some(Rc::new(action)), true)
    }

    fn label(&self) -> Option<&SharedString> {
        match self {
            MenuRow::Item { label, .. } => Some(label),
            _ => None,
        }
    }

    fn enabled(&self) -> bool {
        matches!(self, MenuRow::Item { action: Some(_), .. })
    }

    pub fn quick(mut self, glyph: MenuIcon) -> Self {
        if let MenuRow::Item { quick, icon, .. } = &mut self {
            *quick = true;
            *icon = Some(glyph);
        }
        self
    }

    fn is_quick(&self) -> bool {
        matches!(self, MenuRow::Item { quick: true, .. })
    }

    pub fn with_count(mut self, n: impl Into<SharedString>) -> Self {
        if let MenuRow::Item { count, .. } = &mut self {
            *count = Some(n.into());
        }
        self
    }

    pub fn with_icon(mut self, name: &'static str) -> Self {
        if let MenuRow::Item { icon, .. } = &mut self {
            *icon = Some(MenuIcon::Named(name));
        }
        self
    }

    pub fn with_shortcut(mut self, keys: impl Into<SharedString>) -> Self {
        if let MenuRow::Item { shortcut, .. } = &mut self {
            *shortcut = Some(keys.into());
        }
        self
    }

    /// A disabled row without an icon.
    pub fn plain_off(label: impl Into<SharedString>) -> Self {
        Self::new_item(label.into(), None, None, None, None, false)
    }

    pub fn disabled(label: impl Into<SharedString>, icon: &'static str, reason: &'static str) -> Self {
        Self::new_item(label.into(), Some(icon), None, Some(reason.into()), None, false)
    }

    /// a row off for now, saying why, with its icon or check kept.
    pub fn held(label: impl Into<SharedString>, icon: Option<&'static str>, checked: Option<bool>, reason: SharedString) -> Self {
        Self::new_item(label.into(), icon, checked, Some(reason), None, false)
    }

    /// A row with an optional `detail` line, a check, and a spinner while `busy`. Without `action` the row is disabled
    /// and the detail says why.
    pub fn detailed(label: impl Into<SharedString>, detail: Option<SharedString>, checked: bool, busy: bool, action: Option<MenuAction>) -> Self {
        MenuRow::Item { label: label.into(), icon: None, checked: Some(checked), reason: detail, busy, action, toggle: false, shortcut: None, count: None, submenu: None, quick: false }
    }

    pub fn directions(descending: bool, set: impl Fn(&mut Shell, bool, &mut Context<Shell>) + Clone + 'static) -> Vec<Self> {
        let down = set.clone();
        vec![MenuRow::Divider, MenuRow::check(tr("Ascending"), !descending, move |this, cx| set(this, false, cx)), MenuRow::check(tr("Descending"), descending, move |this, cx| down(this, true, cx))]
    }

    /// A radio-style row for sorts and filters.
    pub fn check(label: impl Into<SharedString>, on: bool, action: impl Fn(&mut Shell, &mut Context<Shell>) + 'static) -> Self {
        Self::new_item(label.into(), None, Some(on), None, Some(Rc::new(action)), false)
    }
}

pub type PickedSongs = Rc<dyn Fn(&mut Shell, Box<dyn FnOnce(&mut Shell, Vec<u32>, &mut Context<Shell>)>, &mut Context<Shell>)>;

#[derive(Clone)]
pub enum SongMenuFor {
    Songs,
    List(SongList),
}

pub type PlayList = Rc<dyn Fn(&mut Shell, bool, &mut Context<Shell>)>;

#[derive(Clone)]
pub struct SongList {
    pub source: navia_core::queue_order::QueueSource,
    pub favorite: Option<MenuRow>,
    pub download: Option<MenuRow>,
    pub downloads: bool,
    pub fetch: Option<PickedSongs>,
    pub play: Option<PlayList>,
    pub playable: Option<bool>,
    pub radio: Vec<MenuRow>,
    pub saves: bool,
    pub artist: Option<MenuRow>,
    pub share: Option<MenuRow>,
    pub shares: bool,
    pub info: Option<MenuRow>,
    pub tail: Vec<MenuRow>,
}

impl SongList {
    pub fn new(source: navia_core::queue_order::QueueSource) -> Self {
        Self { source, favorite: None, download: None, downloads: true, fetch: None, play: None, playable: None, radio: Vec::new(), saves: false, artist: None, share: None, shares: true, info: None, tail: Vec::new() }
    }

    pub fn heart(on: bool, toggle: impl Fn(&mut Shell, &mut Context<Shell>) + 'static) -> MenuRow {
        MenuRow::check(tr("Favorite"), on, toggle).quick(MenuIcon::Named(if on { "heart-fill" } else { "heart-regular" }))
    }
}

pub struct MenuState {
    pub rows: Vec<MenuRow>,
    pub position: Point<Pixels>,
    /// Aligns the menu's right edge to `position`, for buttons at the right of a toolbar.
    pub align_end: bool,
    pub focused: Option<usize>,
    /// The highlight only shows after a key press. The first row still has focus when the menu opens, so Enter works
    /// right away.
    pub keyboard: bool,
    /// Read-only text above the rows, like a smart playlist's rules. It wraps and scrolls.
    pub panel: Option<MenuPanel>,
    pub sub: Option<SubmenuState>,
    /// The output device menu. Its rows are rebuilt in place when the device list changes.
    pub outputs: bool,
    /// opened from the sidebar's Playlists heading, which keeps its "+" shown meanwhile.
    pub from_heading: bool,
    /// at least as wide as the pop-up button it opens over.
    min_w: Option<Pixels>,
    /// `focused` came from the pointer, so it shows without a key press.
    pointed: bool,
    /// the row under the pointer, taken up once the pointer stops heading into the open submenu.
    hovered: Option<usize>,
    /// the pointer's previous position over the menu, which its next move is measured from.
    last_point: Option<Point<Pixels>>,
    /// while the pointer heads into the submenu: the row it is over, where it stood and since when.
    aim_rest: Option<(Option<usize>, Point<Pixels>, std::time::Instant)>,
    /// whether this heading's check is pending.
    aim_check: bool,
    /// counts headings, so a late check only acts while it is still the latest.
    aim: u64,
    /// counts rows lit by the pointer, so a submenu opens only if its row is still the latest.
    opening: u64,
    /// Where the menu and each row were last drawn, for placing submenus.
    bounds: Rc<RefCell<Bounds<Pixels>>>,
    row_bounds: Vec<Rc<RefCell<Bounds<Pixels>>>>,
}

pub struct MenuPanel {
    /// The rules as one sentence, shown first.
    pub sentence: Option<SharedString>,
    pub heading: Option<SharedString>,
    pub lines: Vec<SharedString>,
    pub footnote: Option<SharedString>,
    pub scroll: ScrollHandle,
}

/// kept from the window's edges.
pub(crate) const EDGE: f32 = 10.0;

impl Shell {
    /// How far floating panels stay inside the window. `EDGE` past the window frame's shadow and resize border, so
    /// nothing runs past the visible edge.
    pub fn float_margin(&self) -> gpui::Edges<Pixels> {
        self.float_margin_by(px(EDGE))
    }

    /// the window's edge plus `edge`, for a float with its own distance from the edge.
    pub fn float_margin_by(&self, edge: Pixels) -> gpui::Edges<Pixels> {
        gpui::Edges { top: self.edge.top + edge, right: self.edge.right + edge, bottom: self.edge.bottom + edge, left: self.edge.left + edge }
    }

    pub fn open_menu(&mut self, rows: Vec<MenuRow>, position: Point<Pixels>, align_end: bool, cx: &mut Context<Self>) {
        let focused = rows.iter().position(MenuRow::enabled);
        let row_bounds = rows.iter().map(|_| Rc::default()).collect();
        self.menu = Some(MenuState { rows, position, align_end, focused, keyboard: false, panel: None, sub: None, outputs: false, from_heading: false, min_w: None, pointed: false, hovered: None, last_point: None, aim_rest: None, aim_check: false, aim: 0, opening: 0, bounds: Rc::default(), row_bounds });
        self.leave_menu_find();
        cx.notify();
    }

    /// a pop-up button's menu, as the platforms open one: the `chosen` row over `button` with the labels lined up
    /// (`text_inset` is where the button's text starts), and at least the button's width. `rows` are one height.
    pub fn open_menu_over(&mut self, rows: Vec<MenuRow>, chosen: usize, button: Bounds<Pixels>, text_inset: Pixels, cx: &mut Context<Self>) {
        let t = self.theme;
        let lead = if Self::menu_checks(&rows) { MENU_CHECK_PAD + MENU_CHECK + MENU_CHECK_GAP } else { MENU_ROW_PAD_X };
        let x = button.left() + text_inset - t.s(MENU_PAD + lead);
        let y = button.center().y - t.s(MENU_PAD) - t.s(MENU_ROW_H) * (chosen as f32 + 0.5);
        self.open_menu(rows, point(x, y), false, cx);
        if let Some(menu) = self.menu.as_mut() {
            menu.focused = Some(chosen);
            menu.min_w = Some(button.size.width);
        }
    }

    /// Opens a menu led by read-only text, left-aligned under `position`.
    pub fn open_panel_menu(&mut self, panel: MenuPanel, rows: Vec<MenuRow>, position: Point<Pixels>, cx: &mut Context<Self>) {
        self.open_menu(rows, position, false, cx);
        if let Some(menu) = self.menu.as_mut() {
            menu.panel = Some(panel);
        }
    }

    /// a panel's text has nothing to focus, so these keys scroll it.
    fn panel_scroll(&mut self, key: &str, cx: &mut Context<Self>) -> bool {
        let step = self.theme.s(40.0);
        let Some(panel) = self.menu.as_ref().and_then(|m| m.panel.as_ref()) else { return false };
        let page = panel.scroll.bounds().size.height - step;
        let max = panel.scroll.max_offset().y;
        if max <= px(0.0) {
            return false;
        }
        let y = -panel.scroll.offset().y;
        let next = match key {
            "down" => y + step,
            "up" => y - step,
            "pagedown" => y + page,
            "pageup" => y - page,
            "home" => px(0.0),
            "end" => max,
            _ => return false,
        };
        panel.scroll.set_offset(point(px(0.0), -next.clamp(px(0.0), max)));
        cx.notify();
        true
    }

    pub fn close_menu(&mut self, cx: &mut Context<Self>) {
        self.menu = None;
        self.leave_menu_find();
        cx.notify();
    }

    /// The submenu's filter gives the keyboard back.
    fn leave_menu_find(&mut self) {
        if self.controls.text == Some(crate::ui_controls::TextTarget::MenuFind) {
            self.controls.text = None;
        }
    }

    pub fn menu_find_focused(&self) -> bool {
        self.controls.text == Some(crate::ui_controls::TextTarget::MenuFind)
    }

    /// Opens row `index`'s submenu. From the keyboard or a click, focus moves into it, to the filter if it has one.
    pub fn open_submenu(&mut self, index: usize, keyboard: bool, cx: &mut Context<Self>) {
        let Some(menu) = self.menu.as_mut() else { return };
        let Some(MenuRow::Item { submenu: Some(spec), action: Some(_), .. }) = menu.rows.get(index) else { return };
        let has_find = spec.find.is_some();
        if menu.sub.as_ref().is_some_and(|s| s.row == index) && !keyboard {
            return;
        }
        let first = (!has_find).then(|| Self::sub_rows(spec, "").iter().position(MenuRow::enabled)).flatten();
        menu.sub = Some(SubmenuState { row: index, query: String::new(), focused: if keyboard { first } else { None }, pointed: false, scroll: ScrollHandle::new(), bounds: Rc::default() });
        menu.focused = Some(index);
        if keyboard {
            menu.keyboard = true;
        }
        self.leave_menu_find();
        if keyboard && has_find {
            self.focus_field(crate::ui_controls::TextTarget::MenuFind, cx);
        }
        cx.notify();
    }

    /// ← or Esc closes a submenu and puts focus back on its row.
    pub fn submenu_back(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(menu) = self.menu.as_mut() else { return false };
        let Some(sub) = menu.sub.take() else { return false };
        menu.focused = Some(sub.row);
        menu.keyboard = true;
        self.leave_menu_find();
        cx.notify();
        true
    }

    /// the pointer moved over the menu: the row under it is lit and opens its submenu, and an open submenu closes, unless
    /// this move heads into that submenu. then the lit row stays, at most `SUBMENU_AIM_CHECK` from the heading's start,
    /// `SUBMENU_AIM_GIVE_UP` from its last new row, or `SUBMENU_AIM_REST` resting on another row.
    fn menu_pointer(&mut self, at: Point<Pixels>, cx: &mut Context<Self>) {
        use crate::theme::motion::{SUBMENU_AIM_CHECK, SUBMENU_AIM_GIVE_UP, SUBMENU_AIM_REST};
        let (widen, still) = (SUBMENU_AIM_WIDEN, self.theme.s(SUBMENU_AIM_STILL));
        let Some(menu) = self.menu.as_mut() else { return };
        let from = menu.last_point.replace(at);
        let row = menu.row_bounds.iter().position(|b| b.borrow().contains(&at)).filter(|&i| matches!(menu.rows.get(i), Some(MenuRow::Item { .. })));
        menu.hovered = row;
        let heading = menu.sub.as_ref().is_some_and(|sub| row != Some(sub.row) && from.is_some_and(|from| heads_into(from, at, *sub.bounds.borrow(), widen)));
        if heading {
            let now = std::time::Instant::now();
            let rest = menu.aim_rest.get_or_insert((row, at, now));
            let taken = if now >= rest.2 + std::time::Duration::from_secs_f32(SUBMENU_AIM_GIVE_UP) {
                true
            } else if rest.0 == row {
                let moved = (at.x - rest.1.x).abs() + (at.y - rest.1.y).abs();
                if moved > still {
                    rest.1 = at;
                }
                moved <= still && now >= rest.2 + std::time::Duration::from_secs_f32(SUBMENU_AIM_REST)
            } else {
                *rest = (row, at, now);
                false
            };
            if !taken {
                if !menu.aim_check {
                    menu.aim_check = true;
                    let aim = menu.aim;
                    cx.spawn(async move |this, cx| {
                        cx.background_executor().timer(std::time::Duration::from_secs_f32(SUBMENU_AIM_CHECK)).await;
                        let _ = this.update(cx, |this, cx| {
                            let Some(menu) = this.menu.as_ref() else { return };
                            if menu.aim == aim {
                                let row = menu.hovered;
                                this.point_menu_row(row, cx);
                            }
                        });
                    })
                    .detach();
                }
                return;
            }
        }
        self.point_menu_row(row, cx);
    }

    /// lights `row` for the pointer, opening its submenu after `SUBMENU_OPEN_DELAY` and closing another. off a row, an
    /// open submenu and its row stay.
    fn point_menu_row(&mut self, row: Option<usize>, cx: &mut Context<Self>) {
        let Some(menu) = self.menu.as_mut() else { return };
        menu.aim_rest = None;
        menu.aim_check = false;
        menu.aim += 1;
        let Some(i) = row else {
            if menu.sub.is_none() && menu.pointed {
                menu.pointed = false;
                cx.notify();
            }
            return;
        };
        if menu.sub.as_ref().is_some_and(|s| s.row == i) || (menu.pointed && !menu.keyboard && menu.focused == Some(i)) {
            return;
        }
        let item = menu.rows.get(i);
        let enabled = item.is_some_and(MenuRow::enabled);
        let opens = enabled && item.is_some_and(|r| !r.is_quick() && matches!(r, MenuRow::Item { submenu: Some(_), .. }));
        if menu.sub.take().is_some() {
            self.leave_menu_find();
        }
        let Some(menu) = self.menu.as_mut() else { return };
        menu.focused = enabled.then_some(i);
        menu.pointed = enabled;
        menu.keyboard = false;
        menu.opening += 1;
        if opens {
            let opening = menu.opening;
            cx.spawn(async move |this, cx| {
                cx.background_executor().timer(std::time::Duration::from_secs_f32(crate::theme::motion::SUBMENU_OPEN_DELAY)).await;
                let _ = this.update(cx, |this, cx| {
                    let Some(menu) = this.menu.as_ref() else { return };
                    if menu.opening == opening && menu.pointed && menu.focused == Some(i) && menu.sub.is_none() {
                        this.open_submenu(i, false, cx);
                    }
                });
            })
            .detach();
        }
        cx.notify();
    }

    /// the pointer left the menu: its row goes dark, unless it opened the submenu.
    fn menu_pointer_left(&mut self, cx: &mut Context<Self>) {
        let Some(menu) = self.menu.as_mut() else { return };
        menu.hovered = None;
        menu.last_point = None;
        menu.aim_rest = None;
        menu.aim_check = false;
        menu.aim += 1;
        if menu.sub.is_none() && menu.pointed {
            menu.pointed = false;
            cx.notify();
        }
    }

    /// a submenu row under the pointer, or none when the pointer leaves it.
    fn point_sub_row(&mut self, k: usize, hovered: bool, cx: &mut Context<Self>) {
        let Some(sub) = self.menu.as_mut().and_then(|m| m.sub.as_mut()) else { return };
        if hovered {
            sub.focused = Some(k);
            sub.pointed = true;
        } else if sub.focused == Some(k) && sub.pointed {
            sub.focused = None;
        } else {
            return;
        }
        cx.notify();
    }

    /// The submenu's rows as shown: lead rows, then items matching the filter.
    fn sub_rows(spec: &Submenu, query: &str) -> Vec<MenuRow> {
        let needle = navia_core::library::text::Needle::new(query);
        let mut rows = spec.lead.clone();
        rows.extend(spec.items.iter().filter(|r| needle.is_empty() || r.label().is_some_and(|l| needle.matches(&l))).cloned());
        rows
    }

    fn sub_counts(spec: &Submenu, query: &str) -> (usize, usize) {
        let shown = Self::sub_rows(spec, query).len();
        (spec.lead.len(), shown - spec.lead.len())
    }

    fn open_sub_spec(&self) -> Option<(Rc<Submenu>, String)> {
        let menu = self.menu.as_ref()?;
        let sub = menu.sub.as_ref()?;
        match menu.rows.get(sub.row) {
            Some(MenuRow::Item { submenu: Some(spec), .. }) => Some((spec.clone(), sub.query.clone())),
            _ => None,
        }
    }

    pub fn menu_find_text(&self) -> String {
        self.menu.as_ref().and_then(|m| m.sub.as_ref()).map(|s| s.query.clone()).unwrap_or_default()
    }

    pub fn set_menu_find_text(&mut self, value: String, cx: &mut Context<Self>) {
        if let Some(sub) = self.menu.as_mut().and_then(|m| m.sub.as_mut()) {
            sub.query = value;
            sub.focused = None;
            sub.scroll.set_offset(point(px(0.0), px(0.0)));
        }
        cx.notify();
    }

    /// Arrow keys in a submenu move through the filter field and enabled rows, wrapping.
    fn submenu_move(&mut self, delta: i32, last: Option<bool>, cx: &mut Context<Self>) {
        let Some((spec, query)) = self.open_sub_spec() else { return };
        let rows = Self::sub_rows(&spec, &query);
        let mut stops: Vec<Option<usize>> = Vec::new();
        if spec.find.is_some() {
            stops.push(None);
        }
        stops.extend(rows.iter().enumerate().filter(|(_, r)| r.enabled()).map(|(i, _)| Some(i)));
        if stops.is_empty() {
            return;
        }
        let current = if self.menu_find_focused() { Some(None) } else { self.menu.as_ref().and_then(|m| m.sub.as_ref()).and_then(|s| s.focused).map(Some) };
        let at = current.and_then(|c| stops.iter().position(|s| *s == c));
        let next = match (last, at) {
            (Some(true), _) => stops.len() - 1,
            (Some(false), _) => 0,
            (None, Some(i)) => (i as i32 + delta).rem_euclid(stops.len() as i32) as usize,
            (None, None) if delta >= 0 => 0,
            (None, None) => stops.len() - 1,
        };
        let target = stops[next];
        if let Some(sub) = self.menu.as_mut().and_then(|m| m.sub.as_mut()) {
            sub.focused = target;
            if let Some(i) = target {
                Self::scroll_sub_to(sub, &spec, i, self.theme.s(MENU_ROW_H));
            }
        }
        if let Some(menu) = self.menu.as_mut() {
            menu.keyboard = true;
        }
        match target {
            None => self.focus_field(crate::ui_controls::TextTarget::MenuFind, cx),
            Some(_) => self.leave_menu_find(),
        }
        cx.notify();
    }

    /// Keeps a focused list row in view inside the submenu's scrolling list.
    fn scroll_sub_to(sub: &SubmenuState, spec: &Submenu, shown_ix: usize, row_h: Pixels) {
        let Some(list_ix) = shown_ix.checked_sub(spec.lead.len()) else { return };
        let top = row_h * list_ix as f32;
        let view = sub.scroll.bounds().size.height;
        let y = -sub.scroll.offset().y;
        let next = if top < y { top } else if top + row_h > y + view { top + row_h - view } else { return };
        sub.scroll.set_offset(point(px(0.0), -next));
    }

    /// Runs the shown submenu row `shown_ix`. Every submenu row closes the whole menu.
    fn run_sub_row(&mut self, shown_ix: usize, cx: &mut Context<Self>) {
        let Some((spec, query)) = self.open_sub_spec() else { return };
        let Some(MenuRow::Item { action: Some(action), .. }) = Self::sub_rows(&spec, &query).get(shown_ix).cloned() else { return };
        self.close_menu(cx);
        action(self, cx);
        cx.notify();
    }

    /// Enter in a submenu runs the focused row, or the first match when the filter has focus.
    fn submenu_activate(&mut self, cx: &mut Context<Self>) -> bool {
        let Some((spec, query)) = self.open_sub_spec() else { return false };
        if self.menu_find_focused() {
            let (lead, matched) = Self::sub_counts(&spec, &query);
            if !query.trim().is_empty() && matched > 0 {
                self.run_sub_row(lead, cx);
            }
            return true;
        }
        match self.menu.as_ref().and_then(|m| m.sub.as_ref()).and_then(|s| s.focused) {
            Some(i) => {
                self.run_sub_row(i, cx);
                true
            }
            None => false,
        }
    }

    /// `play` does what a double-click on the row does.
    pub fn play_row_item(play: impl Fn(&mut Shell, &mut Context<Shell>) + 'static) -> MenuRow {
        MenuRow::item(tr("Play"), "play-regular", play)
    }

    /// the Play row for songs with no list around them: they become the queue.
    pub fn play_songs_row(songs: &[u32]) -> MenuRow {
        let songs = songs.to_vec();
        Self::play_row_item(move |this, cx| this.play_songs(songs.clone(), 0, false, cx))
    }

    /// Pause for the song that's playing, Play (resume) for it while paused.
    fn play_pause_row(&self) -> MenuRow {
        let (label, glyph) = if self.player.playing { (tr("Pause"), "pause-lines-regular") } else { (tr("Play"), "play-regular") };
        MenuRow::item(label, glyph, |this, cx| this.toggle_play(cx))
    }

    /// on the current song `play` becomes Pause or resume; `remove` sits in Add to Playlist's group.
    pub fn song_rows(&self, songs: &[u32], play: Option<MenuRow>, remove: Option<MenuRow>) -> Vec<MenuRow> {
        self.song_rows_with(songs, play, remove, SongMenuFor::Songs)
    }

    pub fn song_rows_with(&self, songs: &[u32], play: Option<MenuRow>, remove: Option<MenuRow>, kind: SongMenuFor) -> Vec<MenuRow> {
        let current = self.player.station.is_none() && matches!(songs, [s] if self.player.song_ix == Some(*s as usize));
        let play = if current { Some(self.play_pause_row()) } else { play };
        let lead = |mut rows: Vec<MenuRow>| {
            if let Some(play) = play.clone() {
                rows.push(play);
                rows.push(MenuRow::Divider);
            }
            rows
        };
        if let SongMenuFor::List(list) = kind {
            return self.list_rows(songs, list);
        }
        if songs.len() > 1 {
            let count = crate::i18n::fmt_int(songs.len() as i64);
            let mut rows = lead(self.song_quick_rows(songs, SharedString::default(), true));
            if self.favorites_on {
                rows.push(Self::song_queue_row(songs));
                rows.push(MenuRow::Divider);
            }
            rows.push(self.add_to_playlist_row(trf("Add {n} to Playlist", &[("n", &count)]), songs.to_vec(), SharedString::default()));
            rows.extend(remove);
            rows.push(MenuRow::Divider);
            rows.push(self.share_songs_row(songs));
            return rows;
        }
        let Some(&song_ix) = songs.first() else { return Vec::new() };
        let Some(song) = self.song_peek(song_ix) else { return Vec::new() };
        let mut rows = lead(self.song_quick_rows(songs, song.title.clone(), true));
        if self.favorites_on {
            rows.push(Self::song_queue_row(songs));
        }
        // hidden once the server has nothing for this song; unknown stays offered since asking is slow.
        if !self.no_song_radio.contains(&song.id) {
            rows.push(MenuRow::item(tr("Song Radio"), "radio-regular", move |this, cx| this.start_song_radio(song_ix, cx)));
        }
        rows.extend(self.not_recommended_song_row(song.id.clone(), song.title.clone()));
        rows.push(MenuRow::Divider);
        rows.push(self.add_to_playlist_row(tr("Add to Playlist"), songs.to_vec(), song.title.clone()));
        rows.extend(remove);
        rows.push(MenuRow::Divider);
        let album = song.album_id.clone();
        rows.push(MenuRow::item(tr("Go to Album"), "disc-regular", move |this, cx| this.navigate(Route::Album(album.clone()), cx)));
        rows.extend(self.go_to_artist_row(self.linked_artists(&self.song_artist_pieces(&song)), None));
        rows.push(self.share_songs_row(&[song_ix]));
        rows.push(self.info_row(crate::view_info::InfoTarget::Song(song.id.clone())));
        rows
    }

    pub fn play_rows(can: bool, play: PlayList) -> Vec<MenuRow> {
        [(tr("Play"), "play-regular", false), (tr("Shuffle"), "shuffle-regular", true)]
            .into_iter()
            .map(|(label, icon, shuffle)| {
                if !can {
                    return MenuRow::disabled(label, icon, tr("No songs to play"));
                }
                let play = play.clone();
                MenuRow::item(label, icon, move |this, cx| play(this, shuffle, cx))
            })
            .collect()
    }

    pub fn list_rows(&self, songs: &[u32], list: SongList) -> Vec<MenuRow> {
        let can = list.playable.unwrap_or(!songs.is_empty());
        let name = SharedString::from(crate::view_queue::source_title(&list.source));
        let picked: PickedSongs = list.fetch.clone().unwrap_or_else(|| {
            let given = Rc::new(songs.to_vec());
            Rc::new(move |this, act, cx| {
                if !given.is_empty() {
                    act(this, given.as_ref().clone(), cx)
                }
            })
        });
        let run = |act: fn(&mut Shell, Vec<u32>, &mut Context<Shell>)| {
            let picked = picked.clone();
            move |this: &mut Shell, cx: &mut Context<Shell>| picked(this, Box::new(act), cx)
        };
        let adding = |quick: bool| {
            let row = if can { self.add_picked_to_playlist_row(tr("Add to Playlist"), name.clone(), picked.clone()) } else { MenuRow::disabled(tr("Add to Playlist"), "list-plus-regular", tr("No songs to add")) };
            if quick { row.quick(MenuIcon::Named("plus-regular")) } else { row }
        };
        let mut rows: Vec<MenuRow> = Vec::new();
        let queue = if can { MenuRow::item(tr("Add to Queue"), "queue-regular", run(|this, found, cx| this.add_to_queue(&found, cx))) } else { MenuRow::disabled(tr("Add to Queue"), "queue-regular", tr("No songs to play")) };
        // where the server has favorites off, Add to Queue takes the heart's place.
        let queue_quick = list.favorite.is_some() && !self.favorites_on;
        match list.favorite.clone() {
            Some(favorite) if self.favorites_on => rows.push(favorite),
            Some(_) => rows.push(queue.clone().quick(MenuIcon::Named("queue-regular"))),
            None => {}
        }
        match list.download.clone() {
            Some(own) => rows.push(own),
            None if list.downloads && !songs.is_empty() => rows.push(self.song_download_row(songs)),
            None => {}
        }
        let next = if can {
            MenuRow::item(tr("Play Next"), "arrow-bend-up-right-regular", run(|this, found, cx| this.play_next(&found, cx)))
        } else {
            MenuRow::disabled(tr("Play Next"), "arrow-bend-up-right-regular", tr("No songs to play"))
        };
        rows.push(next.quick(MenuIcon::Named("arrow-bend-up-right-regular")));
        rows.push(adding(true));
        let play = list.play.clone().unwrap_or_else(|| {
            let (picked, source) = (picked.clone(), list.source.clone());
            Rc::new(move |this: &mut Shell, shuffle: bool, cx: &mut Context<Shell>| {
                let source = source.clone();
                picked(
                    this,
                    Box::new(move |this, found, cx| {
                        this.play_source = Some(source);
                        this.play_songs(found, 0, shuffle, cx)
                    }),
                    cx,
                )
            })
        });
        rows.extend(Self::play_rows(can, play));
        if !queue_quick || !list.radio.is_empty() {
            rows.push(MenuRow::Divider);
        }
        if !queue_quick {
            rows.push(queue);
        }
        rows.extend(list.radio.clone());
        rows.push(MenuRow::Divider);
        rows.push(adding(false));
        if list.saves && can {
            let (picked, save_name) = (picked.clone(), name.to_string());
            rows.push(MenuRow::item(tr("Save as Playlist"), "plus-regular", move |this, cx| {
                let save_name = save_name.clone();
                picked(this, Box::new(move |this, found, cx| this.save_mix(save_name, found, cx)), cx)
            }));
        }
        rows.push(MenuRow::Divider);
        rows.extend(list.artist.clone());
        match list.share.clone() {
            Some(share) => rows.push(share),
            None if list.shares && !songs.is_empty() => rows.push(self.share_songs_row(songs)),
            None => {}
        }
        rows.extend(list.info.clone());
        rows.extend(list.tail.iter().cloned());
        rows
    }

    /// the quick rows for songs. for several songs each acts on all of them, `name` starts a new playlist's name.
    fn song_quick_rows(&self, songs: &[u32], name: SharedString, with_favorite: bool) -> Vec<MenuRow> {
        let one = songs.len() == 1;
        let n = crate::i18n::fmt_int(songs.len() as i64);
        let favorite = songs.iter().all(|s| self.is_starred(*s));
        let (fav, next) = (songs.to_vec(), songs.to_vec());
        let favorite_row = MenuRow::check(tr("Favorite"), favorite, move |this, cx| {
            for &s in &fav {
                if this.is_starred(s) == favorite {
                    this.toggle_song_star(s, cx);
                }
            }
        })
        .quick(MenuIcon::Named(if favorite { "heart-fill" } else { "heart-regular" }));
        let lead = if self.favorites_on { favorite_row } else { Self::song_queue_row(songs).quick(MenuIcon::Named("queue-regular")) };
        let download_row = self.song_download_row(songs);
        let next_label: SharedString = if one { tr("Play Next").into() } else { trf("Play {n} Next", &[("n", &n)]).into() };
        let add_label: SharedString = if one { tr("Add to Playlist").into() } else { trf("Add {n} to Playlist", &[("n", &n)]).into() };
        with_favorite
            .then_some(lead)
            .into_iter()
            .chain([
                download_row,
                MenuRow::item(next_label, "arrow-bend-up-right-regular", move |this, cx| this.play_next(&next, cx)).quick(MenuIcon::Named("arrow-bend-up-right-regular")),
                self.add_to_playlist_row(add_label, songs.to_vec(), name).quick(MenuIcon::Named("plus-regular")),
            ])
            .collect()
    }

    fn song_queue_row(songs: &[u32]) -> MenuRow {
        let label: SharedString = if songs.len() == 1 { tr("Add to Queue").into() } else { trf("Add {n} to Queue", &[("n", &crate::i18n::fmt_int(songs.len() as i64))]).into() };
        let queued = songs.to_vec();
        MenuRow::item(label, "queue-regular", move |this, cx| this.add_to_queue(&queued, cx))
    }

    fn song_download_row(&self, songs: &[u32]) -> MenuRow {
        let one = songs.len() == 1;
        let dl = songs.to_vec();
        let downloaded = songs.iter().all(|s| self.is_downloaded(*s));
        let fetching = |s: &u32| self.download_progress.contains_key(s);
        let downloading = !downloaded && songs.iter().any(fetching) && songs.iter().all(|s| self.is_downloaded(*s) || fetching(s));
        if downloaded && !self.downloads_removable(songs) {
            MenuRow::disabled(if one { tr("Remove Download") } else { tr("Remove Downloads") }, "x-regular", tr("Kept by a downloaded playlist or album")).quick(MenuIcon::Downloaded)
        } else if downloaded {
            MenuRow::item(if one { tr("Remove Download") } else { tr("Remove Downloads") }, "x-regular", move |this, cx| this.set_downloaded(&dl, false, cx)).quick(MenuIcon::Downloaded)
        } else if downloading {
            MenuRow::item(tr("Cancel Download"), "x-regular", move |this, cx| this.set_downloaded(&dl, false, cx)).quick(MenuIcon::Named("x-regular"))
        } else {
            MenuRow::item(if one { tr("Download") } else { tr("Download Selected") }, "arrow-down-regular", move |this, cx| this.set_downloaded(&dl, true, cx)).quick(MenuIcon::Named("arrow-down-regular"))
        }
    }

    fn downloads_removable(&self, songs: &[u32]) -> bool {
        let Some(core) = self.core.as_ref().filter(|_| !self.synced.rows.is_empty()) else { return true };
        let Ok(singles) = core.lib.downloads.single_download_ids() else { return true };
        let singles: std::collections::HashSet<String> = singles.into_iter().collect();
        core.lib.queue_ids(songs).into_iter().any(|(_, id, _)| singles.contains(&id))
    }

    /// a filter, New Playlist (named `name` to start), then the user's own regular playlists.
    pub fn add_to_playlist_row(&self, label: impl Into<SharedString>, songs: Vec<u32>, name: SharedString) -> MenuRow {
        if songs.is_empty() {
            return MenuRow::disabled(label, "list-plus-regular", tr("No songs to add"));
        }
        let songs = Rc::new(songs);
        self.add_picked_to_playlist_row(label, name, Rc::new(move |this, act, cx| act(this, songs.as_ref().clone(), cx)))
    }

    pub fn add_picked_to_playlist_row(&self, label: impl Into<SharedString>, name: SharedString, songs: PickedSongs) -> MenuRow {
        let lead_songs = songs.clone();
        let lead = vec![MenuRow::item(tr("New Playlist"), "plus-regular", move |this, cx| {
            let name = name.to_string();
            lead_songs(this, Box::new(move |this, found, cx| this.open_new_playlist_with(Some(found), name, cx)), cx)
        })];
        let items = self
            .playlist_targets()
            .into_iter()
            .map(|(id, title)| {
                let songs = songs.clone();
                let target = title.clone();
                MenuRow::plain(title, move |this, cx| {
                    let (id, target) = (id.clone(), target.clone());
                    songs(this, Box::new(move |this, found, cx| this.add_songs_to_playlist(id, target, found, cx)), cx)
                })
            })
            .collect();
        MenuRow::submenu(label, "list-plus-regular", Submenu { lead, items, find: Some(tr("Find a playlist")), empty: Some(tr("No playlists match")) })
    }

    pub fn with_artist_radio(&mut self, id: SharedString, act: Box<dyn FnOnce(&mut Shell, Vec<u32>, &mut Context<Shell>)>, cx: &mut Context<Self>) {
        let Some(core) = self.core.as_ref() else { return };
        let lib = core.lib.clone();
        self.show_toast_for(tr("Finding similar songs"), std::time::Duration::from_secs(20), cx);
        let job = cx.background_executor().spawn(async move { lib.artist_similar_rowids(&id) });
        cx.spawn(async move |this, cx| {
            let rows = job.await;
            let _ = this.update(cx, |this, cx| {
                this.clear_toast();
                if rows.is_empty() {
                    this.show_toast(tr("The server has no similar songs for that one"), cx);
                } else {
                    act(this, rows, cx);
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub fn artist_radio_rows(&self, id: SharedString) -> Vec<MenuRow> {
        let Some(artist) = self.artists.iter().find(|a| a.id == id).cloned() else { return Vec::new() };
        let (star, radio, go) = (id.clone(), id.clone(), id.clone());
        let fetch: PickedSongs = Rc::new(move |this, act, cx| this.with_artist_radio(radio.clone(), act, cx));
        self.list_rows(
            &[],
            SongList {
                favorite: Some(SongList::heart(self.artist_starred(&id), move |this, cx| this.toggle_artist_star(&star, cx))),
                downloads: false,
                fetch: Some(fetch),
                playable: Some(true),
                radio: self.not_recommended_artist_row(id.clone(), artist.name.clone()).into_iter().collect(),
                saves: true,
                artist: Some(MenuRow::item(tr("Go to Artist"), "microphone-stage-regular", move |this, cx| this.navigate(Route::Artist(go.clone()), cx))),
                share: Some(self.share_row(navia_core::shares::ShareKind::Artist, id.clone())),
                info: Some(self.artist_info_row(id)),
                ..SongList::new(navia_core::queue_order::QueueSource { name: artist.name.to_string(), radio: true, link: None })
            },
        )
    }

    pub fn genre_rows(genre: SharedString) -> Vec<MenuRow> {
        Self::play_rows(true, Rc::new(move |this: &mut Shell, shuffle: bool, cx: &mut Context<Shell>| this.play_genre(genre.clone(), shuffle, cx)))
    }

    pub fn play_genre(&mut self, genre: SharedString, shuffle: bool, cx: &mut Context<Self>) {
        let source = navia_core::queue_order::QueueSource { name: genre.to_string(), radio: false, link: Some(navia_core::queue_order::SourceLink::Genre(genre.to_string())) };
        let Some(core) = self.core.as_ref() else {
            let songs: Vec<u32> = self.songs.iter().enumerate().filter(|(_, s)| s.genre == genre).map(|(i, _)| i as u32).collect();
            self.play_source = Some(source);
            self.play_songs(songs, 0, shuffle, cx);
            return;
        };
        let lib = core.lib.clone();
        let filters = crate::view_filters::LibraryFilters::for_genre(Some(&genre));
        let job = cx.background_executor().spawn(async move { lib.order(crate::shell::SortKey::MostPlayed, "", &filters) });
        cx.spawn(async move |this, cx| {
            let order = job.await;
            let _ = this.update(cx, |this, cx| {
                if !order.is_empty() {
                    this.play_source = Some(source);
                    this.play_songs(order, 0, shuffle, cx);
                }
            });
        })
        .detach();
    }

    pub fn station_rows(&self, station: crate::model::RadioStation) -> Vec<MenuRow> {
        let on = self.player.station.as_ref().is_some_and(|s| s.id == station.id);
        let (label, glyph) = if on && self.player.playing { (tr("Pause"), "pause-lines-regular") } else { (tr("Play"), "play-regular") };
        let mut rows = vec![MenuRow::item(label, glyph, move |this, cx| this.core_play_or_toggle_station(station.clone(), cx))];
        if on {
            rows.push(MenuRow::item(tr("Stop Station"), "stop-regular", |this, cx| this.core_stop_station(cx)));
        }
        rows
    }

    pub fn upcoming_rows(&self, album: &crate::model::Upcoming) -> Vec<MenuRow> {
        self.go_to_artist_row(self.linked_artists(&self.upcoming_artist_pieces(album)), None).into_iter().collect()
    }

    pub fn roundup_rows(year: i32) -> Vec<MenuRow> {
        vec![MenuRow::item(tr("Play Your Story"), "play-regular", move |this, cx| this.open_roundup_year(year, cx))]
    }

    pub fn script_page_menu(&mut self, cx: &mut Context<Self>) {
        let songs = self.page.lists.first().map(|l| l.as_ref().clone()).unwrap_or_default();
        let rows = match self.route.clone() {
            Route::Playlist(id) => self.playlist_menu_rows(&id),
            Route::Album(id) => self.album_menu_rows(&id),
            Route::Liked => self.liked_menu_rows(&songs),
            Route::SpotifyPlaylist(id) => match self.core.as_ref().and_then(|c| c.lib.spotify_playlist_opened(&id)) {
                Some(Ok(opened)) => self.public_playlist_menu_rows(&opened.playlist, Some(songs)),
                _ => Vec::new(),
            },
            _ => Vec::new(),
        };
        let label = |row: &MenuRow| match row {
            MenuRow::Item { label, quick, submenu, action, .. } => {
                let inner = submenu.as_ref().map(|s| format!(" > [{}]", s.lead.iter().chain(&s.items).filter_map(|r| r.label().map(|l| l.to_string())).collect::<Vec<_>>().join(", "))).unwrap_or_default();
                format!("{}{label}{}{inner}", if *quick { "(quick) " } else { "" }, if action.is_none() && submenu.is_none() { " (off)" } else { "" })
            }
            MenuRow::Divider => "|".to_string(),
            _ => String::new(),
        };
        eprintln!("navia: page menu {}", rows.iter().map(label).collect::<Vec<_>>().join(" ; "));
        self.open_menu(rows, point(px(700.0), px(300.0)), false, cx);
    }

    pub fn script_menu_run(&mut self, path: &str, cx: &mut Context<Self>) {
        let (top, inner) = path.split_once('>').map_or((path, None), |(a, b)| (a, Some(b)));
        let Some(rows) = self.menu.as_ref().map(|m| m.rows.clone()) else {
            eprintln!("navia: menu run {path}: no menu open");
            return;
        };
        if inner.is_none()
            && let Some(index) = rows.iter().position(|r| matches!(r, MenuRow::Item { label, submenu: Some(_), quick: false, .. } if label.as_ref() == top))
        {
            eprintln!("navia: menu run {path}: submenu");
            self.open_submenu(index, true, cx);
            return;
        }
        let action = rows.iter().find_map(|row| match row {
            MenuRow::Item { label, action, submenu, .. } if label.as_ref() == top => match (inner, submenu) {
                (Some(inner), Some(sub)) => sub.lead.iter().chain(&sub.items).find_map(|r| match r {
                    MenuRow::Item { label, action, .. } if label.as_ref() == inner => action.clone(),
                    _ => None,
                }),
                _ => action.clone(),
            },
            _ => None,
        });
        eprintln!("navia: menu run {path} found={}", action.is_some());
        self.close_menu(cx);
        if let Some(action) = action {
            action(self, cx);
        }
    }

    pub fn open_menu_rows(&mut self, rows: Vec<MenuRow>, position: Point<Pixels>, cx: &mut Context<Self>) {
        if !rows.is_empty() {
            self.open_menu(rows, position, false, cx);
        }
    }

    fn playlist_targets(&self) -> Vec<(SharedString, SharedString)> {
        if let Some(core) = self.core.as_ref() {
            return core.lib.playlist_targets();
        }
        self.playlists_full.iter().filter(|p| p.mine && !p.readonly).map(|p| (p.id.clone(), p.name.clone())).collect()
    }

    /// "Remove from This Playlist" for these positions in the playlist's shown list.
    pub fn remove_row(&self, places: Vec<usize>) -> Option<MenuRow> {
        let target = self.playlist_remove.clone()?;
        let label = if places.len() > 1 { trf("Remove {n} from Playlist", &[("n", &crate::i18n::fmt_int(places.len() as i64))]) } else { tr("Remove from Playlist").to_string() };
        Some(MenuRow::item(label, "minus-circle-regular", move |this, cx| {
            let shown: Vec<usize> = places.iter().filter_map(|&p| target.places.get(p).copied()).collect();
            match this.core.as_ref() {
                Some(core) => core.lib.remove_from_playlist(target.id.to_string(), target.name.to_string(), shown),
                None => this.show_toast(tr("Playlists can't be changed without the server."), cx),
            }
            this.selection.clear();
        }))
    }

    /// "Remove from Queue" for these rows of the queue view.
    pub fn queue_remove_row(&self, positions: Vec<usize>) -> MenuRow {
        let label = if positions.len() > 1 { trf("Remove {n} from Queue", &[("n", &crate::i18n::fmt_int(positions.len() as i64))]) } else { tr("Remove from Queue").to_string() };
        MenuRow::item(label, "minus-circle-regular", move |this, cx| this.queue_remove(&positions, cx))
    }

    pub fn open_song_menu(&mut self, songs: Vec<u32>, play: Option<MenuRow>, position: Point<Pixels>, align_end: bool, cx: &mut Context<Self>) {
        let rows = self.song_rows(&songs, play, None);
        self.open_menu(rows, position, align_end, cx);
    }

    /// A song menu for rows of a page list. On an editable playlist it also offers Remove from This Playlist.
    pub fn open_list_song_menu(&mut self, list: usize, places: Vec<usize>, position: Point<Pixels>, align_end: bool, cx: &mut Context<Self>) {
        let Some(all) = self.page.lists.get(list).cloned() else { return };
        let songs: Vec<u32> = places.iter().filter_map(|&p| all.get(p).copied()).collect();
        // one row plays as a double-click does; several play as their own queue.
        let play = match places[..] {
            [place] => Self::play_row_item(move |this, cx| this.play_page_list(list, place, false, cx)),
            _ => Self::play_songs_row(&songs),
        };
        let remove = if self.playlist_remove.as_ref().is_some_and(|r| r.list == list) { self.remove_row(places) } else { None };
        let rows = self.song_rows(&songs, Some(play), remove);
        self.open_menu(rows, position, align_end, cx);
    }

    /// The player menu for the dock, bar and expanded player: the song's actions, then the player's. Opened from More
    /// (`align_end`) or by right-clicking the title.
    pub fn open_player_menu(&mut self, position: Point<Pixels>, align_end: bool, cx: &mut Context<Self>) {
        let Some(song_ix) = self.player.song_ix else { return };
        let mut rows = if self.player.station.is_some() {
            vec![MenuRow::item(tr("Stop Station"), "stop-regular", |this, cx| this.core_stop_station(cx))]
        } else {
            self.song_rows(&[song_ix as u32], None, None)
        };
        if self.player.station.is_none()
            && self.recommended_at(self.player.queue_pos).is_some()
            && let Some((_, home)) = self.recommendation_home()
        {
            let at = self.player.queue_pos;
            rows.splice(0..0, [MenuRow::item(trf("Add to {name}", &[("name", &home)]), "plus-regular", move |this, cx| this.keep_recommended(at, cx)), MenuRow::Divider]);
        }
        rows.push(MenuRow::Divider);
        rows.push(MenuRow::item(tr("Mini Player"), "nv-mini-player", |this, cx| this.open_mini_player(cx)).with_shortcut(Shell::mini_shortcut_label()));
        rows.push(self.sleep_menu_row());
        let on = self.private_mode;
        rows.push(MenuRow::new_item(tr("Private Mode").into(), Some("eye-slash-regular"), Some(on), None, Some(Rc::new(move |this: &mut Shell, cx: &mut Context<Shell>| this.set_private_mode(!on, cx))), false));
        self.open_menu(rows, position, align_end, cx);
    }

    pub fn open_output_menu(&mut self, position: Point<Pixels>, cx: &mut Context<Self>) {
        self.ensure_outputs(cx);
        self.airplay_menu_opened(cx);
        let rows = self.output_menu_rows();
        self.open_menu(rows, position, true, cx);
        if let Some(menu) = self.menu.as_mut() {
            menu.outputs = true;
        }
    }

    /// Updates an open output menu with the new device list without closing it.
    pub fn refresh_output_menu(&mut self, cx: &mut Context<Self>) {
        if !self.menu.as_ref().is_some_and(|m| m.outputs) {
            return;
        }
        let rows = self.output_menu_rows();
        self.replace_menu_rows(rows, cx);
    }

    /// keeps its spot and the keyboard's row.
    pub fn replace_menu_rows(&mut self, rows: Vec<MenuRow>, cx: &mut Context<Self>) {
        if let Some(menu) = self.menu.as_mut() {
            menu.row_bounds = rows.iter().map(|_| Rc::default()).collect();
            menu.focused = menu.focused.filter(|&i| i < rows.len()).or_else(|| rows.iter().position(MenuRow::enabled));
            menu.rows = rows;
        }
        cx.notify();
    }

    fn output_menu_rows(&self) -> Vec<MenuRow> {
        let current = self.prefs.output_device.clone();
        let mut rows = vec![MenuRow::check(tr("System default"), current.is_none(), |this, cx| this.set_output_device(None, cx))];
        for (id, name) in self.outputs.clone() {
            let on = current.as_deref() == Some(id.as_str());
            let chosen = id.clone();
            rows.push(MenuRow::check(name, on, move |this, cx| this.set_output_device(Some(chosen.clone()), cx)));
        }
        // AirPlay receivers come after this computer's outputs, under their own heading.
        rows.extend(self.airplay_menu_rows());
        rows
    }

    /// Inserts songs at `offset` after the playing song, into Next in Queue (`queued`) or Next from. Used by Play Next,
    /// Add to Queue and drops.
    pub fn queue_songs_at(&mut self, songs: &[u32], offset: usize, queued: bool, cx: &mut Context<Self>) {
        if self.core.is_some() {
            self.core_queue_at(songs, offset, queued, cx);
            self.core_save_session();
            cx.notify();
            return;
        }
        if self.player.queue.is_empty() {
            self.player.queue = self.order.clone();
        }
        let at = self.core_queue_at(songs, offset, queued, cx);
        self.player.queue.splice(at..at, songs.iter().copied());
        self.core_save_session();
        cx.notify();
    }

    pub fn play_next(&mut self, songs: &[u32], cx: &mut Context<Self>) {
        self.queue_songs_at(songs, 0, true, cx);
        self.flash_rows(songs);
        if self.session_on() {
            self.show_toast(tr("Playing next in the session").to_string(), cx);
            return;
        }
        self.show_toast(if songs.len() == 1 { tr("Playing next").to_string() } else { trf("{n} songs playing next", &[("n", &crate::i18n::fmt_int(songs.len() as i64))]) }, cx);
    }

    pub fn add_to_queue(&mut self, songs: &[u32], cx: &mut Context<Self>) {
        let run = self.player.queued_run;
        self.queue_songs_at(songs, run, true, cx);
        self.flash_rows(songs);
        if self.session_on() {
            self.show_toast(tr("Added to the session queue").to_string(), cx);
            return;
        }
        self.show_toast(if songs.len() == 1 { tr("Added to queue").to_string() } else { trf("{n} songs added to queue", &[("n", &crate::i18n::fmt_int(songs.len() as i64))]) }, cx);
    }

    /// A row's running download, showing its percent. Click to cancel.
    pub fn download_progress_badge(&self, key: (&'static str, usize), song_ix: u32, fraction: f32, cx: &mut Context<Self>) -> AnyElement {
        let t = self.theme;
        div()
            .id(key)
            .w(t.s(ACTION_W))
            .flex_none()
            .flex()
            .justify_center()
            .text_size(t.text(TEXT_SM))
            .text_color(t.t2())
            .child(format!("{}%", (fraction * 100.0).round() as u32))
            .on_click(cx.listener(move |this, _, _, cx| {
                cx.stop_propagation();
                this.set_downloaded(&[song_ix], false, cx);
            }))
            .into_any_element()
    }

    pub fn set_downloaded(&mut self, songs: &[u32], on: bool, cx: &mut Context<Self>) {
        if self.core.is_some() {
            self.core_set_downloaded(songs, on, cx);
            return;
        }
        for s in songs {
            if on {
                self.downloaded.insert(*s);
            } else {
                self.downloaded.remove(s);
            }
        }
        cx.notify();
    }

    pub fn show_toast(&mut self, message: impl Into<SharedString>, cx: &mut Context<Self>) {
        self.show_toast_for(message, std::time::Duration::from_millis(TOAST_MS), cx);
    }

    pub fn clear_toast(&mut self) {
        self.toast = None;
        self.toast_generation += 1;
    }

    pub fn dismiss_toast(&mut self, text: &str) {
        if self.toast.as_ref().is_some_and(|t| t.text.as_ref() == text) {
            self.clear_toast();
        }
    }

    pub fn show_toast_for(&mut self, message: impl Into<SharedString>, duration: std::time::Duration, cx: &mut Context<Self>) {
        self.toast = Some(Toast { text: message.into(), action: None, duration });
        self.hold_toast(false, cx);
    }

    /// A toast with an action button like Undo, which runs `run` and closes it. It stays longer (`TOAST_ACTION_MS`) so
    /// there's time to click.
    pub fn show_toast_action(&mut self, message: impl Into<SharedString>, label: impl Into<SharedString>, run: impl Fn(&mut Shell, &mut Context<Shell>) + 'static, cx: &mut Context<Self>) {
        let action = ToastAction { label: label.into(), run: Rc::new(run) };
        self.toast = Some(Toast { text: message.into(), action: Some(action), duration: std::time::Duration::from_millis(TOAST_ACTION_MS) });
        self.hold_toast(false, cx);
    }

    /// Hovering a toast holds it. Leaving restarts its timer.
    pub fn hold_toast(&mut self, hold: bool, cx: &mut Context<Self>) {
        self.toast_generation += 1;
        let Some(duration) = self.toast.as_ref().map(|t| t.duration) else { return };
        if !hold {
            let generation = self.toast_generation;
            cx.spawn(async move |this, cx| {
                cx.background_executor().timer(duration).await;
                let _ = this.update(cx, |this, cx| {
                    if this.toast_generation == generation {
                        this.toast = None;
                        cx.notify();
                    }
                });
            })
            .detach();
        }
        cx.notify();
    }

    /// wraps and skips disabled rows.
    pub fn menu_move(&mut self, delta: i32, cx: &mut Context<Self>) {
        let Some(menu) = self.menu.as_mut() else { return };
        let enabled: Vec<usize> = menu.rows.iter().enumerate().filter(|(_, r)| matches!(r, MenuRow::Item { action: Some(_), .. })).map(|(i, _)| i).collect();
        if enabled.is_empty() {
            return;
        }
        let at = menu.focused.and_then(|f| enabled.iter().position(|e| *e == f));
        let next = match at {
            Some(i) => (i as i32 + delta).rem_euclid(enabled.len() as i32) as usize,
            None if delta >= 0 => 0,
            None => enabled.len() - 1,
        };
        menu.focused = Some(enabled[next]);
        menu.keyboard = true;
        menu.sub = None;
        self.leave_menu_find();
        cx.notify();
    }

    fn menu_jump(&mut self, last: bool, cx: &mut Context<Self>) {
        let Some(menu) = self.menu.as_mut() else { return };
        let enabled = menu.rows.iter().enumerate().filter(|(_, r)| matches!(r, MenuRow::Item { action: Some(_), .. })).map(|(i, _)| i);
        let target = if last { enabled.last() } else { enabled.clone().next() };
        if let Some(target) = target {
            menu.focused = Some(target);
            menu.keyboard = true;
            cx.notify();
        }
    }

    /// Keys while a menu is open. The menu is a layer, so nothing else sees them. A keyboard-opened submenu takes them
    /// first.
    pub fn menu_key(&mut self, event: &gpui::KeyDownEvent, cx: &mut Context<Self>) {
        if self.panel_scroll(event.keystroke.key.as_str(), cx) {
            return;
        }
        let key = event.keystroke.key.as_str();
        let mods = event.keystroke.modifiers;
        let in_sub = self.menu.as_ref().and_then(|m| m.sub.as_ref()).is_some_and(|s| s.focused.is_some()) || self.menu_find_focused();
        if in_sub {
            let field = self.menu_find_focused();
            let at_start = self.field_caret_at_start();
            match key {
                "down" => self.submenu_move(1, None, cx),
                "up" => self.submenu_move(-1, None, cx),
                "home" | "end" if !field => self.submenu_move(0, Some(key == "end"), cx),
                "left" if !field || at_start => {
                    self.submenu_back(cx);
                }
                "tab" => self.close_menu(cx),
                "space" if !field => {
                    self.submenu_activate(cx);
                }
                _ if field => self.field_key(&crate::ui_controls::TextTarget::MenuFind, event, cx),
                _ => self.type_into_menu_find(event, cx),
            }
            return;
        }
        match key {
            "down" => self.menu_move(1, cx),
            "up" => self.menu_move(-1, cx),
            "home" => self.menu_jump(false, cx),
            "end" => self.menu_jump(true, cx),
            "space" => self.menu_activate(cx),
            "left" | "right" if !mods.modified() && self.quick_move(if key == "right" { 1 } else { -1 }, cx) => {}
            "right" if !mods.modified() => {
                if let Some(i) = self.menu.as_ref().and_then(|m| m.focused) {
                    self.open_submenu(i, true, cx);
                }
            }
            "tab" => self.close_menu(cx),
            _ => self.type_into_menu_find(event, cx),
        }
    }

    fn type_into_menu_find(&mut self, event: &gpui::KeyDownEvent, cx: &mut Context<Self>) {
        let mods = event.keystroke.modifiers;
        let Some(text) = event.keystroke.key_char.clone().filter(|c| !c.chars().any(char::is_control)) else { return };
        if mods.control || mods.platform || mods.alt {
            return;
        }
        let Some((spec, query)) = self.open_sub_spec() else { return };
        if spec.find.is_none() {
            return;
        }
        if let Some(sub) = self.menu.as_mut().and_then(|m| m.sub.as_mut()) {
            sub.focused = None;
        }
        // Set the text first, since focusing a field puts the caret at the end.
        self.set_menu_find_text(query + &text, cx);
        self.focus_field(crate::ui_controls::TextTarget::MenuFind, cx);
    }

    pub fn menu_activate(&mut self, cx: &mut Context<Self>) {
        if self.submenu_activate(cx) {
            return;
        }
        let Some(menu) = self.menu.as_ref() else { return };
        let Some(index) = menu.focused else { return };
        let (action, toggle, sub) = match menu.rows.get(index) {
            Some(MenuRow::Item { action: Some(action), toggle, submenu, .. }) => (action.clone(), *toggle, submenu.is_some()),
            _ => return,
        };
        if sub {
            self.open_submenu(index, true, cx);
            return;
        }
        self.run_menu_row(index, action, toggle, cx);
    }

    /// Runs a row's action. A switch row stays open and shows its new state, and others close the menu.
    fn run_menu_row(&mut self, index: usize, action: MenuAction, toggle: bool, cx: &mut Context<Self>) {
        if toggle {
            if let Some(MenuRow::Item { checked: Some(on), .. }) = self.menu.as_mut().and_then(|m| m.rows.get_mut(index)) {
                *on = !*on;
            }
        } else {
            self.close_menu(cx);
        }
        action(self, cx);
        cx.notify();
    }

    pub(crate) fn menu_checks(rows: &[MenuRow]) -> bool {
        rows.iter().any(|r| matches!(r, MenuRow::Item { checked: Some(true), toggle: false, quick: false, .. }))
    }

    /// the rows' width as the system's menus lay them out: the widest label, then the widest end (shortcut, count,
    /// caret, spinner) as one column, so the ends line up. a quick row is never narrower than its squares need.
    fn menu_rows_width(t: &crate::theme::Theme, rows: &[MenuRow], cx: &gpui::App) -> Option<f32> {
        let f = |v: f32| f32::from(t.s(v));
        let text = |s: &str, size: f32| f32::from(crate::ui::text_width_app(cx, s, t.text(size), BODY_WEIGHT)).ceil();
        let lead = Self::menu_text_lead(rows);
        let (mut labels, mut ends): (f32, f32) = (0.0, 0.0);
        let mut quick = 0;
        for row in rows {
            let MenuRow::Item { label, reason, busy, toggle, shortcut, count, submenu, action, .. } = row else { continue };
            if row.is_quick() {
                quick += 1;
                continue;
            }
            if *toggle || (reason.is_some() && action.is_some()) {
                return None;
            }
            labels = labels.max(text(label, MENU_TEXT));
            let pieces = [shortcut.as_ref().filter(|_| crate::theme::MENU_SHOW_SHORTCUTS).map(|k| text(k, MENU_TEXT)), count.as_ref().map(|n| text(n, MENU_DETAIL_TEXT)), busy.then(|| f(MENU_SPINNER)), (submenu.is_some() && !*busy).then(|| f(MENU_CARET - MENU_CARET_BEARING))];
            let end = pieces.iter().flatten().fold(0.0, |w, p| if w > 0.0 { w + f(MENU_END_GAP) + p } else { *p });
            ends = ends.max(end);
        }
        let rows_w = f(lead) + labels + if ends > 0.0 { f(MENU_END_GAP) + ends } else { 0.0 } + f(MENU_ROW_PAD_END) + f(MENU_PAD) * 2.0;
        let n = quick as f32;
        let quick_w = if quick > 0 { f(MENU_CONTENT_INSET) * 2.0 + f(MENU_QUICK_SIZE) * (n + (n - 1.0) * MENU_QUICK_GAP_RATIO) } else { 0.0 };
        Some(rows_w.max(quick_w))
    }

    /// in tokens, where a menu's labels start from its content edge: after the check column, and after the icon cell
    /// when any row has an icon.
    fn menu_text_lead(rows: &[MenuRow]) -> f32 {
        let icons = rows.iter().any(|r| !r.is_quick() && matches!(r, MenuRow::Item { icon: Some(_), .. }));
        let lead = if Self::menu_checks(rows) { MENU_CHECK_PAD + MENU_CHECK + MENU_CHECK_GAP } else { MENU_ROW_PAD_X };
        if icons { lead + MENU_ICON_CELL + MENU_ICON_GAP } else { lead }
    }

    pub(crate) fn menu_row(&self, id: (&'static str, usize), row: &MenuRow, lit: bool, icon_slots: bool, checks: bool) -> Option<gpui::Stateful<gpui::Div>> {
        self.menu_row_look(id, row, lit, icon_slots, checks, RowLook::Menu)
    }

    pub(crate) fn menu_row_look(&self, id: (&'static str, usize), row: &MenuRow, lit: bool, icon_slots: bool, checks: bool, look: RowLook) -> Option<gpui::Stateful<gpui::Div>> {
        let t = self.theme;
        let select = look == RowLook::Select;
        let MenuRow::Item { label, icon: glyph, checked, reason, busy, action, toggle, shortcut, count, submenu, .. } = row else { return None };
        let enabled = action.is_some();
        // an off row says why in its tooltip; only an enabled row's detail gets a second line.
        let detail = if enabled { reason.clone() } else { None };
        // a menu lights its row in the accent and turns its ink to the accent's. a select list and a switch row keep
        // their ink on a plain hover fill.
        let lights = enabled && !select && !*toggle;
        let ink: gpui::Hsla = if lit && lights { t.menu_lit_ink() } else { t.t1().into() };
        let color: gpui::Hsla = if enabled { ink } else { t.t3().into() };
        let shortcut_ink: gpui::Hsla = if lit && lights { ink } else { gpui::rgba(crate::theme::MENU_SHORTCUT_INK).into() };
        let hover_ink = (lights && look == RowLook::List).then(|| t.menu_lit_ink());
        let mut el = div()
            .id(id)
            .group(MENU_ROW_GROUP)
            .flex()
            .flex_row()
            .items_center()
            .when(select, |d| d.gap(t.s(SELECT_CHECK_GAP)))
            .min_h(t.s(if select { SELECT_ROW_H } else { MENU_ROW_H }))
            .pl(t.s(if select { SELECT_ROW_PAD_X } else if checks { MENU_CHECK_PAD } else { MENU_ROW_PAD_X }))
            .pr(t.s(if select { SELECT_ROW_PAD_X } else { MENU_ROW_PAD_END }))
            .py(t.s(if detail.is_some() { MENU_ROW_PAD_Y } else { 0.0 }))
            .rounded(t.s(if select { MENU_ROW_R } else { MENU_LIT_R }))
            .text_size(t.text(MENU_TEXT))
            .text_color(color)
            .when(lit, |d| if lights { d.bg(t.menu_lit()) } else { d.bg(t.hover()) });
        if checks && !select {
            let on = *checked == Some(true) && !*toggle;
            el = el.child(div().flex_none().size(t.s(MENU_CHECK)).mr(t.s(MENU_CHECK_GAP)).flex().items_center().justify_center().when(on, |d| d.child(lit_on_hover(icon(&t, "check-bold", MENU_CHECK, color), hover_ink))));
        }
        if glyph.is_some() || icon_slots {
            let cell = div().flex_none().flex().justify_center().w(t.s(MENU_ICON_CELL)).when(!select, |d| d.mr(t.s(MENU_ICON_GAP)));
            el = el.child(cell.children(glyph.map(|g| menu_icon(&t, g, MENU_ICON, color, hover_ink))));
        }
        let note = t.t2();
        let text = div().flex_1().min_w(px(0.0)).child(div().truncate().child(label.clone())).when_some(detail, |d, reason| d.child(div().w(px(0.0)).min_w_full().text_size(t.text(MENU_DETAIL_TEXT)).line_height(relative(1.25)).text_color(note).child(reason)));
        let shortcut_el = |keys: SharedString| div().ml(t.s(MENU_END_GAP)).flex_none().text_color(shortcut_ink).when_some(hover_ink, |d, h| d.group_hover(MENU_ROW_GROUP, |s| s.text_color(h))).child(keys);
        el = el.child(text).when_some(shortcut.clone().filter(|_| crate::theme::MENU_SHOW_SHORTCUTS), |d, keys| d.child(shortcut_el(keys)));
        el = el.when_some(count.clone(), |d, n| d.child(div().flex_none().when(!select, |d| d.ml(t.s(MENU_END_GAP))).text_size(t.text(MENU_DETAIL_TEXT)).text_color(t.t3()).child(n)));
        if select && *checked == Some(true) {
            el = el.child(icon(&t, "check-bold", SELECT_CHECK_GLYPH, if enabled { t.accent_hsla() } else { t.t3().into() }));
        }
        el = if *busy {
            el.child(div().ml(t.s(MENU_END_GAP)).flex_none().child(crate::ui::spinner(&t, (id.0, id.1 + 10_000), MENU_SPINNER, t.t2())))
        } else if submenu.is_some() {
            el.child(div().ml(t.s(MENU_END_GAP)).mr(-t.s(MENU_CARET_BEARING)).flex_none().child(lit_on_hover(icon(&t, "caret-right-bold", MENU_CARET, color), hover_ink)))
        } else if *toggle {
            // a step smaller, so it sits inside the row.
            el.child(crate::ui_controls::switch_look(&t, (id.0, id.1 + 20_000), *checked == Some(true), enabled, SWITCH_COMPACT).ml(t.s(MENU_END_GAP)))
        } else {
            el
        };
        if lights && look == RowLook::List {
            el = el.hover(|s| s.bg(t.menu_lit()).text_color(t.menu_lit_ink()));
        } else if enabled && look == RowLook::List {
            el = el.hover(|s| s.bg(t.hover()));
        } else if let Some(why) = reason.clone().filter(|_| !enabled) {
            el = el.tip(&t, why);
        }
        Some(el)
    }

    /// the icon in a square, lit like a row, with the label (or why it's off) as its tooltip.
    fn quick_button(&self, i: usize, row: &MenuRow, lit: bool, cx: &mut Context<Self>) -> Option<gpui::Stateful<gpui::Div>> {
        let t = self.theme;
        let MenuRow::Item { label, icon: glyph, reason, action, submenu, .. } = row else { return None };
        let enabled = action.is_some();
        let color: gpui::Hsla = if !enabled { t.t3().into() } else if lit { t.menu_lit_ink() } else { t.t1().into() };
        let tip_text = if action.is_none() { reason.clone().unwrap_or_else(|| label.clone()) } else { label.clone() };
        let mut el = div()
            .id(("menu-quick", i))
            .group(MENU_ROW_GROUP)
            .flex()
            .items_center()
            .justify_center()
            .flex_none()
            .size(t.s(MENU_QUICK_SIZE))
            .rounded(t.s(MENU_QUICK_R))
            .when(lit && enabled, |d| d.bg(t.menu_lit()))
            .children(glyph.map(|g| menu_icon(&t, g, MENU_QUICK_ICON, color, None)))
            .tip(&t, tip_text);
        if let Some(action) = action.clone() {
            let has_sub = submenu.is_some();
            el = el
                .on_click(cx.listener(move |this, _, _, cx| {
                    if has_sub {
                        this.open_submenu(i, true, cx);
                    } else {
                        this.run_menu_row(i, action.clone(), false, cx);
                    }
                }));
        }
        Some(el)
    }

    fn quick_move(&mut self, delta: i32, cx: &mut Context<Self>) -> bool {
        let Some(menu) = self.menu.as_mut() else { return false };
        let Some(at) = menu.focused.filter(|&f| menu.rows.get(f).is_some_and(MenuRow::is_quick)) else { return false };
        let row: Vec<usize> = menu.rows.iter().enumerate().filter(|(_, r)| r.is_quick() && r.enabled()).map(|(i, _)| i).collect();
        let Some(pos) = row.iter().position(|&i| i == at) else { return false };
        let to = pos as i32 + delta;
        if let Some(&next) = usize::try_from(to).ok().and_then(|to| row.get(to)) {
            menu.focused = Some(next);
            menu.keyboard = true;
            menu.sub = None;
            self.leave_menu_find();
            cx.notify();
        }
        true
    }

    pub fn script_menu_quick(&mut self, cx: &mut Context<Self>) {
        let Some(menu) = self.menu.as_mut() else { return };
        menu.focused = menu.rows.iter().position(|r| r.is_quick() && r.enabled());
        menu.keyboard = true;
        cx.notify();
    }

    pub fn script_menu_quick_move(&mut self, delta: i32, cx: &mut Context<Self>) {
        self.quick_move(delta, cx);
    }

    pub fn render_menu(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        let t = self.theme;
        let menu = self.menu.as_ref()?;
        let position = menu.position;
        let focused = menu.focused.filter(|_| menu.keyboard || menu.pointed);
        let open_sub = menu.sub.as_ref().map(|s| s.row);
        let rows = menu.rows.clone();
        let (bounds, row_bounds) = (menu.bounds.clone(), menu.row_bounds.clone());
        let panel = menu.panel.as_ref().map(|p| self.render_menu_panel(p, !rows.is_empty()));
        let fit = Self::menu_rows_width(&t, &rows, cx).map_or(t.s(MENU_MIN_W), |w| px(w).max(t.s(MENU_MIN_W)));
        let min_w = menu.min_w.map_or(fit, |w| w.max(fit));
        let mut list = crate::ui::menu_panel(&t)
            .id("menu-list")
            .min_w(min_w)
            .max_w(t.s(MENU_MAX_W))
            .p(t.s(MENU_PAD))
            .text_size(t.text(MENU_TEXT))
            .flex()
            .flex_col()
            .child(track_bounds(bounds))
            .on_mouse_move(cx.listener(|this, event: &gpui::MouseMoveEvent, _, cx| this.menu_pointer(event.position, cx)))
            .on_hover(cx.listener(|this, inside: &bool, _, cx| {
                if !*inside {
                    this.menu_pointer_left(cx);
                }
            }));
        if let Some(panel) = panel {
            list = list.w(t.s(POP_W)).child(panel);
        }
        // rows without icons keep an empty slot so every label lines up.
        let icon_slots = rows.iter().any(|r| !r.is_quick() && matches!(r, MenuRow::Item { icon: Some(_), .. }));
        let checks = Self::menu_checks(&rows);
        let quick: Vec<usize> = rows.iter().enumerate().filter(|(_, r)| r.is_quick()).map(|(i, _)| i).collect();
        // no divider under the quick row: its own rule separates them.
        let first_shown = rows.iter().position(|r| !r.is_quick() && !matches!(r, MenuRow::Divider));
        let rule_lead = if checks { MENU_CHECK_PAD + MENU_CHECK + MENU_CHECK_GAP } else { MENU_RULE_INSET };
        if !quick.is_empty() {
            let mut bar = div().flex().flex_row().justify_between().px(t.s(MENU_CONTENT_INSET - MENU_PAD)).pt(t.s(MENU_QUICK_PAD_TOP)).pb(t.s(MENU_QUICK_PAD_BOTTOM));
            for &i in &quick {
                let Some(mut el) = self.quick_button(i, &rows[i], focused == Some(i) || open_sub == Some(i), cx) else { continue };
                if let Some(store) = row_bounds.get(i) {
                    el = el.relative().child(track_bounds(store.clone()));
                }
                bar = bar.child(el);
            }
            list = list.child(bar);
            if first_shown.is_some() {
                list = list.child(menu_rule(&t, rule_lead));
            }
        }
        for (i, row) in rows.iter().enumerate() {
            if row.is_quick() || (!quick.is_empty() && first_shown.is_some_and(|f| i < f)) {
                continue;
            }
            match row {
                MenuRow::Divider => {
                    list = list.child(menu_rule(&t, rule_lead));
                }
                MenuRow::Heading { label, icon: glyph, busy } => {
                    list = list.child(
                        div()
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap(t.s(MENU_HEADING_GAP))
                            .h(t.s(MENU_HEADING_H))
                            .px(t.s(MENU_ROW_PAD_X))
                            .text_size(t.text(MENU_TEXT))
                            .font_weight(LABEL_WEIGHT)
                            .text_color(t.t_section())
                            .when_some(*glyph, |d, g| d.child(icon(&t, g, MENU_HEADING_ICON, t.t_section())))
                            .child(div().flex_1().child(label.clone()))
                            .when(*busy, |d| d.child(crate::ui::spinner(&t, ("menu-heading-spin", i), 13.0, t.t_section()))),
                    );
                }
                MenuRow::Header { initial, name, host } => {
                    list = list.child(
                        div()
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap(t.s(MENU_GAP))
                            .min_w(t.s(MENU_HEADER_W))
                            .py(t.s(MENU_HEADER_PAD_Y))
                            .px(t.s(MENU_ROW_PAD_X))
                            .child(div().flex().items_center().justify_center().flex_none().size(t.s(MENU_AVATAR)).rounded_full().bg(t.glass_on()).shadow(glass_edge()).font_weight(LABEL_WEIGHT).child(initial.clone()))
                            .child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .min_w(px(0.0))
                                    .line_height(relative(1.3))
                                    .child(div().font_weight(STRONG_WEIGHT).truncate().child(name.clone()))
                                    .child(div().text_size(t.text(MENU_DETAIL_TEXT)).text_color(t.t3()).truncate().child(host.clone())),
                            ),
                    );
                }
                MenuRow::Item { action, toggle, submenu, .. } => {
                    let Some(mut el) = self.menu_row(("menu-row", i), row, focused == Some(i) || open_sub == Some(i), icon_slots, checks) else { continue };
                    if let Some(store) = row_bounds.get(i) {
                        el = el.relative().child(track_bounds(store.clone()));
                    }
                    let has_sub = submenu.is_some();
                    if let Some(action) = action.clone() {
                        let toggle = *toggle;
                        el = el.on_click(cx.listener(move |this, _, _, cx| {
                            if has_sub {
                                this.open_submenu(i, true, cx);
                            } else {
                                this.run_menu_row(i, action.clone(), toggle, cx);
                            }
                        }));
                    }
                    list = list.child(el);
                }
            }
        }
        let anchor = if self.menu.as_ref().is_some_and(|m| m.align_end) { gpui::Anchor::TopRight } else { gpui::Anchor::TopLeft };
        let sub = self.render_submenu(window, cx);
        let scrim = div()
            .id("menu-scrim")
            .absolute()
            .inset_0()
            .occlude()
            .on_mouse_down(gpui::MouseButton::Left, cx.listener(|this, _, _, cx| this.close_menu(cx)))
            .on_mouse_down(gpui::MouseButton::Right, cx.listener(|this, _, _, cx| this.close_menu(cx)))
            .child(anchored().position(position).anchor(anchor).snap_to_window_with_margin(self.float_margin()).child(list))
            .children(sub);
        Some(deferred(scrim).with_priority(10).into_any_element())
    }

    /// The open submenu beside its row, on the right or on the left near the window edge. It's level with its row,
    /// moved up only as needed, and its list scrolls past `SUBMENU_MAX_H`.
    fn render_submenu(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        let t = self.theme;
        let (spec, query) = self.open_sub_spec()?;
        let menu = self.menu.as_ref()?;
        let sub = menu.sub.as_ref()?;
        let parent = *menu.bounds.borrow();
        let row = *menu.row_bounds.get(sub.row)?.borrow();
        // Not drawn yet. Placed on the next frame.
        if parent.size.width <= px(0.0) {
            cx.notify();
            return None;
        }
        let focused = sub.focused.filter(|_| menu.keyboard || sub.pointed);
        let sub_bounds = sub.bounds.clone();
        let scroll = sub.scroll.clone();
        let shown = Self::sub_rows(&spec, &query);
        let (lead, matched) = Self::sub_counts(&spec, &query);
        let f = |v: f32| f32::from(t.s(v));
        let viewport = window.viewport_size();
        let (top_limit, bottom_limit) = (f32::from(self.edge.top) + EDGE, f32::from(viewport.height - self.edge.bottom) - EDGE);
        let (left_limit, right_limit) = (f32::from(self.edge.left) + EDGE, f32::from(viewport.width - self.edge.right) - EDGE);
        let width = if spec.find.is_some() { f(SUBMENU_W) } else { Self::menu_rows_width(&t, &shown, cx).map_or(f(SUBMENU_W), |w| w.max(f(MENU_MIN_W)).min(f(MENU_MAX_W))) };
        let find_h = if spec.find.is_some() { f(MENU_FIND_H + SUBMENU_FIND_SPACE * 2.0) } else { 0.0 };
        let fixed = f(MENU_PAD) * 2.0 + find_h + f(MENU_ROW_H) * lead as f32;
        let max_h = f(SUBMENU_MAX_H).min(bottom_limit - top_limit);
        let list_natural = f(MENU_ROW_H) * matched.max(1) as f32;
        let list_h = list_natural.min((max_h - fixed).max(f(MENU_ROW_H)));
        let height = fixed + list_h;
        let right = f32::from(parent.right()) - f(SUBMENU_OVERLAP);
        let x = if right + width <= right_limit { right } else { (f32::from(parent.left()) + f(SUBMENU_OVERLAP) - width).max(left_limit) };
        let y = (f32::from(row.top()) - f(MENU_PAD)).min(bottom_limit - height).max(top_limit);
        // labels line up past the icon cell when any row has an icon, as in the menu.
        let icon_slots = shown.iter().any(|r| matches!(r, MenuRow::Item { icon: Some(_), .. }));
        let checks = Self::menu_checks(&shown);
        let row_el = |this: &mut Shell, k: usize, row: &MenuRow, cx: &mut Context<Shell>| {
            this.menu_row(("submenu-row", k), row, focused == Some(k), icon_slots, checks)
                .map(|el| el.on_hover(cx.listener(move |this, hovered: &bool, _, cx| this.point_sub_row(k, *hovered, cx))).on_click(cx.listener(move |this, _, _, cx| this.run_sub_row(k, cx))))
        };
        let mut panel = crate::ui::menu_panel(&t)
            .id("submenu")
            .w(px(width))
            .h(px(height))
            .p(t.s(MENU_PAD))
            .flex()
            .flex_col()
            .text_size(t.text(MENU_TEXT))
            .text_color(t.t1())
            .child(track_bounds(sub_bounds))
            .on_mouse_down(gpui::MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_mouse_down(gpui::MouseButton::Right, |_, _, cx| cx.stop_propagation());
        if let Some(placeholder) = spec.find {
            let line = self.text_line(&crate::ui_controls::TextTarget::MenuFind, &query, placeholder, "submenu-find-text", window);
            let clear = self.search_clear(crate::ui_controls::TextTarget::MenuFind, "submenu-find-clear", &query, SEARCH_CLEAR_SM, cx);
            panel = panel.child(crate::ui::float_filter(&t, "submenu-find", line, clear).mx(t.s(MENU_CONTENT_INSET - MENU_PAD)).my(t.s(SUBMENU_FIND_SPACE)).on_click(cx.listener(|this, _, _, cx| {
                if let Some(sub) = this.menu.as_mut().and_then(|m| m.sub.as_mut()) {
                    sub.focused = None;
                }
                this.focus_field(crate::ui_controls::TextTarget::MenuFind, cx);
            })));
        }
        for (k, row) in shown.iter().enumerate().take(lead) {
            panel = panel.children(row_el(self, k, row, cx));
        }
        let mut list = div().id("submenu-list").flex().flex_col().h(px(list_h)).overflow_y_scroll().track_scroll(&scroll);
        if matched == 0 {
            list = list.children(spec.empty.map(|e| div().px(t.s(MENU_ROW_PAD_X)).py(t.s(MENU_EMPTY_PAD_Y)).text_color(t.t2()).child(e)));
        }
        for (k, row) in shown.iter().enumerate().skip(lead) {
            list = list.children(row_el(self, k, row, cx));
        }
        panel = panel.child(list);
        Some(anchored().position(point(px(x), px(y))).child(panel).into_any_element())
    }

    fn render_menu_panel(&self, panel: &MenuPanel, rows_follow: bool) -> AnyElement {
        let t = self.theme;
        let body = rule_list(&t, panel.sentence.clone(), panel.heading.clone(), &panel.lines, panel.footnote.clone()).px(t.s(10.0)).pt(t.s(8.0)).pb(t.s(6.0));
        div()
            .id("menu-panel")
            .max_h(t.s(POP_MAX_H))
            .overflow_y_scroll()
            .track_scroll(&panel.scroll)
            .child(body)
            .when(rows_follow, |d| d.border_b_1().border_color(t.line()).mb(t.s(6.0)))
            .into_any_element()
    }

    /// Toasts are centered in the visible content column, between the sidebar and the dock, `TOAST_GAP` above the bar
    /// or the window inset.
    pub fn render_toast(&mut self, layout: &Layout, cx: &mut Context<Self>) -> Option<AnyElement> {
        let t = self.theme;
        let toast = self.toast.clone()?;
        let inset = t.panel_gap();
        let left = layout.sidebar_room + inset;
        let right = layout.dock_room + inset;
        let barred = layout.player && layout.mode == PlayerMode::Bar;
        let bottom = if barred { t.s(BAR_H) + t.bar_inset() + inset } else { inset };
        let pad = t.s(TOAST_PAD);
        let mut surface = crate::ui::toast_surface(&t, t.s(TOAST_H / 2.0))
            .id("toast")
            .h(t.s(TOAST_H))
            .min_w(px(0.0))
            .flex()
            .items_center()
            .gap(pad)
            .px(pad)
            .text_size(t.text(TEXT_SM))
            .on_hover(cx.listener(|this, hovered: &bool, _, cx| this.hold_toast(*hovered, cx)))
            .child(div().min_w(px(0.0)).truncate().child(toast.text));
        if let Some(action) = toast.action {
            // The button sits at the right, as far from the edge as from the top and bottom.
            let run = action.run.clone();
            surface = surface.pr(t.s((TOAST_H - BUTTON_SMALL_H) / 2.0)).child(
                crate::ui_controls::small_glass_action(&t, "toast-action").child(action.label).on_click(cx.listener(move |this, _, _, cx| {
                    this.clear_toast();
                    run(this, cx);
                    cx.notify();
                })),
            );
        }
        Some(div().absolute().left(left).right(right).bottom(bottom + t.s(TOAST_GAP)).px(inset).flex().justify_center().child(surface).into_any_element())
    }

    /// opens under the button, its left edges lined up, or at the pointer when the button isn't known.
    pub fn open_toolbar_menu(&mut self, rows: Vec<MenuRow>, event: &gpui::ClickEvent, cx: &mut Context<Self>) {
        match crate::ui::control_at(event.position()) {
            Some(button) => self.open_menu(rows, point(button.left(), button.bottom() + self.theme.s(MENU_BUTTON_GAP)), false, cx),
            None => self.open_menu(rows, event.position() + point(px(0.0), self.theme.s(MENU_BUTTON_GAP)), false, cx),
        }
    }

    pub fn invalidate_nothing(&mut self, cx: &mut Context<Self>) {
        cx.notify();
    }

    /// usable as a `Block::View`.
    pub fn plain_block(render: impl Fn(&mut Shell, &crate::shell::Layout, &mut Window, &mut Context<Shell>) -> AnyElement + 'static) -> Block {
        Block::View(Rc::new(render))
    }
}

/// A toast message, with an optional action.
#[derive(Clone)]
pub struct Toast {
    pub text: SharedString,
    pub action: Option<ToastAction>,
    /// How long it stays while the pointer isn't on it.
    pub duration: std::time::Duration,
}

/// A toast's action, like Undo. It runs and the toast closes.
#[derive(Clone)]
pub struct ToastAction {
    pub label: SharedString,
    pub run: Rc<dyn Fn(&mut Shell, &mut Context<Shell>)>,
}

/// A smart playlist's rules: how they match, one rule per line, then the order and limit. Used by the rules panel and
/// Get Info.
pub fn rule_list(t: &crate::theme::Theme, sentence: Option<SharedString>, heading: Option<SharedString>, lines: &[SharedString], footnote: Option<SharedString>) -> gpui::Div {
    let line = |text: SharedString, first: bool| {
        div().py(t.s(8.0)).text_size(t.text(TEXT_MD)).line_height(relative(1.3)).text_color(t.t1()).when(!first, |d| d.border_t_1().border_color(t.line())).child(text)
    };
    div()
        .flex()
        .flex_col()
        .when_some(sentence, |d, s| d.child(div().pb(t.s(10.0)).mb(t.s(10.0)).border_b_1().border_color(t.line()).text_size(t.text(TEXT_MD)).line_height(relative(1.35)).text_color(t.t1()).child(s)))
        .when_some(heading, |d, h| d.child(div().mb(t.s(4.0)).text_size(t.text(TEXT_XS)).text_color(t.t2()).child(h)))
        .children(lines.iter().enumerate().map(|(i, text)| line(text.clone(), i == 0)))
        .when_some(footnote, |d, f| d.child(div().mt(t.s(6.0)).pt(t.s(10.0)).border_t_1().border_color(t.line()).text_size(t.text(TEXT_XS)).line_height(relative(1.4)).text_color(t.t2()).child(f)))
}

/// `lead` in tokens: the rule starts where the labels do after a check column, else at the icon cell.
fn menu_rule(t: &crate::theme::Theme, lead: f32) -> gpui::Div {
    div().h(px(1.0)).ml(t.s(lead)).mr(t.s(MENU_RULE_INSET)).my(t.s(MENU_RULE_GAP)).bg(gpui::rgba(crate::theme::MENU_RULE))
}

/// whether the move from `from` to `to` heads into `sub`: it goes toward the submenu's side, at an angle between the
/// lines from `from` to the near edge's top and bottom corners, each widened by `widen` radians.
fn heads_into(from: Point<Pixels>, to: Point<Pixels>, sub: Bounds<Pixels>, widen: f32) -> bool {
    if sub.size.width <= px(0.0) {
        return false;
    }
    let right = sub.center().x >= from.x;
    let edge = if right { sub.left() } else { sub.right() };
    let toward = if right { to.x > from.x } else { to.x < from.x };
    if !toward {
        return false;
    }
    let angle = |p: Point<Pixels>| f32::from(p.y - from.y).atan2(f32::from(p.x - from.x).abs());
    let moved = angle(to);
    moved >= angle(point(edge, sub.top())) - widen && moved <= angle(point(edge, sub.bottom())) + widen
}

/// a row's or quick button's hover lights it in the accent, so its glyphs take the accent's ink then.
const MENU_ROW_GROUP: &str = "menu-row";

fn lit_on_hover(glyph: gpui::Svg, ink: Option<gpui::Hsla>) -> gpui::Svg {
    match ink {
        Some(ink) => glyph.group_hover(MENU_ROW_GROUP, |s| s.text_color(ink)),
        None => glyph,
    }
}

/// `size` in tokens, `hover` the ink while its row is pointed at.
fn menu_icon(t: &crate::theme::Theme, glyph: MenuIcon, size: f32, color: gpui::Hsla, hover: Option<gpui::Hsla>) -> AnyElement {
    match glyph {
        MenuIcon::Named(name) => lit_on_hover(icon(t, name, size, color), hover).into_any_element(),
        MenuIcon::Downloaded => div().flex_none().size(t.s(size)).child(crate::ui::download_glyph(t, crate::ui::DownloadGlyph::Done, 1.0, size, color)).into_any_element(),
    }
}
