//! the Keyboard Shortcuts sheet: every shortcut in the app, then the ones that work in other apps.

use gpui::prelude::*;
use gpui::{AnyElement, Context, MouseButton, SharedString, Window, div, px};

use crate::focus::FocusStop;
use crate::global_shortcuts::{self as global, Action, GlobalGroup};
use crate::i18n::{n_, tr};
use crate::shell::Shell;
use crate::theme::Theme;
use crate::theme::size::*;
use crate::ui_controls::{DialogButton, dialog_button};
#[cfg(windows)]
use crate::ui::Tipped;

enum Keys {
    /// GPUI's key names, alternatives side by side.
    Strokes(&'static [&'static str]),
    /// the media keys, drawn as the bar's transport glyphs.
    Media,
}

struct Item {
    title: &'static str,
    keys: Keys,
    note: Option<&'static str>,
}

const fn item(title: &'static str, keys: &'static [&'static str]) -> Item {
    Item { title, keys: Keys::Strokes(keys), note: None }
}

const fn noted(title: &'static str, keys: &'static [&'static str], note: &'static str) -> Item {
    Item { title, keys: Keys::Strokes(keys), note: Some(note) }
}

/// every key the app answers: `bind_keys`, the list keys, Roundup's keys and Delete in the lists that remove songs.
const GROUPS: &[(&str, &[Item])] = &[
    (
        n_("Playback"),
        &[
            item(n_("Play or Pause"), &["space"]),
            item(n_("Next"), &["ctrl-right"]),
            item(n_("Previous"), &["ctrl-left"]),
            item(n_("Increase Volume"), &["ctrl-up"]),
            item(n_("Decrease Volume"), &["ctrl-down"]),
            Item { title: n_("Media Keys"), keys: Keys::Media, note: Some(n_("Handled by the system's media controls")) },
        ],
    ),
    (n_("Go"), &[item(n_("Back"), &["alt-left"]), item(n_("Forward"), &["alt-right"]), noted(n_("Search"), &["ctrl-f"], n_("Or the page's own filter, where it has one"))]),
    (
        n_("View"),
        &[
            item(n_("Show or Hide Sidebar"), &["f9"]),
            item(n_("Full Screen Player"), &["ctrl-shift-f"]),
            item(n_("Close the Full Screen Player"), &["escape"]),
            item(n_("Larger Interface"), &["ctrl-+"]),
            item(n_("Smaller Interface"), &["ctrl--"]),
            item(n_("Default Interface Size"), &["ctrl-0"]),
            item(n_("Enter Full Screen"), &["f11"]),
        ],
    ),
    (
        n_("Song Lists"),
        &[
            item(n_("Play the Selected Song"), &["enter"]),
            noted(n_("Get Info"), &["ctrl-i"], n_("For the selected song, else the page's album, playlist or artist")),
            item(n_("Select All"), &["ctrl-a"]),
            item(n_("Move the Selection"), &["up", "down"]),
            item(n_("Extend the Selection"), &["shift-up", "shift-down"]),
            noted(n_("Remove the Selected Songs"), &["delete", "backspace"], n_("In the queue, Downloads and Cached Songs")),
            item(n_("Scroll a Page"), &["pageup", "pagedown"]),
            item(n_("Scroll to the Top or Bottom"), &["home", "end"]),
        ],
    ),
    (
        n_("Window"),
        &[
            item(n_("Settings"), &["ctrl-,"]),
            item(n_("Keyboard Shortcuts"), &["ctrl-?"]),
            item(n_("Mini Player"), &["ctrl-alt-m"]),
            item(n_("Close a Dialog"), &["escape"]),
            item(n_("Close Window"), &["ctrl-w"]),
            item(n_("Quit Navia"), &["ctrl-q"]),
        ],
    ),
    (n_("Roundup"), &[item(n_("Next Card"), &["right"]), item(n_("Previous Card"), &["left"]), item(n_("Pause or Resume"), &["space"]), item(n_("Close Roundup"), &["escape"])]),
];

pub fn key_name(key: &str) -> String {
    let named = match key {
        "space" => n_("Space"),
        "escape" => n_("Esc"),
        "enter" => n_("Enter"),
        "tab" => n_("Tab"),
        "backspace" => n_("Backspace"),
        "delete" => n_("Delete||key"),
        "insert" => n_("Insert"),
        "home" => n_("Home||key"),
        "end" => n_("End||key"),
        "pageup" => n_("Page Up"),
        "pagedown" => n_("Page Down"),
        "up" => return "↑".into(),
        "down" => return "↓".into(),
        "left" => return "←".into(),
        "right" => return "→".into(),
        _ => return key.to_uppercase(),
    };
    tr(named).to_string()
}

/// `ctrl-shift-f` as `Ctrl+Shift+F`.
pub fn stroke_label(stroke: &str) -> String {
    let (mods, key) = match stroke.strip_suffix("--") {
        Some(mods) => (mods, "-"),
        None => stroke.rsplit_once('-').unwrap_or(("", stroke)),
    };
    let mut parts: Vec<String> = mods
        .split('-')
        .filter_map(|m| match m {
            "ctrl" => Some(tr(n_("Ctrl")).to_string()),
            "alt" => Some(tr(n_("Alt")).to_string()),
            "shift" => Some(tr(n_("Shift")).to_string()),
            _ => None,
        })
        .collect();
    parts.push(key_name(key));
    parts.join("+")
}

/// the modifiers held while a field records, as they lead a key's name.
#[cfg(windows)]
fn held_label(m: gpui::Modifiers) -> Option<String> {
    let parts: Vec<&str> = [(m.control, n_("Ctrl")), (m.alt, n_("Alt")), (m.shift, n_("Shift")), (m.platform, n_("Win"))].into_iter().filter(|(on, _)| *on).map(|(_, k)| tr(k)).collect();
    (!parts.is_empty()).then(|| parts.join("+") + "+")
}

fn row(t: &Theme, i: usize, title: SharedString, note: Option<SharedString>, problem: Option<SharedString>, keys: AnyElement) -> gpui::Div {
    let sub = match (problem, note) {
        (Some(problem), _) => Some(div().text_size(t.text(TEXT_SM)).text_color(crate::theme::danger_ink()).child(problem)),
        (None, Some(note)) => Some(div().text_size(t.text(TEXT_SM)).text_color(t.t2()).child(note)),
        _ => None,
    };
    let text = div().flex_1().min_w(px(0.0)).flex().flex_col().gap(t.s(1.0)).child(div().text_color(t.t1()).child(title)).children(sub);
    div().flex().flex_row().items_center().gap(t.s(SHORTCUT_ROW_GAP)).py(t.s(INFO_ROW_PAD_Y)).when(i > 0, |d| d.border_t_1().border_color(t.line())).child(text).child(keys)
}

fn group(t: &Theme, title: &'static str, rows: Vec<gpui::Div>) -> gpui::Div {
    div().flex().flex_col().gap(t.s(SHORTCUT_HEAD_GAP)).child(crate::ui::sheet_section_head(t, None, tr(title), None)).child(div().flex().flex_col().children(rows))
}

#[cfg(not(windows))]
fn keys_text(t: &Theme, text: impl Into<SharedString>, dim: bool) -> AnyElement {
    div().flex_none().text_color(if dim { t.t3() } else { t.t2() }).child(text.into()).into_any_element()
}

impl Shell {
    pub fn open_shortcuts(&mut self, cx: &mut Context<Self>) {
        if self.connect.is_some() {
            return;
        }
        self.shortcuts_open = true;
        global::refresh_assigned();
        cx.notify();
    }

    pub fn close_shortcuts(&mut self, cx: &mut Context<Self>) -> bool {
        let open = std::mem::take(&mut self.shortcuts_open);
        if open {
            self.stop_recording(cx);
            cx.notify();
        }
        open
    }

    pub fn stop_recording(&mut self, cx: &mut Context<Self>) {
        self.global_keys.problem = None;
        if self.global_keys.recording.take().is_some() {
            self.apply_global_keys();
            cx.notify();
        }
    }

    #[cfg(windows)]
    fn toggle_recording(&mut self, action: Action, cx: &mut Context<Self>) {
        if self.global_keys.recording == Some(action) {
            self.stop_recording(cx);
            return;
        }
        self.global_keys.recording = Some(action);
        self.global_keys.problem = None;
        self.apply_global_keys();
        cx.notify();
    }

    #[cfg(windows)]
    fn clear_global_key(&mut self, action: Action, cx: &mut Context<Self>) {
        self.prefs.global_keys.remove(action.id());
        self.prefs.save();
        if self.global_keys.problem.as_ref().is_some_and(|(a, _)| *a == action) {
            self.global_keys.problem = None;
        }
        self.apply_global_keys();
        cx.notify();
    }

    /// a key pressed while a field records. every key is taken, so nothing else in the window acts on it.
    pub fn record_key(&mut self, stroke: &gpui::Keystroke, cx: &mut Context<Self>) -> bool {
        let Some(action) = self.global_keys.recording else { return false };
        if !stroke.is_modifier_key() {
            self.global_keys.swallow = Some(stroke.clone());
        }
        #[cfg(windows)]
        self.record_windows_key(action, stroke, cx);
        #[cfg(not(windows))]
        let _ = (action, cx);
        true
    }

    #[cfg(windows)]
    fn record_windows_key(&mut self, action: Action, stroke: &gpui::Keystroke, cx: &mut Context<Self>) {
        use crate::global_shortcuts::{Mods, Verdict};
        use crate::i18n::trf;
        let m = stroke.modifiers;
        let Some((combo, kind)) = global::key_of(&stroke.key, Mods { ctrl: m.control, alt: m.alt, shift: m.shift, meta: m.platform }) else { return };
        let key = global::display(combo);
        let problem = match navia_core::global_keys::verdict(kind, combo.mods) {
            Verdict::Wait => return,
            Verdict::Cancel => return self.stop_recording(cx),
            Verdict::NeedsModifier => Some(trf("{key} needs Ctrl, Alt, Shift or Win.", &[("key", &key)])),
            Verdict::Record if global::reserved(combo) => Some(trf("{key} is reserved by Windows.", &[("key", &key)])),
            Verdict::Record => match self.key_owner(action, combo) {
                Some(other) => Some(trf("{key} is already used for {action}.", &[("key", &key), ("action", tr(other))])),
                None if !global::free(combo) => Some(trf("{key} is already used by another app.", &[("key", &key)])),
                None => None,
            },
        };
        match problem {
            Some(text) => self.global_keys.problem = Some((action, text)),
            None => {
                self.prefs.global_keys.insert(action.id().to_string(), combo.to_text());
                self.prefs.save();
                self.global_keys.recording = None;
                self.global_keys.problem = None;
                self.apply_global_keys();
            }
        }
        cx.notify();
    }

    /// another global action with the same keys, or an in-app shortcut a global key would take over.
    #[cfg(windows)]
    fn key_owner(&self, action: Action, combo: global::Combo) -> Option<&'static str> {
        if let Some((other, _)) = global::saved_keys(&self.prefs.global_keys).into_iter().find(|(a, c)| *a != action && *c == combo) {
            return Some(global::title(other));
        }
        if !combo.mods.commands() {
            return None;
        }
        let own = global::title(action);
        GROUPS.iter().flat_map(|(_, items)| items.iter()).filter(|item| item.title != own).find_map(|item| {
            let Keys::Strokes(strokes) = item.keys else { return None };
            strokes.iter().any(|s| gpui::Keystroke::parse(s).ok().and_then(|k| global::key_of(&k.key, global::Mods { ctrl: k.modifiers.control, alt: k.modifiers.alt, shift: k.modifiers.shift, meta: k.modifiers.platform })).is_some_and(|(c, _)| c == combo)).then_some(item.title)
        })
    }

    fn global_keys_cell(&self, action: Action, _window: &Window, cx: &mut Context<Self>) -> AnyElement {
        #[cfg(windows)]
        {
            self.key_field(action, _window, cx)
        }
        #[cfg(not(windows))]
        {
            let _ = cx;
            let t = self.theme;
            match self.global_keys.assigned.get(&action) {
                Some(keys) => keys_text(&t, keys.clone(), false),
                None => keys_text(&t, tr("none"), true),
            }
        }
    }

    /// a field as the system's shortcut fields are: click to record, the keys once set, and a clear mark.
    #[cfg(windows)]
    fn key_field(&self, action: Action, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let t = self.theme;
        let recording = self.global_keys.recording == Some(action);
        let key = global::saved_keys(&self.prefs.global_keys).into_iter().find(|(a, _)| *a == action).map(|(_, c)| c);
        let held = recording.then(|| held_label(window.modifiers())).flatten();
        let (text, bright): (SharedString, bool) = match (recording, key) {
            (true, _) => held.map_or((tr("Press keys now").into(), false), |h| (h.into(), true)),
            (false, Some(combo)) => (global::display(combo).into(), true),
            (false, None) => (tr("none").into(), false),
        };
        let index = Action::ALL.iter().position(|a| *a == action).unwrap_or(0);
        let set = key.is_some() && !recording;
        let name = tr(global::title(action));
        let field = div()
            .id(("key-field", index))
            .relative()
            .flex()
            .flex_row()
            .items_center()
            .justify_center()
            .flex_none()
            .w(t.s(KEY_FIELD_W))
            .h(t.s(CHIP_H))
            .px(t.s(if set { KEY_CLEAR_ROOM } else { CHIP_PAD }))
            .rounded_full()
            .bg(t.row())
            .when(!recording, |d| d.hover(move |s| s.bg(t.hover())))
            .when(recording, |d| d.shadow(vec![crate::ui_controls::ring(t.accent_hsla())]))
            .text_size(t.text(TEXT_SM))
            .text_color(if bright { t.t1() } else { t.t3() })
            .child(div().truncate().child(text))
            .tip(&t, crate::i18n::trf("{action} Shortcut", &[("action", name)]))
            .stop_top(&t)
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_click(cx.listener(move |this, _, _, cx| this.toggle_recording(action, cx)));
        let clear = set.then(|| {
            div()
                .id(("key-clear", index))
                .absolute()
                .top_0()
                .bottom_0()
                .right(t.s(KEY_CLEAR_INSET))
                .flex()
                .items_center()
                .child(crate::ui::hover_track(("key-clear", index)))
                .child(crate::ui::icon(&t, "x-circle-fill", SEARCH_CLEAR_SM, crate::ui::ink(("key-clear", index)).color(t.t3(), t.t1())))
                .tip(&t, crate::i18n::trf("Clear {action} Shortcut", &[("action", name)]))
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_click(cx.listener(move |this, _, _, cx| {
                    cx.stop_propagation();
                    this.clear_global_key(action, cx);
                }))
        });
        div().relative().flex_none().child(field).children(clear).into_any_element()
    }

    fn render_global_part(&self, window: &Window, cx: &mut Context<Self>) -> Option<gpui::Div> {
        if !global::available() {
            return None;
        }
        let t = self.theme;
        let offered = global::offered(self.integrations.media_keys_handled);
        let mut part = div().flex().flex_col().gap(t.s(SHORTCUT_TITLE_GAP)).mt(t.s(SHORTCUT_PART_GAP - SHEET_SECTION_GAP)).child(crate::ui::dialog_title(&t, tr("In Other Apps")));
        if global::can_configure() {
            let choose = crate::view_settings::settings_button(&t, "global-shortcuts", tr("Choose Keys…"), true).stop_top(&t).on_click(|_, _, _| crate::global_shortcuts::configure());
            part = part.child(div().flex().flex_row().items_center().gap(t.s(SHORTCUT_ROW_GAP)).child(div().flex_1().min_w(px(0.0)).child(crate::ui::dialog_note(&t, tr("The desktop keeps these keys, in its own shortcut settings.")))).child(choose));
        }
        let mut groups = div().flex().flex_col().gap(t.s(SHEET_SECTION_GAP));
        for g in GlobalGroup::ALL {
            let actions: Vec<Action> = offered.iter().copied().filter(|a| a.group() == g).collect();
            if actions.is_empty() {
                continue;
            }
            let rows = actions
                .iter()
                .enumerate()
                .map(|(i, a)| {
                    let problem = self.global_keys.problem.as_ref().filter(|(p, _)| p == a).map(|(_, text)| SharedString::from(text.clone()));
                    row(&t, i, tr(global::title(*a)).into(), global::note(*a).map(|n| tr(n).into()), problem, self.global_keys_cell(*a, window, cx))
                })
                .collect();
            groups = groups.child(group(&t, global::group_title(g), rows));
        }
        Some(part.child(groups))
    }

    pub fn render_shortcuts(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        if !self.shortcuts_open {
            return None;
        }
        let t = self.theme;
        let mut body = div()
            .id("shortcuts-body")
            .flex_1()
            .min_h(px(0.0))
            .mx(-t.s(DIALOG_PAD))
            .px(t.s(DIALOG_PAD))
            .pb(t.s(DIALOG_GAP))
            .overflow_y_scroll()
            .flex()
            .flex_col()
            .gap(t.s(SHEET_SECTION_GAP))
            .on_mouse_down(MouseButton::Left, cx.listener(|this, _, _, cx| this.stop_recording(cx)));
        for (title, items) in GROUPS {
            let rows = items
                .iter()
                .enumerate()
                .map(|(i, item)| {
                    let keys = match item.keys {
                        Keys::Strokes(strokes) => div().flex().flex_row().flex_none().gap(t.s(SHORTCUT_KEY_GAP)).text_color(t.t2()).children(strokes.iter().map(|s| div().child(stroke_label(s)))).into_any_element(),
                        Keys::Media => div()
                            .flex()
                            .flex_row()
                            .items_center()
                            .flex_none()
                            .gap(t.s(SHORTCUT_KEY_GAP))
                            .children(["rewind-fill", "play-fill", "fast-forward-fill"].map(|name| crate::ui::icon(&t, name, SHORTCUT_MEDIA_ICON, t.t2())))
                            .into_any_element(),
                    };
                    row(&t, i, tr(item.title).into(), item.note.map(|n| tr(n).into()), None, keys)
                })
                .collect();
            body = body.child(group(&t, title, rows));
        }
        if let Some(part) = self.render_global_part(window, cx) {
            body = body.child(part);
        }
        let done = dialog_button(&t, "shortcuts-done", DialogButton::Primary, true).child(tr("Done")).stop_top(&t).on_click(cx.listener(|this, _, _, cx| {
            this.close_shortcuts(cx);
        }));
        Some(
            crate::ui::dialog_scrim(&t, "shortcuts-scrim")
                .on_mouse_down(MouseButton::Left, cx.listener(|this, _, _, cx| {
                    this.close_shortcuts(cx);
                }))
                .child(crate::ui::dialog_sheet(&t, "shortcuts", window.viewport_size().height).child(crate::ui::dialog_title(&t, tr("Keyboard Shortcuts"))).child(body).child(crate::ui::dialog_sheet_actions(&t).child(done)))
                .into_any_element(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strokes_read_as_the_keys() {
        assert_eq!(stroke_label("ctrl-shift-f"), "Ctrl+Shift+F");
        assert_eq!(stroke_label("ctrl--"), "Ctrl+-");
        assert_eq!(stroke_label("ctrl-+"), "Ctrl++");
        assert_eq!(stroke_label("alt-left"), "Alt+←");
        assert_eq!(stroke_label("f9"), "F9");
    }
}
