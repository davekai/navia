
use gpui::prelude::*;
use gpui::{AnyElement, Context, MouseButton, Window, div, px};
use navia_core::playlist_import::Service;
use navia_core::playlist_import::spotify_library::LibraryError;
use navia_core::playlist_import::liked_sync::{LikedError, LikedMode, LikedReport};
use navia_core::playlist_import::spotify_sync::{Counts, SyncError};
use navia_core::playlist_import::sync::{SourceInfo, UpdateError, UpdateReport};
use navia_core::playlist_import::two_way::Row;
use navia_core::spotify_connect::ConnectError;

use crate::core_library::spotify_connect::SpotifySignIn;
use crate::focus::FocusStop;
use crate::i18n::{n_, tr, trf, trn};
use crate::pages::Block;
use crate::shell::{Layout, Shell};
use crate::theme::size::*;
use crate::ui::icon;
use crate::ui_controls::{DialogButton, dialog_button, switch};
use crate::view_menu::{MenuRow, Submenu};
use crate::view_playlist_import::{ImportMode, service_mark};
use crate::view_settings::{SettingRow, needs, settings_card};

pub const AUTOPLAY_NAVIA_SPOTIFY_HINT: &str = n_("Picks from the server's suggestions, your plays and favorites, Spotify, and Deezer and ListenBrainz when they're on.");
const LAST_FM_LEAD: &str = n_("Similar songs from Last.fm aren't free anymore. Connect Spotify to keep Autoplay, radios and mixes as good as before.");

#[derive(Clone, Copy, PartialEq, Eq)]
enum AskHost {
    Card,
    Dialog,
}

const RECOMMEND_HINT: &str = n_("Adds Spotify's song radio to Autoplay, Song Radio and your mixes. Sends song names to Spotify from this computer.");

pub fn signed_out_text() -> &'static str {
    tr("Spotify signed you out. Connect again.")
}

#[derive(Clone, Debug)]
pub struct AccountPlaylist {
    pub id: String,
    pub name: String,
    pub owner: String,
    pub picture: Option<String>,
    pub liked: bool,
    pub count: Option<u32>,
    pub kind: Kind,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Liked,
    Own,
    Collaborative,
    Followed,
}

impl AccountPlaylist {
    pub fn can_two_way(&self) -> bool {
        matches!(self.kind, Kind::Own | Kind::Collaborative)
    }

    pub fn whose(&self) -> String {
        match self.kind {
            Kind::Liked => [self.count.map(|n| trn("{count} Song", "{count} Songs", n as usize)), Some(tr("Merges with your favorites").to_string())].into_iter().flatten().collect::<Vec<_>>().join(" • "),
            Kind::Collaborative => format!("{} • {}", self.owner, tr("Collaborative")),
            Kind::Followed => self.owner.clone(),
            Kind::Own => String::new(),
        }
    }
}

#[derive(Default)]
pub struct SpotifyUi {
    pub problem: Option<String>,
    liked_key: Option<Option<String>>,
}

fn change_text(c: &Counts) -> String {
    let mut parts = Vec::new();
    if c.added > 0 {
        parts.push(trn("{count} added", "{count} added", c.added));
    }
    if c.removed > 0 {
        parts.push(trn("{count} removed", "{count} removed", c.removed));
    }
    if c.moved > 0 {
        parts.push(trn("{count} moved", "{count} moved", c.moved));
    }
    if parts.is_empty() { tr("no changes").to_string() } else { parts.join(", ") }
}

fn done_text(r: &UpdateReport, name: &str, two_way: bool) -> String {
    let here = if r.received.is_empty() { Counts { added: r.added, ..Default::default() } } else { r.received };
    if here.is_empty() && r.sent.is_empty() {
        return tr("Already in sync with Spotify").to_string();
    }
    let mut parts = Vec::new();
    if !here.is_empty() {
        parts.push(if two_way && !r.sent.is_empty() { trf("{changes} here", &[("changes", &change_text(&here))]) } else { change_text(&here) });
    }
    if !r.sent.is_empty() {
        parts.push(trf("{changes} on Spotify", &[("changes", &change_text(&r.sent))]));
    }
    synced_text(name, &parts)
}

/// "Liked Songs synced: 412 added, 197 not in the library."
fn synced_text(name: &str, parts: &[String]) -> String {
    trf("{name} synced: {changes}.", &[("name", name), ("changes", &parts.join(", "))])
}

fn liked_text(r: &LikedReport) -> String {
    let mut parts = Vec::new();
    if r.starred > 0 {
        parts.push(trn("{count} added", "{count} added", r.starred));
    }
    if r.unstarred > 0 {
        parts.push(trn("{count} removed", "{count} removed", r.unstarred));
    }
    if r.liked > 0 {
        parts.push(trn("{count} liked on Spotify", "{count} liked on Spotify", r.liked));
    }
    if r.unliked > 0 {
        parts.push(trn("{count} unliked on Spotify", "{count} unliked on Spotify", r.unliked));
    }
    if r.not_in_library > 0 {
        parts.push(trn("{count} not in the library", "{count} not in the library", r.not_in_library));
    }
    if parts.is_empty() { tr("Liked Songs and your favorites already match").to_string() } else { synced_text(tr("Liked Songs"), &parts) }
}

fn busy_text(until_ms: i64) -> String {
    trf("Spotify is limiting requests, try again at {time}.", &[("time", &crate::i18n::fmt_date_time(until_ms / 1000))])
}

fn library_error_text(e: &LibraryError) -> String {
    match e {
        LibraryError::SignedOut => signed_out_text().to_string(),
        LibraryError::Busy { retry_at_ms } => busy_text(*retry_at_ms),
        other => other.to_string(),
    }
}

fn sync_error_text(e: &SyncError) -> String {
    match e {
        SyncError::Spotify(e) => library_error_text(e),
        SyncError::Partial => tr("Spotify sent only part of the playlist. Try again later.").to_string(),
        SyncError::ReadOnly => tr("Only the owner and collaborators can change this playlist on Spotify.").to_string(),
        SyncError::NotPaired => tr("This playlist isn’t synced both ways.").to_string(),
        SyncError::Changed => tr("The playlist changed meanwhile.").to_string(),
        other => other.to_string(),
    }
}

fn update_error_text(e: &UpdateError) -> String {
    match e {
        UpdateError::TwoWay(e) => sync_error_text(e),
        UpdateError::SignedOut => signed_out_text().to_string(),
        other => other.to_string(),
    }
}

fn liked_error_text(e: &LikedError) -> String {
    match e {
        LikedError::Spotify(e) => library_error_text(e),
        other => other.to_string(),
    }
}

fn connect_error_text(e: &ConnectError) -> String {
    match e {
        ConnectError::Port(port) => trf("Couldn’t wait for the sign-in: another app is using port {port}.", &[("port", &port.to_string())]),
        ConnectError::Refused(_) | ConnectError::TimedOut | ConnectError::SignedOut => tr("Spotify didn’t finish the sign-in. Try again.").to_string(),
        other => other.to_string(),
    }
}

fn connect_button(t: &crate::theme::Theme, id: &'static str, enabled: bool) -> gpui::Stateful<gpui::Div> {
    service_button(t, id, enabled, tr("Connect Spotify").into(), false)
}

fn service_button(t: &crate::theme::Theme, id: &'static str, enabled: bool, label: gpui::SharedString, busy: bool) -> gpui::Stateful<gpui::Div> {
    use crate::color::Srgb;
    let ink: gpui::Hsla = gpui::rgb(crate::theme::SPOTIFY_INK).into();
    let glyph = if busy { crate::ui::spinner(t, "spotify-step-spin", SPINNER_BUTTON, ink) } else { icon(t, "spotify_mark", SERVICE_MARK, ink).into_any_element() };
    crate::ui_controls::service_action(t, id, enabled, Srgb::hex(crate::theme::SPOTIFY_FILL), Srgb::hex(crate::theme::SPOTIFY_FILL_HOVER), ink).child(glyph).child(label)
}

impl Shell {
    pub fn spotify_connected(&self) -> bool {
        self.core.as_ref().is_some_and(|c| c.lib.spotify_sign_in_state() == SpotifySignIn::SignedIn)
    }

    /// nothing to merge into while the server has favorites off.
    pub fn spotify_offers_liked(&self) -> bool {
        self.favorites_on && (self.spotify_connected() || self.core.as_ref().is_some_and(|c| c.lib.liked_mode() != LikedMode::Off))
    }

    pub fn liked_source_rows(&mut self) -> Vec<MenuRow> {
        if !self.spotify_offers_liked() {
            return Vec::new();
        }
        let mut rows = self.spotify_liked_rows(None);
        rows.push(MenuRow::Divider);
        rows
    }

    fn spotify_busy_until(&self) -> Option<i64> {
        self.core.as_ref().and_then(|c| c.lib.with_spotify(|s| s.busy_until()))
    }

    pub fn recommends_with_spotify(&self) -> bool {
        self.spotify_connected() && self.core.as_ref().is_some_and(|c| c.lib.spotify_recommendations())
    }

    pub fn spotify_connect(&mut self, cx: &mut Context<Self>) {
        let Some(lib) = self.core.as_ref().map(|c| c.lib.clone()) else { return };
        self.spotify_ui.problem = None;
        match lib.begin_spotify_sign_in() {
            Ok(link) => cx.open_url(&link),
            Err(e) => self.spotify_ui.problem = Some(connect_error_text(&e)),
        }
        cx.notify();
    }

    fn spotify_cancel(&mut self, cx: &mut Context<Self>) {
        if let Some(core) = self.core.as_ref() {
            core.lib.cancel_spotify_sign_in();
        }
        cx.notify();
    }

    fn spotify_problem(&self) -> Option<String> {
        if let Some(until) = self.spotify_busy_until() {
            return Some(busy_text(until));
        }
        let lib = self.core.as_ref()?.lib.clone();
        match lib.spotify_sign_in_state() {
            SpotifySignIn::Failed(e) => Some(connect_error_text(&e)),
            _ => self.spotify_ui.problem.clone(),
        }
    }

    pub fn spotify_open_account(&mut self) {
        let Some(lib) = self.core.as_ref().map(|c| c.lib.clone()) else { return };
        if lib.with_spotify(|s| s.library.as_ref().is_none_or(|r| r.is_err())) {
            lib.load_spotify_library();
        }
        if lib.with_spotify(|s| s.account.is_none()) {
            lib.load_spotify_account();
        }
    }

    pub fn spotify_load_editable(&mut self) {
        let Some(lib) = self.core.as_ref().map(|c| c.lib.clone()) else { return };
        if self.spotify_connected() && lib.with_spotify(|s| s.library.is_none()) {
            lib.load_spotify_library();
        }
    }

    pub fn spotify_playlists(&self) -> Option<Vec<AccountPlaylist>> {
        let lib = self.core.as_ref()?.lib.clone();
        let favorites = self.favorites_on;
        lib.with_spotify(|s| {
            let library = s.library.as_ref()?.as_ref().ok()?;
            let me = s.account.as_ref().map(|a| a.id.clone());
            let mut out = Vec::new();
            if let Some(count) = library.liked_songs.filter(|_| favorites) {
                out.push(AccountPlaylist { id: navia_core::playlist_import::spotify::LIKED_SONGS.to_string(), name: tr("Liked Songs").to_string(), owner: s.account.as_ref().map(|a| a.name.clone()).unwrap_or_default(), picture: None, liked: true, count: Some(count), kind: Kind::Liked });
            }
            out.extend(library.playlists.iter().map(|p| {
                let kind = if !p.editable { Kind::Followed } else if me.as_ref().is_none_or(|me| *me == p.owner_id) { Kind::Own } else { Kind::Collaborative };
                AccountPlaylist { id: p.id.clone(), name: p.name.clone(), owner: p.owner_name.clone(), picture: p.picture.clone(), liked: false, count: None, kind }
            }));
            Some(out)
        })
    }

    pub fn spotify_library_problem(&self) -> Option<String> {
        if let Some(until) = self.spotify_busy_until() {
            return Some(busy_text(until));
        }
        let lib = self.core.as_ref()?.lib.clone();
        lib.with_spotify(|s| match s.library.as_ref() {
            Some(Err(e)) => Some(library_error_text(e)),
            _ => None,
        })
    }

    pub fn spotify_profile_ref(&self) -> Option<(String, Option<String>)> {
        self.core.as_ref()?.lib.with_spotify(|s| s.account.as_ref().map(|a| (a.id.clone(), a.picture.clone())))
    }

    pub fn spotify_can_two_way(&self, source: &SourceInfo) -> bool {
        let Some(lib) = self.core.as_ref().map(|c| c.lib.clone()) else { return false };
        self.spotify_connected() && source.service == Service::Spotify && source.source_id != navia_core::playlist_import::spotify::LIKED_SONGS && lib.with_spotify(|s| s.editable().is_some_and(|e| e.contains(&source.source_id)))
    }

    pub fn spotify_problem_text(&self, playlist_id: &str) -> Option<String> {
        self.core.as_ref()?.lib.with_spotify(|s| s.problem(playlist_id).map(update_error_text))
    }

    pub fn spotify_liked_problem_text(&self) -> Option<String> {
        self.core.as_ref()?.lib.with_spotify(|s| s.liked_problem.as_ref().map(liked_error_text))
    }

    pub fn spotify_sync_row(&mut self, playlist_id: &str, key: Option<String>) -> MenuRow {
        if self.core.is_none() {
            return MenuRow::plain_off(tr("Sync Now"));
        }
        let label = tr("Sync Now");
        if !self.spotify_connected() {
            return MenuRow::disabled(label, ImportMode::TwoWay.glyph(false), tr("Connect Spotify in Settings first."));
        }
        if let Some(why) = self.sync_held(playlist_id, "Spotify") {
            return MenuRow::held(label, Some(ImportMode::TwoWay.glyph(false)), None, why);
        }
        let id = playlist_id.to_string();
        MenuRow::item(label, ImportMode::TwoWay.glyph(false), move |this, cx| this.spotify_sync_now(id.clone(), key.clone(), cx))
    }

    pub fn spotify_open_row(&self, source_id: &str) -> MenuRow {
        let link = spotify_link(source_id);
        MenuRow::plain(tr("Open in Spotify"), move |_, cx| cx.open_url(&link))
    }

    pub fn spotify_liked_rows(&mut self, key: Option<String>) -> Vec<MenuRow> {
        let Some(lib) = self.core.as_ref().map(|c| c.lib.clone()) else { return Vec::new() };
        let on = self.spotify_connected();
        let held = self.sync_held(crate::core_library::spotify_connect::LIKED_KEY, "Spotify");
        let mode = lib.liked_mode();
        let current = match mode {
            LikedMode::Off => None,
            LikedMode::Sync => Some(ImportMode::Sync),
            LikedMode::TwoWay => Some(ImportMode::TwoWay),
        };
        let mut rows = Vec::new();
        if let Some(current) = current {
            rows.push(if !on {
                MenuRow::disabled(tr("Sync Now"), current.glyph(false), tr("Connect Spotify in Settings first."))
            } else if let Some(why) = held.clone() {
                MenuRow::held(tr("Sync Now"), Some(current.glyph(false)), None, why)
            } else {
                let key = key.clone();
                MenuRow::item(tr("Sync Now"), current.glyph(false), move |this, cx| this.spotify_merge_liked(None, false, key.clone(), cx))
            });
        }
        let choices: Vec<MenuRow> = ImportMode::ALL
            .iter()
            .map(|next| {
                let (next, key) = (*next, key.clone());
                let label = next.liked_label();
                if let Some(why) = held.clone().filter(|_| on) {
                    return MenuRow::held(label, None, Some(Some(next) == current), why);
                }
                if !on {
                    return MenuRow::plain_off(label);
                }
                MenuRow::check(label, Some(next) == current, move |this, cx| {
                    if Some(next) != current {
                        let mode = match next {
                            ImportMode::Once => None,
                            ImportMode::Sync => Some(LikedMode::Sync),
                            ImportMode::TwoWay => Some(LikedMode::TwoWay),
                        };
                        this.spotify_merge_liked(mode, next == ImportMode::Once, key.clone(), cx);
                    }
                })
            })
            .collect();
        rows.push(MenuRow::submenu(trf("Sync with {service}", &[("service", "Spotify")]), current.unwrap_or(ImportMode::Once).glyph(false), Submenu { lead: Vec::new(), items: choices, find: None, empty: None }));
        if current.is_some() {
            let key = key.clone();
            rows.push(match held {
                Some(why) => MenuRow::held(tr("Stop Syncing"), None, None, why),
                None => MenuRow::plain(tr("Stop Syncing"), move |this, cx| this.spotify_merge_liked(Some(LikedMode::Off), false, key.clone(), cx)),
            });
        }
        rows.push(self.spotify_open_row(navia_core::playlist_import::spotify::LIKED_SONGS));
        rows
    }

    pub fn spotify_merge_liked(&mut self, mode: Option<LikedMode>, once: bool, key: Option<String>, cx: &mut Context<Self>) {
        let Some(lib) = self.core.as_ref().map(|c| c.lib.clone()) else { return };
        match (mode, once) {
            (_, true) => lib.set_liked_mode(LikedMode::Off, true),
            (Some(LikedMode::Off), _) => {
                lib.set_liked_mode(LikedMode::Off, false);
                self.source_watch.failed.remove(crate::core_library::spotify_connect::LIKED_KEY);
                self.tell(key, tr("Liked Songs won’t sync with Spotify anymore").to_string(), cx);
                cx.notify();
                return;
            }
            (Some(m), _) => lib.set_liked_mode(m, false),
            (None, _) => lib.merge_liked_now(),
        }
        self.spotify_ui.liked_key = Some(key);
        self.source_watch.failed.remove(crate::core_library::spotify_connect::LIKED_KEY);
        self.tick_sync_lines(cx);
        cx.notify();
    }

    pub fn spotify_sync_now(&mut self, playlist_id: String, key: Option<String>, cx: &mut Context<Self>) {
        let Some(lib) = self.core.as_ref().map(|c| c.lib.clone()) else { return };
        self.source_watch.failed.remove(&playlist_id);
        self.source_watch.syncs.insert(playlist_id.clone(), key);
        lib.sync_two_way(playlist_id);
        self.tick_sync_lines(cx);
        cx.notify();
    }

    pub fn spotify_results(&mut self, cx: &mut Context<Self>) {
        let Some(lib) = self.core.as_ref().map(|c| c.lib.clone()) else { return };
        let pending: Vec<(String, Option<String>)> = self.source_watch.syncs.iter().map(|(id, key)| (id.clone(), key.clone())).collect();
        for (id, key) in pending {
            if let Some(outcome) = lib.take_two_way_outcome(&id) {
                self.source_watch.syncs.remove(&id);
                let name = self.playlists_full.iter().find(|p| p.id.as_ref() == id).map_or_else(|| lib.playlist_source(&id).map(|s| s.name).unwrap_or_default(), |p| p.name.to_string());
                let text = match outcome {
                    Ok(r) => done_text(&r, &name, lib.two_way(&id)),
                    Err(e) => {
                        self.source_watch.failed.insert(id.clone());
                        update_error_text(&e)
                    }
                };
                self.tell(key, text, cx);
            }
        }
        if self.spotify_ui.liked_key.is_some()
            && let Some(outcome) = lib.take_liked_outcome()
        {
            let key = self.spotify_ui.liked_key.take().flatten();
            let text = match outcome {
                Ok(r) => liked_text(&r),
                Err(e) => {
                    self.source_watch.failed.insert(crate::core_library::spotify_connect::LIKED_KEY.to_string());
                    liked_error_text(&e)
                }
            };
            self.tell(key, text, cx);
        }
        self.invalidate_page();
    }

    /// the first-run step shows once per account, `key` being its `account_key`.
    pub fn asks_spotify_account(&self, key: &str, connected: bool) -> bool {
        !connected && !self.prefs.spotify_step_asked.contains(key)
    }

    pub(crate) fn spotify_step_key(&self) -> Option<String> {
        self.core.as_ref().map(|c| crate::account::account_key(c.lib.server_url(), c.lib.username()))
    }

    fn answer_spotify_step(&mut self, cx: &mut Context<Self>) {
        if let Some(key) = self.spotify_step_key() {
            self.prefs.spotify_step_asked.insert(key);
            self.prefs.save();
        }
        if let Some(core) = self.core.as_ref() {
            core.lib.cancel_spotify_sign_in();
        }
        self.connect = None;
        self.spotify_ask_open = false;
        self.controls.text = None;
        cx.notify();
    }

    fn consider_spotify_ask(&mut self) {
        if !self.spotify_ask_open && self.connect.is_none() && self.core.is_some() && self.library_state == crate::shell::LibraryState::Ready && self.spotify_step_key().is_some_and(|key| self.asks_spotify_account(&key, self.spotify_connected())) {
            self.spotify_ask_open = true;
        }
    }

    pub fn render_spotify_step(&mut self, layout: &Layout, cx: &mut Context<Self>) -> gpui::Div {
        let t = self.theme;
        let parts = self.spotify_ask_parts(AskHost::Card, layout, cx);
        div().flex().flex_col().gap(t.s(CONNECT_GAP)).children(parts)
    }

    pub fn render_spotify_ask(&mut self, layout: &Layout, cx: &mut Context<Self>) -> Option<AnyElement> {
        self.consider_spotify_ask();
        if !self.spotify_ask_open {
            return None;
        }
        let t = self.theme;
        let title = if self.spotify_sign_in_shown() == SpotifySignIn::SignedIn { tr("Spotify is connected") } else { tr("Have a Spotify account?") };
        let parts = self.spotify_ask_parts(AskHost::Dialog, layout, cx);
        Some(
            crate::ui::dialog_scrim(&t, "spotify-ask-scrim")
                .on_mouse_down(gpui::MouseButton::Left, cx.listener(|this, _, _, cx| this.answer_spotify_step(cx)))
                .child(crate::ui::dialog_panel(&t, "spotify-ask").child(crate::ui::dialog_title(&t, title)).children(parts))
                .into_any_element(),
        )
    }

    fn spotify_sign_in_shown(&self) -> SpotifySignIn {
        let shown = self.connect.as_ref().and_then(|c| c.sign_in_shown.clone()).or_else(|| self.spotify_ask_shown.clone());
        shown.or_else(|| self.core.as_ref().map(|c| c.lib.spotify_sign_in_state())).unwrap_or(SpotifySignIn::SignedOut)
    }

    fn spotify_ask_parts(&mut self, host: AskHost, layout: &Layout, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let t = self.theme;
        let card = host == AskHost::Card;
        let shown = self.connect.as_ref().and_then(|c| c.sign_in_shown.clone()).or_else(|| self.spotify_ask_shown.clone());
        let lib = self.core.as_ref().map(|c| c.lib.clone());
        let state = self.spotify_sign_in_shown();
        let heading = |this: &Self, title: &'static str, lead: &'static str| -> AnyElement {
            if card { this.connect_heading(tr(title).into(), tr(lead).into()).into_any_element() } else { crate::ui::dialog_text(&t, tr(lead)).into_any_element() }
        };
        let actions = |buttons: Vec<gpui::Stateful<gpui::Div>>| -> AnyElement {
            if card {
                div().flex().flex_row().gap(t.s(DIALOG_ACTIONS_GAP)).mt(t.s(DIALOG_ACTIONS_TOP)).children(buttons.into_iter().map(|b| b.flex_1())).into_any_element()
            } else {
                crate::ui::dialog_actions(&t).children(buttons).into_any_element()
            }
        };
        let mut parts = Vec::new();
        if state == SpotifySignIn::SignedIn {
            let account = lib.as_ref().and_then(|l| l.with_spotify(|s| s.account.as_ref().map(|a| (a.name.clone(), a.picture.clone()))));
            let picture = account.as_ref().and_then(|(_, p)| p.clone()).map(|url| self.remote_picture(&url, SERVICE_MARK, true, layout));
            let name: gpui::SharedString = account.as_ref().map_or_else(|| tr("Spotify account").into(), |(n, _)| n.clone().into());
            let row = div()
                .flex()
                .flex_row()
                .items_center()
                .gap(t.s(STATUS_GAP))
                .px(t.s(STATUS_PAD_X))
                .py(t.s(STATUS_PAD_Y))
                .rounded(t.s(R_MD))
                .bg(gpui::rgba(crate::theme::STATUS_FILL))
                .child(service_mark(&t, Service::Spotify))
                .children(picture)
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .flex_1()
                        .min_w(px(0.0))
                        .child(div().font_weight(gpui::FontWeight::MEDIUM).text_color(t.t_em()).child(name))
                        .when(account.is_some(), |d| d.child(div().mt(t.s(2.0)).text_size(t.text(TEXT_SM)).text_color(t.t2()).child(tr("Spotify account")))),
                )
                .child(icon(&t, "check-circle-fill", 20.0, gpui::rgb(crate::theme::SPOTIFY_FILL)));
            let next = crate::ui_controls::primary_action(&t, "spotify-step-continue", true).child(tr("Continue")).stop(&t).on_click(cx.listener(|this, _, _, cx| this.answer_spotify_step(cx)));
            parts.push(heading(self, n_("Spotify is connected"), n_("Autoplay, radios and mixes now get suggestions from Spotify too.")));
            parts.push(row.into_any_element());
            parts.push(crate::ui::dialog_note(&t, tr("Bring over your playlists any time from Settings > Spotify.")).into_any_element());
            parts.push(actions(vec![next]));
            return parts;
        }
        let waiting = state == SpotifySignIn::Waiting;
        let problem = match &state {
            SpotifySignIn::Failed(e) => Some(connect_error_text(e)),
            _ if shown.is_some() => None,
            _ => self.spotify_problem(),
        };
        let busy = shown.is_none() && self.spotify_busy_until().is_some();
        let not_now = crate::ui_controls::glass_action(&t, "spotify-step-not-now").child(if waiting { tr("Cancel") } else { tr("Not Now") }).stop(&t).on_click(cx.listener(move |this, _, _, cx| {
            if waiting { this.spotify_cancel(cx) } else { this.answer_spotify_step(cx) }
        }));
        let label = if waiting { tr("Waiting for Spotify…") } else { tr("Connect Spotify") };
        let connect = service_button(&t, "spotify-step-connect", !waiting && !busy, label.into(), waiting).when(!waiting && !busy, |d| d.stop(&t).on_click(cx.listener(|this, _, _, cx| this.spotify_connect(cx))));
        let lead = if card { n_("Connect it and Navia gets to know your taste better.") } else { LAST_FM_LEAD };
        parts.push(heading(self, n_("Have a Spotify account?"), lead));
        parts.push(
            self.connect_facts(&[
                ("sparkle-regular", n_("Better Autoplay, radios, mixes and Recommended.")),
                ("playlist-regular", n_("Your playlists, private ones too, ready to import.")),
                ("magnifying-glass-regular", n_("Public playlists in Search.")),
            ])
            .into_any_element(),
        );
        if waiting {
            parts.push(self.connect_fact("globe-hemisphere-west-regular", tr("Finish signing in in your browser…").into()).px(t.s(STATUS_PAD_X)).into_any_element());
        }
        if let Some(text) = problem {
            parts.push(self.connect_status(crate::view_connect::StatusKind::Bad, text.into(), None));
        }
        parts.push(crate::ui::dialog_note(&t, tr("Sends song names to Spotify from this computer. You sign in on Spotify’s own page. Change it any time in Settings > Spotify.")).into_any_element());
        parts.push(actions(vec![not_now, connect]));
        parts
    }

    pub fn render_settings_spotify_account(&mut self, _main_tokens: f32, window: &mut Window, cx: &mut Context<Self>) -> Option<gpui::Div> {
        let t = self.theme;
        let lib = self.core.as_ref()?.lib.clone();
        let layout = self.window_layout(window);
        let problem = self.spotify_problem();
        let account = match lib.spotify_sign_in_state() {
            SpotifySignIn::Waiting => {
                let cancel = crate::view_album::text_button_on(&t, "spotify-cancel", None, tr("Cancel"), true, t.t1().into()).stop(&t).on_click(cx.listener(|this, _, _, cx| this.spotify_cancel(cx)));
                let lead = vec![service_mark(&t, Service::Spotify).into_any_element(), crate::ui::spinner(&t, "spotify-connecting", IMPORT_SPINNER, t.t2())];
                SettingRow::led(&t, tr("Spotify account"), Some(tr("Finish signing in in your browser…").into()), false, lead, vec![cancel.into_any_element()])
            }
            SpotifySignIn::SignedIn => {
                let (name, picture) = lib.with_spotify(|s| s.account.as_ref().map(|a| (a.name.clone(), a.picture.clone()))).unwrap_or_else(|| (tr("Spotify account").to_string(), None));
                let mut lead = vec![service_mark(&t, Service::Spotify).into_any_element()];
                if let Some(url) = picture {
                    lead.push(self.remote_picture(&url, SERVICE_MARK, true, &layout));
                }
                let show = crate::view_album::text_button_on(&t, "spotify-show", None, tr("Show Playlists"), true, t.t1().into()).stop(&t).on_click(cx.listener(|this, _, _, cx| this.open_import(cx)));
                let disconnect = crate::view_album::text_button_on(&t, "spotify-disconnect", None, tr("Disconnect"), true, t.t1().into()).stop(&t).on_click(cx.listener(|this, _, _, cx| this.spotify_ask_disconnect(cx)));
                let busy = self.spotify_busy_until().map(busy_text);
                let hint = busy.clone().unwrap_or_else(|| tr("Connected. Used for your playlists, private ones too, Liked Songs and two-way sync.").to_string());
                SettingRow::led(&t, name, Some(hint.into()), busy.is_some(), lead, vec![show.into_any_element(), disconnect.into_any_element()]).terms(&[n_("Spotify account")])
            }
            SpotifySignIn::SignedOut | SpotifySignIn::Failed(_) => {
                let busy = self.spotify_busy_until().is_some();
                let connect = connect_button(&t, "spotify-connect", !busy).stop(&t).on_click(cx.listener(|this, _, _, cx| this.spotify_connect(cx)));
                let hint = problem.clone().unwrap_or_else(|| tr("Connect to import your playlists, private ones too, and Liked Songs, and to keep the ones you choose in sync both ways.").to_string());
                SettingRow::led(&t, tr("Spotify account"), Some(hint.into()), problem.is_some(), vec![service_mark(&t, Service::Spotify).into_any_element()], vec![connect.into_any_element()])
            }
        };
        let connected = self.spotify_connected();
        let on = lib.spotify_recommendations();
        let recommend = SettingRow::gated(&t, tr("Use for recommendations"), Some(tr(RECOMMEND_HINT).into()), needs(connected, tr("Connect Spotify first.")), |enabled| {
            switch(&t, "spotify-recommend", enabled && on, enabled, cx, move |this, cx| {
                if let Some(core) = this.core.as_ref() {
                    let _ = core.lib.set_spotify_recommendations(!on);
                }
                cx.notify();
            })
            .into_any_element()
        });
        settings_card(&t, &self.settings_words(), tr("Spotify"), vec![account, recommend])
    }

    pub fn spotify_ask_disconnect(&mut self, cx: &mut Context<Self>) {
        let two_way = self.source_watch.marks.values().filter(|m| **m == ImportMode::TwoWay).count();
        self.confirm = Some(crate::view_connect::Confirm::SpotifyDisconnect { two_way });
        cx.notify();
    }

    pub fn render_spotify_disconnect_confirm(&mut self, two_way: usize, cx: &mut Context<Self>) -> AnyElement {
        let t = self.theme;
        let body = if two_way > 0 {
            trn(
                "Your imported playlists stay. {count} two-way playlist stops syncing, and its songs that aren’t in the library are no longer shown.",
                "Your imported playlists stay. {count} two-way playlists stop syncing, and their songs that aren’t in the library are no longer shown.",
                two_way,
            )
        } else {
            tr("Your imported playlists stay.").to_string()
        };
        let cancel = dialog_button(&t, "confirm-cancel", DialogButton::Ghost, true).child(tr("Cancel")).stop_top(&t).on_click(cx.listener(|this, _, _, cx| {
            this.confirm = None;
            cx.notify();
        }));
        let go = dialog_button(&t, "confirm-action", DialogButton::Danger, true).child(tr("Disconnect")).stop_top(&t).on_click(cx.listener(|this, _, _, cx| {
            this.confirm = None;
            if let Some(core) = this.core.as_ref() {
                core.lib.sign_out_spotify();
            }
            this.refresh_import_marks();
            this.invalidate_page();
            this.show_toast(tr("Disconnected from Spotify"), cx);
        }));
        crate::ui::dialog_scrim(&t, "confirm-scrim")
            .on_mouse_down(MouseButton::Left, cx.listener(|this, _, _, cx| {
                this.confirm = None;
                cx.notify();
            }))
            .child(crate::ui::dialog_panel(&t, "confirm").child(crate::ui::dialog_title(&t, tr("Disconnect Spotify?"))).child(crate::ui::dialog_text(&t, body)).child(crate::ui::dialog_actions(&t).child(cancel).child(go)))
            .into_any_element()
    }


    pub fn render_spotify_offer(&mut self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let t = self.theme;
        let lib = self.core.as_ref()?.lib.clone();
        let line = div().flex().flex_row().items_center().gap(t.s(IMPORT_ROW_GAP)).pt(t.s(DIALOG_GAP)).border_t_1().border_color(t.line()).text_size(t.text(TEXT_SM)).text_color(t.t2());
        let row = match lib.spotify_sign_in_state() {
            SpotifySignIn::SignedIn => return None,
            SpotifySignIn::Waiting => line
                .child(crate::ui::spinner(&t, "spotify-offer-spin", IMPORT_SPINNER, t.t2()))
                .child(div().flex_1().min_w(px(0.0)).child(tr("Finish signing in in your browser…")))
                .child(crate::view_album::text_button_on(&t, "spotify-offer-cancel", None, tr("Cancel"), true, t.t1().into()).stop_top(&t).on_click(cx.listener(|this, _, _, cx| this.spotify_cancel(cx)))),
            _ => {
                let problem = self.spotify_problem();
                let busy = self.spotify_busy_until().is_some();
                line.child(div().flex_1().min_w(px(0.0)).when(problem.is_some(), |d| d.text_color(crate::theme::danger_ink())).child(problem.unwrap_or_else(|| tr("Connect Spotify to see your playlists.").to_string())))
                    .child(connect_button(&t, "spotify-offer-connect", !busy).stop_top(&t).on_click(cx.listener(|this, _, _, cx| this.spotify_connect(cx))))
            }
        };
        Some(row.into_any_element())
    }

    pub fn render_account_head(&mut self, sub: Option<String>, layout: &Layout) -> AnyElement {
        let t = self.theme;
        let (name, picture) = self.core.as_ref().and_then(|c| c.lib.with_spotify(|s| s.account.as_ref().map(|a| (a.name.clone(), a.picture.clone())))).unwrap_or_else(|| (tr("Spotify account").to_string(), None));
        let art = match picture {
            Some(url) => self.remote_picture(&url, INFO_ART, true, layout),
            None => div().size(t.s(INFO_ART)).rounded_full().bg(t.glass()).flex().items_center().justify_center().child(service_mark(&t, Service::Spotify)).into_any_element(),
        };
        crate::ui::sheet_head(&t, "import-account-title", art, INFO_ART, Some(service_mark(&t, Service::Spotify).into_any_element()), tr("Your Spotify"), name, sub.map(|s| div().child(s).into_any_element())).into_any_element()
    }


    pub fn spotify_missing_rows(&self, playlist_id: &str) -> Vec<(usize, navia_core::playlist_import::two_way::BaseEntry)> {
        let Some(lib) = self.core.as_ref().map(|c| c.lib.clone()) else { return Vec::new() };
        if !lib.two_way(playlist_id) {
            return Vec::new();
        }
        let mut before = 0;
        let mut out = Vec::new();
        for row in lib.two_way_rows(playlist_id) {
            match row {
                Row::Song(_) => before += 1,
                Row::Missing(entry) => out.push((before, entry)),
            }
        }
        out
    }

    pub fn spotify_missing_block(&self, playlist_id: &str, entry: navia_core::playlist_import::two_way::BaseEntry, index: usize, rule_above: bool, last: bool) -> Block {
        let id = playlist_id.to_string();
        Shell::plain_block(move |this, layout, _, cx| {
            let t = this.theme;
            let row = not_in_library_row(&entry.title, &entry.artists, &entry.album, entry.duration_ms.map_or(0, |ms| ms / 1000), rule_above, last);
            let (id, remote, title) = (id.clone(), entry.remote_id.clone().unwrap_or_default(), entry.title.clone());
            let more = crate::ui::icon_button_colored(&t, ("missing-more", index), tr("More"), "dots-three-bold", false, t.t1().into(), t.hover_ink()).w(t.s(ACTION_W)).stop(&t).on_click(cx.listener(move |this, event: &gpui::ClickEvent, _, cx| {
                let (id, remote, title) = (id.clone(), remote.clone(), title.clone());
                let rows = vec![MenuRow::item(tr("Remove from Spotify"), "minus-circle-regular", move |this, cx| this.spotify_remove_missing(&id, &remote, &title, cx))];
                this.open_toolbar_menu(rows, event, cx);
            }));
            this.render_unavailable_row(row, Some(more.into_any_element()), layout)
        })
    }

    pub fn spotify_remove_missing_script(&mut self, playlist_id: &str, remote_id: &str, title: &str, cx: &mut Context<Self>) {
        self.spotify_remove_missing(playlist_id, remote_id, title, cx);
    }

    fn spotify_remove_missing(&mut self, playlist_id: &str, remote_id: &str, title: &str, cx: &mut Context<Self>) {
        let Some(lib) = self.core.as_ref().map(|c| c.lib.clone()) else { return };
        if let Err(e) = lib.remove_missing(playlist_id, remote_id) {
            self.show_toast(e.to_string(), cx);
            return;
        }
        self.show_toast(trf("“{song}” will be removed from Spotify at the next sync", &[("song", title)]), cx);
        self.invalidate_page();
        cx.notify();
    }
}

pub fn not_in_library_row(title: &str, artists: &[String], album: &str, duration_s: u32, rule_above: bool, last: bool) -> crate::view_rows::UnavailableRow {
    crate::view_rows::UnavailableRow {
        title: title.to_string().into(),
        artist: artists.join(", ").into(),
        duration_s,
        rule_above,
        last,
        full: Some(crate::view_rows::UnavailableFull { album: album.to_string().into(), note: tr("Not in the library").into() }),
        ..Default::default()
    }
}

pub fn spotify_link(source_id: &str) -> String {
    if source_id == navia_core::playlist_import::spotify::LIKED_SONGS { "https://open.spotify.com/collection/tracks".into() } else { format!("https://open.spotify.com/playlist/{source_id}") }
}
