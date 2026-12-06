
use std::collections::{BTreeSet, HashMap, HashSet};

use gpui::prelude::*;
use gpui::{AnyElement, Context, FontWeight, MouseButton, ScrollHandle, SharedString, Window, div, px, relative};
use navia_core::playlist_import::sync::{Keep, SourceInfo, UpdateError, UpdateReport};
use navia_core::playlist_import::{Confidence, ImportError, Service, Shortfall, SourcePlaylist, SourceTrack, TrackMatch};

use crate::core_library::playlist_import::{BatchOutcome, ImportPhase};
use crate::focus::FocusStop;
use crate::i18n::{fmt_int, tr, trf, trn, trnf};
use crate::pages::Route;
use crate::shell::{Layout, Shell};
use crate::theme::size::*;
use crate::ui::{icon, still_song};
use crate::ui_controls::{DialogButton, SelectOption, TextTarget, checkbox, dialog_button, switch};
use crate::view_menu::{MenuRow, Submenu};

const SEARCH_FROM: usize = 10;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum ImportMode {
    Once,
    Sync,
    TwoWay,
}

impl ImportMode {
    pub const ALL: [ImportMode; 3] = [ImportMode::Once, ImportMode::Sync, ImportMode::TwoWay];

    pub fn label(self) -> &'static str {
        match self {
            ImportMode::Once => tr("Import once"),
            ImportMode::Sync => tr("Keep in sync"),
            ImportMode::TwoWay => tr("Two-way"),
        }
    }

    pub fn liked_label(self) -> &'static str {
        match self {
            ImportMode::Once => tr("Merge once"),
            ImportMode::Sync => tr("Keep in sync"),
            ImportMode::TwoWay => tr("Two-way"),
        }
    }

    fn key(self) -> &'static str {
        match self {
            ImportMode::Once => "once",
            ImportMode::Sync => "sync",
            ImportMode::TwoWay => "two-way",
        }
    }

    fn from_key(key: &str) -> Self {
        match key {
            "sync" => ImportMode::Sync,
            "two-way" => ImportMode::TwoWay,
            _ => ImportMode::Once,
        }
    }

    pub fn glyph(self, bold: bool) -> &'static str {
        match (self, bold) {
            (ImportMode::TwoWay, true) => "arrows-left-right-bold",
            (ImportMode::TwoWay, false) => "arrows-left-right-regular",
            (_, true) => "arrows-clockwise-bold",
            (_, false) => "arrows-clockwise-regular",
        }
    }

    pub fn keep(self) -> Keep {
        match self {
            ImportMode::Once => Keep::Once,
            ImportMode::Sync => Keep::Sync,
            ImportMode::TwoWay => Keep::TwoWay,
        }
    }
}

#[derive(Clone)]
pub struct BatchPick {
    pub id: String,
    pub name: String,
    pub picture: Option<String>,
    pub mode: ImportMode,
}

#[derive(Default)]
pub struct ImportDialog {
    pub link: String,
    pub error: Option<SharedString>,
    last_link: String,
    head: Option<SourcePlaylist>,
    pub name: String,
    pub description: String,
    pub public: bool,
    pub sync: bool,
    take_unsure: BTreeSet<usize>,
    unsure_open: bool,
    missing_open: bool,
    creating: Option<(String, usize)>,
    create_error: Option<SharedString>,
    scroll: ScrollHandle,
    pub find: String,
    chosen: HashSet<String>,
    modes: HashMap<String, ImportMode>,
    said: HashMap<String, String>,
    batch: Option<Vec<BatchPick>>,
    toasted: bool,
    account_asked: bool,
}

/// how often a running sync's count is read again.
const SYNC_POLL: std::time::Duration = std::time::Duration::from_millis(250);

#[derive(Default)]
pub struct SourceWatch {
    pub updates: HashMap<String, Option<String>>,
    pub update_all: Option<Vec<String>>,
    pub syncs: HashMap<String, Option<String>>,
    pub said: HashMap<String, String>,
    pub marks: HashMap<SharedString, ImportMode>,
    /// playlists (and `LIKED_KEY`) whose last sync the listener started failed, until the next one.
    pub failed: HashSet<String>,
    pub ticking: bool,
}

pub fn link_service(text: &str) -> Option<Service> {
    let t = text.trim().to_lowercase();
    if t.is_empty() || t.contains(' ') {
        return None;
    }
    if t.starts_with("spotify:") || t.contains("open.spotify.com/") || t.contains("spotify.link/") {
        return Some(Service::Spotify);
    }
    if t.contains("deezer.com/") || t.contains("deezer.page.link/") || t.starts_with("deezer:") || t.contains("link.deezer.com/") {
        return Some(Service::Deezer);
    }
    None
}

pub fn service_mark(t: &crate::theme::Theme, service: Service) -> gpui::Svg {
    match service {
        Service::Spotify => icon(t, "spotify_mark", SERVICE_MARK, gpui::rgb(crate::theme::SPOTIFY_FILL)),
        Service::Deezer => icon(t, "deezer_mark", SERVICE_MARK, gpui::rgb(crate::theme::MARK_DEEZER)),
    }
}

pub fn import_error_text(e: &ImportError) -> String {
    match e {
        ImportError::BadLink | ImportError::Profile { .. } => tr("This isn’t a link to a Deezer or Spotify playlist.").to_string(),
        ImportError::NotFound => tr("This playlist is private or no longer exists.").to_string(),
        ImportError::Unreadable(why) => trf("Couldn’t read this playlist: {reason}", &[("reason", why)]),
        other => other.to_string(),
    }
}

/// [`import_error_text`] for a playlist page, where a service that can't be reached is said in words.
pub fn page_error_text(e: &ImportError, service: Service) -> String {
    match e {
        ImportError::Connection(_) | ImportError::Deezer(_) => read_failed_text(service),
        e => import_error_text(e),
    }
}

pub fn read_failed_text(service: Service) -> String {
    trf("Couldn’t read this playlist on {service}. Try again later.", &[("service", service.name())])
}

pub fn found_text(found: usize, total: usize) -> String {
    if found == total {
        return trn("The song was found", "All {count} songs found", total);
    }
    if found == 0 {
        return trn("The song isn’t in the library", "None of the {count} songs are in the library", total);
    }
    trf("{found} of {total} songs found", &[("found", &fmt_int(found as i64)), ("total", &fmt_int(total as i64))])
}

pub fn update_text(result: &Result<UpdateReport, UpdateError>) -> String {
    match result {
        Ok(r) if r.added == 0 && r.not_in_library == 0 => tr("No new songs").to_string(),
        Ok(r) => {
            let songs = trn("{count} new song added", "{count} new songs added", r.added);
            if r.not_in_library > 0 { format!("{songs}, {}", trn("{count} not in the library", "{count} not in the library", r.not_in_library)) } else { songs }
        }
        Err(UpdateError::SignedOut) => crate::view_spotify_account::signed_out_text().to_string(),
        Err(e) => e.to_string(),
    }
}

fn import_sources(t: &crate::theme::Theme) -> gpui::Div {
    let source = |service: Service, text: &'static str| div().flex().flex_row().items_center().gap(t.s(SERVICE_MARK_GAP)).text_size(t.text(TEXT_SM)).text_color(t.t2()).child(service_mark(t, service)).child(text);
    div().flex().flex_row().flex_wrap().gap_x(t.s(SHEET_SECTION_GAP)).gap_y(t.s(SHEET_LABEL_GAP)).child(source(Service::Deezer, tr("Deezer playlists"))).child(source(Service::Spotify, tr("Spotify playlists")))
}

fn sync_hint(on: bool, service: &str) -> String {
    if on {
        trf("Adds songs that are new on {service} when you update. Songs you remove here aren’t added back.", &[("service", service)])
    } else {
        trf("Off: imports a copy once, with no link to {service}.", &[("service", service)])
    }
}

fn song_count(n: usize) -> String {
    trn("{count} Song", "{count} Songs", n)
}

impl Shell {
    pub fn import_playlists_row(&self) -> MenuRow {
        MenuRow::item(tr("Import Playlists\u{2026}"), "arrow-square-in-regular", |this, cx| this.open_import(cx))
    }

    pub fn open_import(&mut self, cx: &mut Context<Self>) {
        let Some(lib) = self.core.as_ref().map(|c| c.lib.clone()) else {
            self.show_toast(tr("Importing a playlist needs the server."), cx);
            return;
        };
        self.close_menu(cx);
        lib.cancel_playlist_import();
        self.import = Some(ImportDialog::default());
        self.focus_field(TextTarget::ImportLink, cx);
        cx.notify();
    }

    pub fn import_busy(&self) -> bool {
        let Some(d) = self.import.as_ref() else { return false };
        d.creating.is_some() || (d.batch.is_some() && self.core.as_ref().is_some_and(|c| !c.lib.with_sources(|s| s.batch.as_ref().is_none_or(|b| b.finished))))
    }

    pub fn close_import(&mut self, cx: &mut Context<Self>) -> bool {
        if self.import_busy() {
            return false;
        }
        let Some(dialog) = self.import.take() else { return false };
        if let Some(core) = self.core.as_ref() {
            core.lib.cancel_playlist_import();
            if dialog.batch.is_some() && core.lib.with_sources(|s| s.batch.as_ref().is_some_and(|b| b.finished)) {
                core.lib.clear_batch_import();
            }
        }
        if matches!(self.controls.text, Some(TextTarget::ImportLink | TextTarget::ImportName | TextTarget::ImportDescription | TextTarget::ImportFind)) {
            self.controls.text = None;
        }
        cx.notify();
        true
    }

    pub fn import_text(&self, target: &TextTarget) -> String {
        let Some(d) = self.import.as_ref() else { return String::new() };
        match target {
            TextTarget::ImportLink => d.link.clone(),
            TextTarget::ImportName => d.name.clone(),
            TextTarget::ImportDescription => d.description.clone(),
            TextTarget::ImportFind => d.find.clone(),
            _ => String::new(),
        }
    }

    pub fn set_import_text(&mut self, target: &TextTarget, value: String, cx: &mut Context<Self>) {
        let Some(d) = self.import.as_mut() else { return };
        let mut go = false;
        match target {
            TextTarget::ImportLink => {
                go = value.chars().count() > d.link.chars().count() + 1 && link_service(&value).is_some();
                d.link = value;
                d.error = None;
            }
            TextTarget::ImportName => {
                d.name = value;
                d.create_error = None;
            }
            TextTarget::ImportDescription => d.description = value,
            TextTarget::ImportFind => d.find = value,
            _ => {}
        }
        if go {
            self.import_go(cx);
        }
        cx.notify();
    }

    pub fn import_enter(&mut self, cx: &mut Context<Self>) {
        match self.controls.text {
            Some(TextTarget::ImportLink) => self.import_go(cx),
            Some(TextTarget::ImportName | TextTarget::ImportDescription) => self.import_create(cx),
            _ => {}
        }
    }

    pub fn import_go(&mut self, cx: &mut Context<Self>) {
        let Some(lib) = self.core.as_ref().map(|c| c.lib.clone()) else { return };
        let Some(d) = self.import.as_mut() else { return };
        let link = d.link.trim().to_string();
        if link.is_empty() || lib.with_playlist_import(|run| run.phase == ImportPhase::Reading).unwrap_or(false) {
            return;
        }
        d.error = None;
        d.head = None;
        d.last_link = link.clone();
        d.take_unsure.clear();
        lib.start_playlist_import(link);
        cx.notify();
    }

    fn import_retry(&mut self, cx: &mut Context<Self>) {
        let Some(lib) = self.core.as_ref().map(|c| c.lib.clone()) else { return };
        let Some(d) = self.import.as_mut() else { return };
        if d.last_link.is_empty() {
            return;
        }
        d.take_unsure.clear();
        lib.start_playlist_import(d.last_link.clone());
        cx.notify();
    }

    fn import_counts(&self) -> (usize, bool) {
        let Some(d) = self.import.as_ref() else { return (0, false) };
        let Some(lib) = self.core.as_ref().map(|c| c.lib.clone()) else { return (0, false) };
        lib.with_playlist_import(|run| {
            let found = run.matches.iter().flatten().filter(|m| matches!(m.confidence(), Some(Confidence::Exact | Confidence::Likely))).count();
            let unsure = d.take_unsure.iter().filter(|i| run.matches.get(**i).and_then(|m| m.as_ref()).and_then(|m| m.confidence()) == Some(Confidence::Unsure)).count();
            let count = found + unsure;
            (count, run.phase == ImportPhase::Review && count > 0 && !d.name.trim().is_empty() && d.creating.is_none())
        })
        .unwrap_or((0, false))
    }

    pub fn import_create(&mut self, cx: &mut Context<Self>) {
        let (count, can) = self.import_counts();
        let Some(lib) = self.core.as_ref().map(|c| c.lib.clone()) else { return };
        let Some(d) = self.import.as_mut() else { return };
        if !can {
            return;
        }
        let name = d.name.trim().to_string();
        d.creating = Some((name.clone(), count));
        d.create_error = None;
        lib.create_imported_playlist(name, d.description.trim().to_string(), d.public, d.take_unsure.iter().copied().collect(), d.sync, None);
        cx.notify();
    }

    pub fn import_created(&mut self, id: &str, cx: &mut Context<Self>) -> bool {
        let Some((name, count)) = self.import.as_ref().and_then(|d| d.creating.clone()) else { return false };
        self.import = None;
        self.controls.text = None;
        if let Some(library) = self.library.clone() {
            self.playlists = library.playlists();
            self.refresh_sidebar_order();
            self.load_catalog(&library);
        }
        self.refresh_import_marks();
        self.show_toast(trnf("Created {name} with {count} song", "Created {name} with {count} songs", count, &[("name", &name)]), cx);
        if !id.is_empty() {
            self.navigate(Route::Playlist(id.to_string().into()), cx);
        }
        cx.notify();
        true
    }

    pub fn import_create_failed(&mut self, message: &str, cx: &mut Context<Self>) -> bool {
        let Some(d) = self.import.as_mut().filter(|d| d.creating.is_some()) else { return false };
        d.creating = None;
        d.create_error = Some(message.to_string().into());
        cx.notify();
        true
    }

    pub fn refresh_import_marks(&mut self) {
        let Some(lib) = self.core.as_ref().map(|c| c.lib.clone()) else { return };
        let marks = navia_core::playlist_import::sync::imported(&lib.db)
            .into_iter()
            .map(|info| {
                let mode = if lib.two_way(&info.playlist_id) {
                    ImportMode::TwoWay
                } else if info.sync {
                    ImportMode::Sync
                } else {
                    ImportMode::Once
                };
                (SharedString::from(info.playlist_id), mode)
            })
            .collect();
        self.source_watch.marks = marks;
    }

    pub fn import_mode(&self, playlist_id: &str) -> Option<ImportMode> {
        self.source_watch.marks.get(playlist_id).copied()
    }

    pub fn start_imports(&mut self) {
        self.refresh_import_marks();
    }

    pub fn import_results(&mut self, cx: &mut Context<Self>) {
        let Some(lib) = self.core.as_ref().map(|c| c.lib.clone()) else { return };
        self.refresh_import_marks();
        if lib.with_sources(|s| s.batch.is_some())
            && let Some(library) = self.library.clone()
        {
            self.playlists = library.playlists();
            self.refresh_sidebar_order();
            self.load_catalog(&library);
        }
        let (updating, results): (HashSet<String>, HashMap<String, String>) = lib.with_sources(|s| (s.updating.clone(), s.updates.iter().map(|(id, r)| (id.clone(), update_text(r))).collect()));
        let done: Vec<(String, Option<String>)> = self.source_watch.updates.iter().filter(|(id, _)| !updating.contains(*id) && results.contains_key(*id)).map(|(id, key)| (id.clone(), key.clone())).collect();
        let failed: HashSet<String> = lib.with_sources(|s| s.updates.iter().filter(|(_, r)| r.is_err()).map(|(id, _)| id.clone()).collect());
        for (id, key) in done {
            self.source_watch.updates.remove(&id);
            if failed.contains(&id) {
                self.source_watch.failed.insert(id.clone());
            }
            if self.source_watch.update_all.is_some() {
                continue;
            }
            let text = results[&id].clone();
            self.tell(key, text, cx);
        }
        if let Some(all) = self.source_watch.update_all.clone()
            && all.iter().all(|id| !updating.contains(id))
        {
            self.source_watch.update_all = None;
            let added: usize = lib.with_sources(|s| all.iter().filter_map(|id| s.updates.get(id)).filter_map(|r| r.as_ref().ok()).map(|r| r.added).sum());
            let text = format!("{}: {}", trn("Updated {count} playlist", "Updated {count} playlists", all.len()), if added == 0 { tr("No new songs").to_string() } else { trn("{count} new song added", "{count} new songs added", added) });
            self.source_watch.said.insert(String::new(), text);
        }
        self.spotify_results(cx);
    }

    pub fn tell(&mut self, key: Option<String>, text: String, cx: &mut Context<Self>) {
        match key {
            Some(key) => {
                if let Some(d) = self.import.as_mut() {
                    d.said.insert(key.clone(), text.clone());
                }
                self.source_watch.said.insert(key, text);
            }
            None => self.show_toast(text, cx),
        }
    }

    pub fn update_source(&mut self, playlist_id: String, key: Option<String>, cx: &mut Context<Self>) {
        let Some(lib) = self.core.as_ref().map(|c| c.lib.clone()) else { return };
        self.source_watch.failed.remove(&playlist_id);
        self.source_watch.updates.insert(playlist_id.clone(), key);
        lib.update_from_source(playlist_id);
        self.tick_sync_lines(cx);
        cx.notify();
    }

    pub fn sync_running(&self, key: &str) -> bool {
        let Some(lib) = self.core.as_ref().map(|c| &c.lib) else { return false };
        self.source_watch.syncs.contains_key(key) || self.source_watch.updates.contains_key(key) || lib.two_way_busy(key)
    }

    /// why a sync's menu rows are off while it runs.
    pub fn sync_held(&self, key: &str, service: &str) -> Option<SharedString> {
        self.sync_running(key).then(|| trf("Syncing with {service}…", &[("service", service)]).into())
    }

    pub fn sync_count_line(&self, key: &str, service: &str, text: String) -> AnyElement {
        let t = self.theme;
        if self.sync_running(key) {
            let words = match navia_core::playlist_import::progress::of(key).filter(|c| c.of > 0) {
                Some(c) => trf("Syncing with {service}… {progress}", &[("service", service), ("progress", &trf("{have} of {total}", &[("have", &fmt_int(c.done as i64)), ("total", &fmt_int(c.of as i64))]))]),
                None => trf("Syncing with {service}…", &[("service", service)]),
            };
            return div().flex().flex_row().items_center().gap(t.s(IMPORT_STATUS_GAP)).child(crate::ui::spinner(&t, "sync-count-spin", IMPORT_SPINNER, t.t1())).child(words).into_any_element();
        }
        if self.source_watch.failed.contains(key) {
            return div()
                .flex()
                .flex_row()
                .items_center()
                .gap(t.s(IMPORT_STATUS_GAP))
                .child(icon(&t, "warning-circle-fill", IMPORT_STATUS_ICON, crate::theme::danger_ink()))
                .child(trf("Couldn’t sync with {service}. Try again.", &[("service", service)]))
                .into_any_element();
        }
        div().child(text).into_any_element()
    }

    pub fn tick_sync_lines(&mut self, cx: &mut Context<Self>) {
        if self.source_watch.ticking {
            return;
        }
        self.source_watch.ticking = true;
        cx.spawn(async move |this, cx| loop {
            cx.background_executor().timer(SYNC_POLL).await;
            let going = this.update(cx, |shell, cx| {
                let going = !shell.source_watch.syncs.is_empty() || !shell.source_watch.updates.is_empty() || shell.sync_running(crate::core_library::spotify_connect::LIKED_KEY);
                shell.source_watch.ticking = going;
                cx.notify();
                going
            });
            if !matches!(going, Ok(true)) {
                return;
            }
        })
        .detach();
    }

    fn update_all_sources(&mut self, cx: &mut Context<Self>) {
        let Some(lib) = self.core.as_ref().map(|c| c.lib.clone()) else { return };
        let ids: Vec<String> = lib.synced_playlists().into_iter().map(|i| i.playlist_id).collect();
        for id in &ids {
            self.source_watch.failed.remove(id);
            self.source_watch.updates.insert(id.clone(), Some(String::new()));
        }
        self.source_watch.update_all = Some(ids);
        self.source_watch.said.remove("");
        lib.update_all_from_sources();
        cx.notify();
    }

    pub fn set_import_mode(&mut self, playlist_id: String, name: String, service: Service, mode: ImportMode, cx: &mut Context<Self>) {
        let Some(lib) = self.core.as_ref().map(|c| c.lib.clone()) else { return };
        match mode {
            ImportMode::Once => {
                self.source_watch.failed.remove(&playlist_id);
                lib.set_syncing(&playlist_id, false);
            }
            ImportMode::Sync => {
                if lib.two_way(&playlist_id) {
                    let _ = lib.set_two_way(&playlist_id, false);
                }
                lib.set_syncing(&playlist_id, true);
            }
            ImportMode::TwoWay => {
                lib.set_syncing(&playlist_id, true);
                let _ = lib.set_two_way(&playlist_id, true);
                self.spotify_sync_now(playlist_id.clone(), None, cx);
            }
        }
        self.refresh_import_marks();
        self.invalidate_page();
        let service = service.name();
        match mode {
            ImportMode::Once => self.show_toast(trf("{name} won’t sync with {service} anymore", &[("name", &name), ("service", service)]), cx),
            ImportMode::Sync => self.show_toast(trf("{name} gets new songs from {service}", &[("name", &name), ("service", service)]), cx),
            ImportMode::TwoWay => {}
        }
        cx.notify();
    }

    pub fn source_sync_rows(&mut self, playlist_id: &str, name: &str, key: Option<String>) -> Vec<MenuRow> {
        let Some(lib) = self.core.as_ref().map(|c| c.lib.clone()) else { return Vec::new() };
        let Some(source) = lib.playlist_source(playlist_id) else { return Vec::new() };
        let spotify = source.service == Service::Spotify;
        if spotify && source.source_id == navia_core::playlist_import::spotify::LIKED_SONGS {
            return vec![self.spotify_open_row(&source.source_id)];
        }
        let two_way = spotify && lib.two_way(playlist_id);
        let mode = if two_way { ImportMode::TwoWay } else if source.sync { ImportMode::Sync } else { ImportMode::Once };
        let service = source.service;
        let held = self.sync_held(playlist_id, service.name());
        let mut rows = Vec::new();
        let (id, name) = (playlist_id.to_string(), name.to_string());
        if two_way {
            rows.push(self.spotify_sync_row(&id, key.clone()));
        } else if source.sync {
            let label = trf("Update from {service}", &[("service", service.name())]);
            if let Some(why) = held.clone() {
                rows.push(MenuRow::held(label, Some(ImportMode::Sync.glyph(false)), None, why));
            } else if lib.with_sources(|s| s.updating.contains(&id)) {
                rows.push(MenuRow::plain_off(label));
            } else {
                let (id, key) = (id.clone(), key.clone());
                rows.push(MenuRow::item(label, ImportMode::Sync.glyph(false), move |this, cx| this.update_source(id.clone(), key.clone(), cx)));
            }
        }
        let modes: Vec<ImportMode> = if two_way || self.spotify_can_two_way(&source) { ImportMode::ALL.to_vec() } else { vec![ImportMode::Once, ImportMode::Sync] };
        let choices = modes
            .into_iter()
            .map(|next| {
                if let Some(why) = held.clone() {
                    return MenuRow::held(next.label(), None, Some(next == mode), why);
                }
                let (id, name) = (id.clone(), name.clone());
                MenuRow::check(next.label(), next == mode, move |this, cx| {
                    if next != mode {
                        this.set_import_mode(id.clone(), name.clone(), service, next, cx);
                    }
                })
            })
            .collect();
        rows.push(MenuRow::submenu(trf("Sync with {service}", &[("service", service.name())]), mode.glyph(false), Submenu { lead: Vec::new(), items: choices, find: None, empty: None }));
        if source.sync {
            let (id, name) = (id.clone(), name.clone());
            rows.push(match held {
                Some(why) => MenuRow::held(tr("Stop Syncing"), None, None, why),
                None => MenuRow::plain(tr("Stop Syncing"), move |this, cx| this.set_import_mode(id.clone(), name.clone(), service, ImportMode::Once, cx)),
            });
        }
        if spotify {
            rows.push(self.spotify_open_row(&source.source_id));
        }
        rows
    }

    pub fn playlist_source_rows(&mut self, playlist_id: &str, name: &str, owned: bool) -> Vec<MenuRow> {
        if !owned {
            return Vec::new();
        }
        let mut rows = self.source_sync_rows(playlist_id, name, None);
        if !rows.is_empty() {
            rows.push(MenuRow::Divider);
        }
        rows
    }

    pub fn render_import_source_line(&mut self, playlist_id: &str, layout: &Layout) -> Option<AnyElement> {
        let lib = self.core.as_ref()?.lib.clone();
        let source = lib.playlist_source(playlist_id)?;
        let two_way = source.service == Service::Spotify && lib.two_way(playlist_id);
        if source.service == Service::Spotify {
            self.spotify_load_editable();
        }
        let badge = source.sync.then_some(if two_way { ImportMode::TwoWay } else { ImportMode::Sync });
        let line = self.source_line(source.service, two_way, &source.owner_name, source.owner_picture.as_deref(), badge, layout);
        if source.service == Service::Spotify {
            let link = crate::view_spotify_account::spotify_link(&source.source_id);
            return Some(line.id("import-source-line").cursor_pointer().on_click(move |_, _, cx| cx.open_url(&link)).into_any_element());
        }
        Some(line.into_any_element())
    }

    pub fn source_line(&mut self, service: Service, two_way: bool, owner_name: &str, owner_picture: Option<&str>, badge: Option<ImportMode>, layout: &Layout) -> gpui::Div {
        let t = self.theme;
        let name = service.name();
        let text = if two_way { trf("Two-way with {service}", &[("service", name)]) } else { trf("From {service}", &[("service", name)]) };
        let mut line = div().flex().flex_row().flex_wrap().items_center().gap(t.s(IMPORT_STATUS_GAP)).text_size(t.text(TEXT_SM)).text_color(t.t2()).child(service_mark(&t, service)).child(text);
        if !owner_name.is_empty() {
            let picture = owner_picture.map(|url| self.remote_picture(url, SERVICE_MARK, true, layout));
            line = line.child("·").child(div().flex().flex_row().items_center().gap(t.s(IMPORT_STATUS_GAP)).min_w(px(0.0)).children(picture).child(div().truncate().text_color(t.t1()).child(owner_name.to_string())));
        }
        if let Some(mode) = badge {
            line = line.child(sync_badge(&t, mode));
        }
        line
    }

    pub fn remote_picture(&mut self, url: &str, size: f32, round: bool, layout: &Layout) -> AnyElement {
        let t = self.theme;
        let device = (f32::from(t.s(size)) * layout.scale).round() as u32;
        let key = SharedString::from(format!("{}{url}", crate::art::AVATAR_PREFIX));
        let shape = |d: gpui::Div| if round { d.rounded_full() } else { d.rounded(t.s(R_SM)) };
        let placeholder = || shape(div().size(t.s(size)).flex_none().bg(t.panel_2()));
        match self.thumb_faded(&key, device) {
            Some((image, fade)) => {
                let img = crate::ui::image(image).size(t.s(size)).flex_none();
                let img = if round { img.rounded_full() } else { img.rounded(t.s(R_SM)) };
                crate::ui::fade_in(img, placeholder(), fade)
            }
            None => placeholder().into_any_element(),
        }
    }


    pub fn render_import(&mut self, layout: &Layout, window: &mut Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        self.import.as_ref()?;
        let lib = self.core.as_ref()?.lib.clone();
        let (phase, playlist) = lib.with_playlist_import(|run| (Some(run.phase.clone()), run.playlist.clone())).unwrap_or((None, None));
        let d = self.import.as_mut()?;
        if let Some(p) = playlist.as_ref()
            && d.head.as_ref().is_none_or(|h| h.id != p.id || h.service != p.service)
        {
            d.name = p.title.clone();
            d.description = p.description.clone();
            d.head = Some(p.clone());
            d.unsure_open = false;
            d.missing_open = false;
            if self.controls.text == Some(TextTarget::ImportLink) {
                self.controls.text = None;
            }
        } else if let Some(p) = playlist {
            d.head = Some(p);
        }
        if self.spotify_connected() && self.import.as_ref().is_some_and(|d| !d.account_asked) {
            self.spotify_open_account();
            if let Some(d) = self.import.as_mut() {
                d.account_asked = true;
            }
        }
        let d = self.import.as_ref()?;
        let sheet = d.head.is_some();
        let body = if d.batch.is_some() {
            self.render_import_batch(layout, window, cx)
        } else if sheet {
            self.render_import_sheet(phase, layout, window, cx)
        } else if self.spotify_connected() {
            self.render_account_picker(phase, layout, window, cx)
        } else {
            self.render_import_link(phase, cx)
        };
        let t = self.theme;
        let busy = self.import_busy();
        Some(
            crate::ui::dialog_scrim(&t, "import-scrim")
                .on_mouse_down(MouseButton::Left, cx.listener(move |this, _, _, cx| {
                    if !busy {
                        this.close_import(cx);
                    }
                }))
                .child(body)
                .into_any_element(),
        )
    }

    fn import_field(&mut self, target: TextTarget, id: &'static str, value: &str, placeholder: &'static str, glyph: Option<AnyElement>, invalid: bool, cx: &mut Context<Self>) -> AnyElement {
        let t = self.theme;
        let line = self.field_line(&target, value, placeholder, &format!("{id}-text"), t.text(TEXT_MD));
        let focused = self.focused_target() == Some(target.clone());
        let field = crate::ui::dialog_field_led(&t, id, focused, glyph, line);
        let field = if invalid { field.shadow(crate::ui_controls::with_invalid_ring(crate::ui::glass_edge())) } else { field };
        field.on_click(cx.listener(move |this, _, _, cx| this.focus_field(target.clone(), cx))).into_any_element()
    }

    fn link_glyph(&self, link: &str) -> AnyElement {
        let t = self.theme;
        match link_service(link) {
            Some(service) => service_mark(&t, service).into_any_element(),
            None => icon(&t, "link-simple-regular", 16.0, t.t2()).into_any_element(),
        }
    }

    fn render_import_link(&mut self, phase: Option<ImportPhase>, cx: &mut Context<Self>) -> AnyElement {
        let t = self.theme;
        let reading = phase == Some(ImportPhase::Reading);
        let failed = match phase {
            Some(ImportPhase::Failed(e)) => Some(import_error_text(&e)),
            _ => None,
        };
        let d = self.import.as_ref().map(|d| (d.link.clone(), d.error.clone())).unwrap_or_default();
        let (link, error) = (d.0, d.1.map(|e| e.to_string()).or(failed));
        let glyph = self.link_glyph(&link);
        let field = self.import_field(TextTarget::ImportLink, "import-link", &link, tr("Paste a playlist link"), Some(glyph), error.is_some(), cx);
        let under: AnyElement = match error {
            Some(e) => crate::ui::dialog_note_error(&t, e).into_any_element(),
            None => import_sources(&t).into_any_element(),
        };
        let offer = self.render_spotify_offer(cx);
        let can = !reading && !link.trim().is_empty();
        let cancel = dialog_button(&t, "import-cancel", DialogButton::Ghost, true).child(tr("Cancel")).stop_top(&t).on_click(cx.listener(|this, _, _, cx| {
            this.close_import(cx);
        }));
        let go = dialog_button(&t, "import-go", DialogButton::Primary, can)
            .when(reading, |d| d.child(crate::ui::spinner(&t, "import-go-spin", IMPORT_SPINNER, t.t2())))
            .child(tr("Import"))
            .stop_top(&t)
            .on_click(cx.listener(|this, _, _, cx| this.import_go(cx)));
        crate::ui::dialog_panel(&t, "import")
            .child(crate::ui::dialog_title(&t, tr("Import Playlists")))
            .child(crate::ui::dialog_block(&t, tr("Link"), field))
            .child(under)
            .children(offer)
            .child(crate::ui::dialog_actions(&t).child(cancel).child(go))
            .into_any_element()
    }

    fn import_head(&mut self, p: &SourcePlaylist, layout: &Layout) -> AnyElement {
        let t = self.theme;
        let art = match p.picture.as_deref() {
            Some(url) => self.remote_picture(url, INFO_ART, false, layout),
            None => crate::ui::missing_art(&t).size(t.s(INFO_ART)).into_any_element(),
        };
        let art = div().size(t.s(INFO_ART)).rounded(t.s(R_MD)).overflow_hidden().child(art).into_any_element();
        let count = song_count(p.total as usize);
        let sub = if p.creator.is_empty() { count } else { format!("{} • {count}", trf("By {name}", &[("name", &p.creator)])) };
        crate::ui::sheet_head(&t, "import-title", art, INFO_ART, Some(service_mark(&t, p.service).into_any_element()), trf("{service} Playlist", &[("service", p.service.name())]), p.title.clone(), Some(div().child(sub).into_any_element())).into_any_element()
    }

    fn still_library_song(&mut self, rowid: u32, end: Option<AnyElement>, layout: &Layout) -> Option<AnyElement> {
        let t = self.theme;
        let song = self.song_at(rowid)?;
        let px = (f32::from(t.s(THUMB)) * layout.scale).round() as u32;
        let art = crate::view_rows::row_thumb(&t, self.thumb_faded(&song.album_id, px));
        let sub = if song.album.is_empty() { song.artist.to_string() } else { format!("{} • {}", song.artist, song.album) };
        Some(still_song(&t, art, song.title.clone(), sub, Some(song.duration_s), false, end).into_any_element())
    }

    fn still_source_song(&self, track: &SourceTrack) -> AnyElement {
        let t = self.theme;
        let artists = track.artists.join(", ");
        let sub = if track.album.is_empty() { artists } else { format!("{artists} • {}", track.album) };
        still_song(&t, crate::ui::missing_art(&t).into_any_element(), track.title.clone(), sub, track.duration_s, true, None).into_any_element()
    }

    fn render_import_sheet(&mut self, phase: Option<ImportPhase>, layout: &Layout, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let t = self.theme;
        let lib = self.core.as_ref().map(|c| c.lib.clone()).expect("a core while importing");
        let Some(head) = self.import.as_ref().and_then(|d| d.head.clone()) else { return div().into_any_element() };
        let matches: Vec<Option<TrackMatch>> = lib.with_playlist_import(|run| run.matches.clone()).unwrap_or_default();
        let tracks = lib.with_playlist_import(|run| run.playlist.as_ref().map(|p| p.tracks.clone())).flatten().unwrap_or_else(|| head.tracks.clone());
        let matched = phase == Some(ImportPhase::Review) || phase == Some(ImportPhase::Creating);
        let reading = phase == Some(ImportPhase::Reading);
        let problem = match &phase {
            Some(ImportPhase::Failed(e)) => Some(import_error_text(e)),
            _ => None,
        };
        let level = |i: usize| matches.get(i).and_then(|m| m.as_ref()).and_then(|m| m.found.as_ref().map(|c| (c.rowid, c.confidence)));
        let found: Vec<u32> = (0..tracks.len()).filter_map(|i| level(i).filter(|(_, c)| *c != Confidence::Unsure).map(|(r, _)| r)).collect();
        let unsure: Vec<(usize, u32)> = (0..tracks.len()).filter_map(|i| level(i).filter(|(_, c)| *c == Confidence::Unsure).map(|(r, _)| (i, r))).collect();
        let missing: Vec<usize> = (0..tracks.len()).filter(|i| matches.get(*i).is_some_and(|m| m.as_ref().is_some_and(|m| m.found.is_none()))).collect();
        let can_make = !found.is_empty() || !unsure.is_empty();
        let (_, can_create) = self.import_counts();
        let d = self.import.as_ref().expect("the dialog");
        let (name, description, public, sync, creating, create_error) = (d.name.clone(), d.description.clone(), d.public, d.sync, d.creating.is_some(), d.create_error.clone());
        let (take, unsure_open, missing_open, scroll) = (d.take_unsure.clone(), d.unsure_open, d.missing_open, d.scroll.clone());
        let head_el = self.import_head(&head, layout);
        let mut body = div().flex().flex_col();
        if matched && can_make {
            let name_field = self.import_field(TextTarget::ImportName, "import-name", &name, tr("Playlist Name"), None, false, cx);
            let description_field = self.import_field(TextTarget::ImportDescription, "import-description", &description, tr("Optional"), None, false, cx);
            let taken = !name.trim().is_empty() && navia_core::playlist_import::name_taken(&lib.db, name.trim());
            let public_switch = switch(&t, "import-public", public, true, cx, |this, cx| {
                if let Some(d) = this.import.as_mut() {
                    d.public = !d.public;
                    cx.notify();
                }
            });
            let sync_switch = switch(&t, "import-sync", sync, true, cx, |this, cx| {
                if let Some(d) = this.import.as_mut() {
                    d.sync = !d.sync;
                    cx.notify();
                }
            });
            let form = div()
                .flex()
                .flex_col()
                .gap(t.s(DIALOG_GAP))
                .mb(t.s(SHEET_SECTION_GAP))
                .child(crate::ui::dialog_block(&t, tr("Name"), name_field))
                .when(taken, |d| d.child(crate::ui::dialog_note(&t, tr("You already have a playlist with this name."))))
                .child(crate::ui::dialog_block(&t, tr("Description"), description_field))
                .child(crate::ui::dialog_switch(&t, tr("Public"), tr("Other people on this server can see it."), public_switch))
                .child(crate::ui::dialog_switch(&t, tr("Keep in sync"), sync_hint(sync, head.service.name()), sync_switch))
                .children(create_error.map(|e| crate::ui::error_text(&t, e)));
            body = body.child(form);
        }
        let status_text = if matched {
            found_text(found.len(), tracks.len())
        } else if reading {
            tr("Reading…").to_string()
        } else if let Some(ImportPhase::LookingUp(done, of)) = phase.clone() {
            trf("Looking up {done} of {total} songs on Deezer…", &[("done", &fmt_int(done as i64)), ("total", &fmt_int(of as i64))])
        } else {
            let checked = matches.iter().filter(|m| m.is_some()).count();
            trf("Matching {checked} of {total}…", &[("checked", &fmt_int(checked as i64)), ("total", &fmt_int(tracks.len() as i64))])
        };
        let status = div()
            .flex()
            .flex_row()
            .items_center()
            .gap(t.s(IMPORT_STATUS_GAP))
            .mb(t.s(SHEET_LABEL_GAP))
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(t.t1())
            .when(!matched && problem.is_none(), |d| d.child(crate::ui::spinner(&t, "import-status-spin", IMPORT_SPINNER, t.t2())))
            .child(status_text);
        body = body.child(status);
        if matched && (head.total as usize) > tracks.len() {
            let limited = matches!(head.shortfall, Some(Shortfall::Limited { .. }));
            let vars = [("read", fmt_int(tracks.len() as i64)), ("total", fmt_int(head.total as i64)), ("service", head.service.name().to_string())];
            let vars: Vec<(&str, &str)> = vars.iter().map(|(k, v)| (*k, v.as_str())).collect();
            let text = if limited { trf("Read {read} of {total} (Spotify is limiting reads right now; try again later)", &vars) } else { trf("Read {read} of {total} ({service} didn’t send the rest)", &vars) };
            let retry = crate::view_album::text_button_on(&t, "import-retry", Some("arrows-clockwise-regular"), tr("Retry"), !reading, t.t1().into()).stop_top(&t).on_click(cx.listener(|this, _, _, cx| this.import_retry(cx)));
            body = body.child(div().flex().flex_row().items_center().gap(t.s(IMPORT_ROW_GAP)).mb(t.s(SHEET_LABEL_GAP)).child(div().flex_1().min_w(px(0.0)).text_size(t.text(TEXT_SM)).text_color(t.t3()).child(text)).child(retry));
        }
        if let Some(p) = problem {
            body = body.child(crate::ui::error_text(&t, p).mb(t.s(SHEET_LABEL_GAP)));
        }
        if !matched {
            for (i, track) in tracks.iter().enumerate() {
                match matches.get(i).and_then(|m| m.as_ref()) {
                    Some(m) => match m.found.as_ref() {
                        Some(c) => body = body.children(self.still_library_song(c.rowid, None, layout)),
                        None => body = body.child(self.still_source_song(track)),
                    },
                    None => {}
                }
            }
        } else {
            let mut lists = div().flex().flex_col().gap(t.s(DIALOG_GAP));
            let mut rows = div().flex().flex_col();
            for rowid in &found {
                rows = rows.children(self.still_library_song(*rowid, None, layout));
            }
            if !found.is_empty() {
                lists = lists.child(rows);
            }
            if !unsure.is_empty() {
                let fold = crate::ui::dialog_disclosure(&t, "import-unsure", trn("{count} unsure match", "{count} unsure matches", unsure.len()), unsure_open).stop_top(&t).on_click(cx.listener(|this, _, _, cx| {
                    if let Some(d) = this.import.as_mut() {
                        d.unsure_open = !d.unsure_open;
                        cx.notify();
                    }
                }));
                let mut part = div().flex().flex_col().gap(t.s(SHEET_LABEL_GAP)).child(fold);
                if unsure_open {
                    part = part.child(crate::ui::dialog_note(&t, tr("These might be other versions. Tick the ones to add.")));
                    let mut rows = div().flex().flex_col();
                    for (index, rowid) in &unsure {
                        let index = *index;
                        let on = take.contains(&index);
                        let tick = checkbox(&t, ("import-take", index), on, false, true).stop_top(&t).on_click(cx.listener(move |this, _, _, cx| {
                            if let Some(d) = this.import.as_mut() {
                                if !d.take_unsure.remove(&index) {
                                    d.take_unsure.insert(index);
                                }
                                cx.notify();
                            }
                        }));
                        rows = rows.children(self.still_library_song(*rowid, Some(tick.into_any_element()), layout));
                    }
                    part = part.child(rows);
                }
                lists = lists.child(part);
            }
            if !missing.is_empty() {
                let gone: Vec<AnyElement> = missing.iter().filter_map(|i| tracks.get(*i)).map(|track| self.still_source_song(track)).collect();
                if found.is_empty() && unsure.is_empty() {
                    lists = lists.child(div().flex().flex_col().children(gone));
                } else {
                    let fold = crate::ui::dialog_disclosure(&t, "import-missing", trn("{count} not in the library", "{count} not in the library", missing.len()), missing_open).stop_top(&t).on_click(cx.listener(|this, _, _, cx| {
                        if let Some(d) = this.import.as_mut() {
                            d.missing_open = !d.missing_open;
                            cx.notify();
                        }
                    }));
                    lists = lists.child(div().flex().flex_col().gap(t.s(SHEET_LABEL_GAP)).child(fold).when(missing_open, |d| d.child(div().flex().flex_col().children(gone))));
                }
            }
            body = body.child(lists);
        }
        let body = div().id("import-body").flex_1().min_h(px(0.0)).mx(-t.s(DIALOG_PAD)).px(t.s(DIALOG_PAD)).pb(t.s(DIALOG_GAP)).overflow_y_scroll().track_scroll(&scroll).child(body);
        let mut actions = crate::ui::dialog_sheet_actions(&t);
        if matched && !can_make {
            actions = actions.child(dialog_button(&t, "import-close", DialogButton::Primary, true).child(tr("Close")).stop_top(&t).on_click(cx.listener(|this, _, _, cx| {
                this.close_import(cx);
            })));
        } else {
            actions = actions
                .child(dialog_button(&t, "import-cancel", DialogButton::Ghost, !creating).child(tr("Cancel")).stop_top(&t).on_click(cx.listener(|this, _, _, cx| {
                    this.close_import(cx);
                })))
                .child(
                    dialog_button(&t, "import-create", DialogButton::Primary, can_create)
                        .child(if creating { tr("Creating\u{2026}") } else { tr("Create Playlist") })
                        .when(matched && name.trim().is_empty(), |d| d.tooltip(crate::ui::tip(&t, tr("Add a name to create"))))
                        .stop_top(&t)
                        .on_click(cx.listener(|this, _, _, cx| this.import_create(cx))),
                );
        }
        crate::ui::dialog_sheet(&t, "import-sheet", window.viewport_size().height).child(head_el).child(body).child(actions).into_any_element()
    }


    fn render_account_picker(&mut self, phase: Option<ImportPhase>, layout: &Layout, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let t = self.theme;
        let lib = self.core.as_ref().map(|c| c.lib.clone()).expect("a core while importing");
        let lists = self.spotify_playlists();
        let problem = self.spotify_library_problem();
        let reading = phase == Some(ImportPhase::Reading);
        let failed = match phase {
            Some(ImportPhase::Failed(e)) => Some(import_error_text(&e)),
            _ => None,
        };
        let d = self.import.as_ref().expect("the dialog");
        let (link, link_error, find, chosen, modes, said, scroll) = (d.link.clone(), d.error.clone().map(|e| e.to_string()).or(failed), d.find.clone(), d.chosen.clone(), d.modes.clone(), d.said.clone(), d.scroll.clone());
        let needle = find.trim().to_lowercase();
        let shown: Vec<crate::view_spotify_account::AccountPlaylist> = lists.clone().unwrap_or_default().into_iter().filter(|p| needle.is_empty() || p.name.to_lowercase().contains(&needle)).collect();
        let imported = |p: &crate::view_spotify_account::AccountPlaylist| lib.imported_from(Service::Spotify, &p.id);
        let open: Vec<String> = shown.iter().filter(|p| !p.liked && imported(p).is_none()).map(|p| p.id.clone()).collect();
        let picks: Vec<BatchPick> = lists.clone().unwrap_or_default().into_iter().filter(|p| !p.liked && chosen.contains(&p.id) && imported(p).is_none()).map(|p| BatchPick { mode: modes.get(&p.id).copied().unwrap_or(ImportMode::Once), id: p.id.clone(), name: p.name.clone(), picture: p.picture.clone() }).collect();
        let sub = lists.as_ref().map(|l| {
            let playlists = l.iter().filter(|p| !p.liked).count();
            let mut sub = trn("{count} playlist", "{count} playlists", playlists);
            if l.iter().any(|p| p.liked) {
                sub = format!("{sub} • {}", tr("Liked Songs"));
            }
            SharedString::from(sub)
        });
        let glyph = self.link_glyph(&link);
        let field = self.import_field(TextTarget::ImportLink, "import-link", &link, tr("Paste a Spotify or Deezer playlist link"), Some(glyph), link_error.is_some(), cx);
        let under: AnyElement = match link_error {
            Some(e) => crate::ui::dialog_note_error(&t, e).into_any_element(),
            None => import_sources(&t).into_any_element(),
        };
        let mut head = div()
            .flex()
            .flex_none()
            .flex_col()
            .gap(t.s(DIALOG_GAP))
            .child(crate::ui::dialog_title(&t, tr("Import Playlists")))
            .child(field)
            .child(under)
            .child(div().mt(t.s(SHEET_SECTION_GAP - DIALOG_GAP)).child(crate::ui::sheet_section_head(&t, Some(service_mark(&t, Service::Spotify).into_any_element()), tr("Your Spotify"), sub)));
        let mut body = div().flex().flex_col().gap(t.s(DIALOG_GAP));
        if let Some(problem) = problem {
            body = body.child(crate::ui::dialog_note_error(&t, problem));
        } else if let Some(all) = lists.as_ref() {
            let every = !open.is_empty() && open.iter().all(|id| chosen.contains(id));
            let some = open.iter().any(|id| chosen.contains(id));
            let select_all = checkbox(&t, "import-select-all", every, some && !every, !open.is_empty()).stop_top(&t).on_click(cx.listener(move |this, _, _, cx| {
                if let Some(d) = this.import.as_mut() {
                    for id in &open {
                        if every { d.chosen.remove(id) } else { d.chosen.insert(id.clone()) };
                    }
                    cx.notify();
                }
            }));
            let search = (all.len() >= SEARCH_FROM).then(|| {
                let line = self.field_line(&TextTarget::ImportFind, &find, tr("Search Playlists"), "import-find-text", t.text(TEXT_MD));
                let focused = self.focused_target() == Some(TextTarget::ImportFind);
                crate::ui::dialog_field(&t, "import-find", focused, Some("magnifying-glass-regular"), line).flex_1().min_w(px(0.0)).on_click(cx.listener(|this, _, _, cx| this.focus_field(TextTarget::ImportFind, cx)))
            });
            let tools = div()
                .flex()
                .flex_row()
                .items_center()
                .gap(t.s(IMPORT_TOOLS_GAP))
                .children(search)
                .child(div().flex_1().when(all.len() >= SEARCH_FROM, |d| d.flex_none()))
                .child(div().flex_none().text_size(t.text(TEXT_SM)).text_color(t.t2()).child(tr("Select All")))
                .child(select_all);
            head = head.child(tools);
            let mut rows = div().flex().flex_col();
            let last = shown.len().saturating_sub(1);
            for (i, p) in shown.iter().enumerate() {
                let row = self.render_account_row(i, p, chosen.contains(&p.id), modes.get(&p.id).copied().unwrap_or(ImportMode::Once), said.get(&p.id).cloned(), layout, cx);
                rows = rows.child(row.when(i < last, |d| d.border_b_1().border_color(t.line())));
            }
            body = body.child(rows);
            if shown.is_empty() {
                body = body.child(crate::ui::dialog_note(&t, trf("No playlists match “{query}”.", &[("query", find.trim())])));
            }
            body = body.child(crate::ui::dialog_note(&t, tr("Import once makes a copy. Keep in sync adds what’s new on Spotify. Two-way also sends your changes here to Spotify, for your own and collaborative playlists.")));
        } else {
            body = body.child(div().flex().flex_row().items_center().gap(t.s(IMPORT_STATUS_GAP)).text_size(t.text(TEXT_SM)).text_color(t.t2()).child(crate::ui::spinner(&t, "import-account-spin", IMPORT_SPINNER, t.t2())).child(tr("Reading your playlists…")));
        }
        let body = div().id("import-body").flex_1().min_h(px(0.0)).mx(-t.s(DIALOG_PAD)).px(t.s(DIALOG_PAD)).pb(t.s(DIALOG_GAP)).overflow_y_scroll().track_scroll(&scroll).child(body);
        let count = picks.len();
        let can = !reading && (count > 0 || link_service(&link).is_some());
        let label = if count == 0 { tr("Import").to_string() } else { trn("Import {count} Playlist", "Import {count} Playlists", count) };
        let actions = crate::ui::dialog_sheet_actions(&t)
            .child(dialog_button(&t, "import-cancel", DialogButton::Ghost, true).child(tr("Cancel")).stop_top(&t).on_click(cx.listener(|this, _, _, cx| {
                this.close_import(cx);
            })))
            .child(dialog_button(&t, "import-go", DialogButton::Primary, can).when(reading, |d| d.child(crate::ui::spinner(&t, "import-go-spin", IMPORT_SPINNER, t.t2()))).child(label).stop_top(&t).on_click(cx.listener(move |this, _, _, cx| {
                if picks.is_empty() {
                    this.import_go(cx);
                } else {
                    this.start_account_batch(picks.clone(), cx);
                }
            })));
        crate::ui::dialog_sheet(&t, "import-sheet", window.viewport_size().height).child(head).child(body).child(actions).into_any_element()
    }

    fn account_art(&mut self, picture: Option<&str>, liked: bool, layout: &Layout) -> AnyElement {
        let t = self.theme;
        if liked {
            let px = (f32::from(t.s(THUMB)) * layout.scale).round() as u32;
            return crate::view_rows::row_thumb(&t, self.thumb_faded(&SharedString::from(crate::art::LIKED_COVER), px));
        }
        match picture {
            Some(url) => self.remote_picture(url, THUMB, false, layout),
            None => crate::ui::missing_art(&t).into_any_element(),
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn render_account_row(&mut self, i: usize, p: &crate::view_spotify_account::AccountPlaylist, chosen: bool, mode: ImportMode, said: Option<String>, layout: &Layout, cx: &mut Context<Self>) -> gpui::Div {
        let t = self.theme;
        let lib = self.core.as_ref().map(|c| c.lib.clone()).expect("a core while importing");
        let art = self.account_art(p.picture.as_deref(), p.liked, layout);
        let line = said.unwrap_or_else(|| p.whose());
        let text = div()
            .flex_1()
            .min_w(px(0.0))
            .line_height(relative(1.32))
            .child(div().truncate().font_weight(FontWeight::MEDIUM).text_color(t.t1()).child(p.name.clone()))
            .when(!line.is_empty(), |d| d.child(div().truncate().text_size(t.text(TEXT_SM)).text_color(t.t2()).child(line)));
        let mut row = div().flex().flex_row().items_center().gap(t.s(IMPORT_ROW_GAP)).min_h(t.s(MINI_ROW_H)).py(t.s(8.0)).child(div().flex_none().size(t.s(THUMB)).child(art)).child(text);
        if p.liked {
            row = row.child(self.render_liked_end(i, p, cx));
        } else if let Some(done) = lib.imported_from(Service::Spotify, &p.id) {
            row = row.child(self.render_imported_end(i, p, &done, cx));
        } else {
            let options: std::rc::Rc<Vec<SelectOption>> = std::rc::Rc::new((if p.can_two_way() { ImportMode::ALL.to_vec() } else { vec![ImportMode::Once, ImportMode::Sync] }).into_iter().map(|m| SelectOption::new(m.key(), m.label())).collect());
            let id = p.id.clone();
            let pick = self.select_pill(&format!("import-mode-{i}"), mode.key(), options, tr("Import once"), Some(IMPORT_MODE_W), move |this, value, cx| {
                if let Some(d) = this.import.as_mut() {
                    d.modes.insert(id.clone(), ImportMode::from_key(&value));
                    d.chosen.insert(id.clone());
                    cx.notify();
                }
            }, cx);
            let id = p.id.clone();
            let tick = checkbox(&t, ("import-pick", i), chosen, false, true).stop_top(&t).on_click(cx.listener(move |this, _, _, cx| {
                if let Some(d) = this.import.as_mut() {
                    if !d.chosen.remove(&id) {
                        d.chosen.insert(id.clone());
                    }
                    cx.notify();
                }
            }));
            row = row.child(div().flex_none().when(!chosen, |d| d.opacity(SYNC_OFF_OPACITY)).child(pick)).child(tick);
        }
        row
    }

    fn render_liked_end(&mut self, i: usize, p: &crate::view_spotify_account::AccountPlaylist, cx: &mut Context<Self>) -> AnyElement {
        use navia_core::playlist_import::liked_sync::LikedMode;
        let t = self.theme;
        let lib = self.core.as_ref().map(|c| c.lib.clone()).expect("a core while importing");
        let mut end = div().flex().flex_row().flex_none().items_center().gap(t.s(IMPORT_STATUS_GAP)).text_size(t.text(TEXT_SM)).text_color(t.t2());
        match lib.liked_mode() {
            LikedMode::TwoWay => end = end.child(mode_mark(&t, ImportMode::TwoWay)).child(tr("Two-way")),
            LikedMode::Sync => end = end.child(mode_mark(&t, ImportMode::Sync)).child(tr("Synced")),
            LikedMode::Off => {}
        }
        let key = p.id.clone();
        let more = crate::ui::icon_button(&t, ("import-more", i), tr("More"), "dots-three-bold", false).stop_top(&t).on_click(cx.listener(move |this, event: &gpui::ClickEvent, _, cx| {
            let rows = this.spotify_liked_rows(Some(key.clone()));
            this.open_toolbar_menu(rows, event, cx);
        }));
        end.child(more).into_any_element()
    }

    fn render_imported_end(&mut self, i: usize, p: &crate::view_spotify_account::AccountPlaylist, done: &SourceInfo, cx: &mut Context<Self>) -> AnyElement {
        let t = self.theme;
        let lib = self.core.as_ref().map(|c| c.lib.clone()).expect("a core while importing");
        let two_way = lib.two_way(&done.playlist_id);
        let mode = if two_way { ImportMode::TwoWay } else if done.sync { ImportMode::Sync } else { ImportMode::Once };
        let label = match mode {
            ImportMode::TwoWay => tr("Two-way"),
            ImportMode::Sync => tr("Synced"),
            ImportMode::Once => tr("Imported"),
        };
        let mut end = div().flex().flex_row().flex_none().items_center().gap(t.s(IMPORT_STATUS_GAP)).text_size(t.text(TEXT_SM)).text_color(t.t2()).child(mode_mark(&t, mode)).child(label);
        if done.sync {
            let id = done.playlist_id.clone();
            let key = p.id.clone();
            let busy = self.source_watch.updates.contains_key(&id) || lib.with_sources(|s| s.updating.contains(&id)) || lib.two_way_busy(&id);
            let button = crate::view_album::text_button_on(&t, ("import-update", i), None, if two_way { tr("Sync Now") } else { tr("Update") }, !busy && (!two_way || self.spotify_connected()), t.t1().into()).stop_top(&t).on_click(cx.listener(move |this, _, _, cx| {
                if two_way {
                    this.spotify_sync_now(id.clone(), Some(key.clone()), cx);
                } else {
                    this.update_source(id.clone(), Some(key.clone()), cx);
                }
            }));
            end = end.child(button);
        }
        let (id, name, key) = (done.playlist_id.clone(), self.playlists_full.iter().find(|x| x.id.as_ref() == done.playlist_id).map_or_else(|| p.name.clone(), |x| x.name.to_string()), p.id.clone());
        let more = crate::ui::icon_button(&t, ("import-more", i), tr("More"), "dots-three-bold", false).stop_top(&t).on_click(cx.listener(move |this, event: &gpui::ClickEvent, _, cx| {
            let rows = this.source_sync_rows(&id, &name, Some(key.clone()));
            this.open_toolbar_menu(rows, event, cx);
        }));
        end.child(more).into_any_element()
    }

    fn start_account_batch(&mut self, picks: Vec<BatchPick>, cx: &mut Context<Self>) {
        let Some(lib) = self.core.as_ref().map(|c| c.lib.clone()) else { return };
        let profile = self.spotify_profile_ref();
        let items = picks.iter().map(|p| (Service::Spotify, p.id.clone(), p.mode.keep())).collect();
        lib.import_playlists(items, profile);
        if let Some(d) = self.import.as_mut() {
            d.batch = Some(picks);
            d.toasted = false;
        }
        if self.controls.text.is_some() {
            self.controls.text = None;
        }
        cx.notify();
    }

    fn render_import_batch(&mut self, layout: &Layout, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let t = self.theme;
        let lib = self.core.as_ref().map(|c| c.lib.clone()).expect("a core while importing");
        let picks = self.import.as_ref().and_then(|d| d.batch.clone()).unwrap_or_default();
        let (matched, done, finished): (Vec<usize>, Vec<Option<BatchOutcome>>, bool) = lib.with_sources(|s| s.batch.as_ref().map(|b| (b.matched.clone(), b.done.clone(), b.finished)).unwrap_or_default());
        let made = done.iter().flatten().filter(|o| o.playlist_id.is_some()).count();
        if finished && !self.import.as_ref().is_some_and(|d| d.toasted) {
            if let Some(d) = self.import.as_mut() {
                d.toasted = true;
            }
            if made > 0 {
                let text = trn("Imported {count} playlist", "Imported {count} playlists", made);
                self.show_toast(text, cx);
            }
        }
        let running = !finished;
        let at = done.iter().filter(|o| o.is_some()).count();
        let sub = if running { trf("Importing {done} of {total}…", &[("done", &fmt_int((at + 1).min(picks.len()) as i64)), ("total", &fmt_int(picks.len() as i64))]) } else { trn("{count} playlist imported", "{count} playlists imported", made) };
        let head = self.render_account_head(Some(sub), layout);
        let mut rows = div().flex().flex_col();
        let last = picks.len().saturating_sub(1);
        for (i, pick) in picks.iter().enumerate() {
            let art = self.account_art(pick.picture.as_deref(), false, layout);
            let outcome = done.get(i).cloned().flatten();
            let status: AnyElement = match outcome.as_ref() {
                Some(o) if o.problem.is_some() => div().text_color(crate::theme::danger_ink()).line_clamp(2).child(o.problem.clone().unwrap_or_default()).into_any_element(),
                Some(o) => {
                    let line = if o.found > 0 { trf("{found} of {total} found", &[("found", &fmt_int(o.found as i64)), ("total", &fmt_int(o.total as i64))]) } else { found_text(0, o.total) };
                    div().child(line).children(o.cover_problem.as_ref().map(|why| div().text_color(crate::theme::danger_ink()).line_clamp(2).child(trf("Couldn’t set its cover: {reason}", &[("reason", why)])))).into_any_element()
                }
                None if i == at && running => {
                    let n = matched.get(i).copied().unwrap_or(0);
                    let text = if n > 0 { trf("Matching {checked}…", &[("checked", &fmt_int(n as i64))]) } else { tr("Reading…").to_string() };
                    div().flex().flex_row().items_center().gap(t.s(IMPORT_STATUS_GAP)).child(crate::ui::spinner(&t, ("import-batch-spin", i), IMPORT_SPINNER, t.t2())).child(text).into_any_element()
                }
                None => div().child(tr("Waiting")).into_any_element(),
            };
            let title = pick.name.clone();
            let opens = outcome.as_ref().and_then(|o| o.playlist_id.clone()).filter(|_| !running);
            let mut row = div()
                .id(("import-batch-row", i))
                .flex()
                .flex_row()
                .items_center()
                .gap(t.s(IMPORT_ROW_GAP))
                .min_h(t.s(MINI_ROW_H))
                .py(t.s(8.0))
                .child(div().flex_none().size(t.s(THUMB)).child(art))
                .child(div().flex_1().min_w(px(0.0)).line_height(relative(1.32)).child(div().truncate().font_weight(FontWeight::MEDIUM).text_color(t.t1()).child(title)).child(div().text_size(t.text(TEXT_SM)).text_color(t.t2()).child(status)))
                .child(mode_mark(&t, pick.mode))
                .when(i < last, |d| d.border_b_1().border_color(t.line()));
            if let Some(id) = opens {
                row = row.child(icon(&t, "caret-right-bold", 12.0, t.t3())).rounded(t.s(R_SM)).hover(|s| s.bg(t.row())).stop_top(&t).on_click(cx.listener(move |this, _, _, cx| {
                    this.close_import(cx);
                    this.navigate(Route::Playlist(id.clone().into()), cx);
                }));
            }
            rows = rows.child(row);
        }
        let body = div().id("import-body").flex_1().min_h(px(0.0)).mx(-t.s(DIALOG_PAD)).px(t.s(DIALOG_PAD)).pb(t.s(DIALOG_GAP)).overflow_y_scroll().child(rows);
        let actions = crate::ui::dialog_sheet_actions(&t).child(dialog_button(&t, "import-done", DialogButton::Primary, !running).child(tr("Done")).stop_top(&t).on_click(cx.listener(|this, _, _, cx| {
            this.close_import(cx);
        })));
        crate::ui::dialog_sheet(&t, "import-sheet", window.viewport_size().height).child(head).child(body).child(actions).into_any_element()
    }


    pub fn render_settings_imported(&mut self, _main_tokens: f32, window: &mut Window, cx: &mut Context<Self>) -> Option<gpui::Div> {
        use crate::view_settings::{SettingRow, settings_card};
        let t = self.theme;
        let lib = self.core.as_ref()?.lib.clone();
        let synced = lib.synced_playlists();
        let liked = self.spotify_offers_liked();
        if synced.is_empty() && !liked {
            return None;
        }
        let mut rows = Vec::new();
        if !synced.is_empty() {
            let updating = lib.with_sources(|s| !s.updating.is_empty()) || !self.source_watch.updates.is_empty();
            let all = crate::view_album::text_button_on(&t, "imported-update-all", Some("arrows-clockwise-regular"), tr("Update All"), !updating, t.t1().into()).stop(&t).on_click(cx.listener(|this, _, _, cx| this.update_all_sources(cx))).into_any_element();
            rows.push(SettingRow::new(&t, trn("{count} synced playlist", "{count} synced playlists", synced.len()), Some(self.source_watch.said.get("").cloned().unwrap_or_else(|| tr("They stay in sync on their own while Navia is open. One way adds only songs new on the source; songs you removed aren’t added back.").to_string()).into()), false, Some(all)));
        }
        let layout = self.window_layout(window);
        for (i, source) in synced.into_iter().enumerate() {
            rows.push(self.imported_row(i, source, &layout, cx));
        }
        if liked {
            rows.push(self.liked_row(cx));
        }
        settings_card(&t, &self.settings_words(), tr("Imported Playlists"), rows)
    }

    fn liked_row(&mut self, cx: &mut Context<Self>) -> crate::view_settings::SettingRow {
        use navia_core::playlist_import::liked_sync::LikedMode;
        let t = self.theme;
        let lib = self.core.as_ref().map(|c| c.lib.clone()).expect("Settings rows need a core");
        let key = crate::core_library::spotify_connect::LIKED_KEY.to_string();
        let mode = lib.liked_mode();
        let hint = match mode {
            LikedMode::TwoWay => tr("Two-way with your favorites"),
            LikedMode::Sync => tr("New likes on Spotify join your favorites"),
            LikedMode::Off => tr("Merge with your favorites from “…”"),
        };
        let said = self.source_watch.said.get(&key).cloned();
        let failure = self.spotify_liked_problem_text();
        let problem = said.is_none() && failure.is_some();
        let hint = said.or(failure).unwrap_or_else(|| hint.to_string());
        let mut controls = Vec::new();
        if mode != LikedMode::Off {
            let busy = lib.two_way_busy(&key);
            let now_key = key.clone();
            controls.push(
                crate::view_album::text_button_on(&t, "imported-liked-sync", None, tr("Sync Now"), self.spotify_connected() && !busy, t.t1().into())
                    .stop(&t)
                    .on_click(cx.listener(move |this, _, _, cx| this.spotify_merge_liked(None, false, Some(now_key.clone()), cx)))
                    .into_any_element(),
            );
        }
        let more = crate::ui::icon_button(&t, "imported-liked-more", tr("More"), "dots-three-bold", false).stop(&t).on_click(cx.listener(move |this, event: &gpui::ClickEvent, _, cx| {
            let rows = this.spotify_liked_rows(Some(key.clone()));
            this.open_toolbar_menu(rows, event, cx);
        }));
        controls.push(more.into_any_element());
        crate::view_settings::SettingRow::led(&t, tr("Liked Songs").to_string(), Some(hint.into()), problem, vec![service_mark(&t, Service::Spotify).into_any_element()], controls)
    }

    fn imported_row(&mut self, i: usize, source: SourceInfo, layout: &Layout, cx: &mut Context<Self>) -> crate::view_settings::SettingRow {
        let t = self.theme;
        let lib = self.core.as_ref().map(|c| c.lib.clone()).expect("Settings rows need a core");
        let id = source.playlist_id.clone();
        let name = self.playlists_full.iter().find(|p| p.id.as_ref() == id).map_or_else(|| source.name.clone(), |p| p.name.to_string());
        let two_way = source.service == Service::Spotify && lib.two_way(&id);
        let service = source.service.name();
        let said = self.source_watch.said.get(&id).cloned();
        let mut lead = vec![service_mark(&t, source.service).into_any_element()];
        if let Some(url) = source.owner_picture.as_deref() {
            lead.push(self.remote_picture(url, SERVICE_MARK, true, layout));
        }
        let (hint, problem, button) = if two_way {
            let mut hint = trf("Two-way with {service}", &[("service", service)]);
            if !source.owner_name.is_empty() {
                hint = format!("{hint} · {}", source.owner_name);
            }
            let failure = self.spotify_problem_text(&id);
            let (key, sync_id) = (id.clone(), id.clone());
            let busy = lib.two_way_busy(&id) || self.source_watch.syncs.contains_key(&id);
            let button = crate::view_album::text_button_on(&t, ("imported-sync", i), None, tr("Sync Now"), self.spotify_connected() && !busy, t.t1().into()).stop(&t).on_click(cx.listener(move |this, _, _, cx| {
                this.spotify_sync_now(sync_id.clone(), Some(key.clone()), cx);
            }));
            let problem = said.is_none() && failure.is_some();
            (said.or(failure).unwrap_or(hint), problem, button)
        } else {
            let hint = if source.owner_name.is_empty() { trf("From {service}", &[("service", service)]) } else { trf("From {service} · {name}", &[("service", service), ("name", &source.owner_name)]) };
            let busy = self.source_watch.updates.contains_key(&id) || lib.with_sources(|s| s.updating.contains(&id));
            let (update_id, key) = (id.clone(), id.clone());
            let button = crate::view_album::text_button_on(&t, ("imported-update", i), None, tr("Update"), !busy, t.t1().into()).stop(&t).on_click(cx.listener(move |this, _, _, cx| this.update_source(update_id.clone(), Some(key.clone()), cx)));
            (said.unwrap_or(hint), false, button)
        };
        let (more_id, more_name) = (id.clone(), name.clone());
        let more = crate::ui::icon_button(&t, ("imported-more", i), tr("More"), "dots-three-bold", false).stop(&t).on_click(cx.listener(move |this, event: &gpui::ClickEvent, _, cx| {
            this.spotify_load_editable();
            let rows = this.source_sync_rows(&more_id, &more_name, Some(more_id.clone()));
            this.open_toolbar_menu(rows, event, cx);
        }));
        crate::view_settings::SettingRow::led(&t, name, Some(hint.into()), problem, lead, vec![button.into_any_element(), more.into_any_element()])
    }
}

pub fn mode_mark(t: &crate::theme::Theme, mode: ImportMode) -> gpui::Svg {
    let ink: gpui::Hsla = if mode == ImportMode::Once { t.t3().into() } else { t.accent_hsla() };
    icon(t, mode.glyph(true), SYNC_STATE_GLYPH, ink)
}

pub fn sync_badge(t: &crate::theme::Theme, mode: ImportMode) -> gpui::Div {
    div()
        .flex()
        .flex_row()
        .items_center()
        .gap(t.s(SYNC_BADGE_GAP))
        .px(t.s(SYNC_BADGE_PAD_X))
        .py(t.s(SYNC_BADGE_PAD_Y))
        .rounded_full()
        .bg(t.glass())
        .shadow(crate::ui::glass_edge())
        .text_size(t.text(TEXT_XS))
        .font_weight(FontWeight::MEDIUM)
        .text_color(t.t1())
        .child(icon(t, mode.glyph(true), SYNC_BADGE_GLYPH, t.t1()))
        .child(tr("Synced"))
}

pub fn sidebar_sync_mark(t: &crate::theme::Theme, mode: ImportMode) -> Option<gpui::Svg> {
    (mode != ImportMode::Once).then(|| icon(t, mode.glyph(false), SYNC_MARK, t.t3()))
}

impl Shell {
    pub fn import_script(&mut self, op: &str, cx: &mut Context<Self>) {
        let (name, arg) = op.split_once(':').unwrap_or((op, ""));
        let arg = arg.replace('_', " ");
        match name {
            "import" => self.open_import(cx),
            "import-close" => {
                self.close_import(cx);
            }
            "import-link" => {
                if let Some(d) = self.import.as_mut() {
                    d.link = op["import-link:".len()..].to_string();
                }
                self.import_go(cx);
            }
            "import-create" => self.import_create(cx),
            "import-sync" => {
                if let Some(d) = self.import.as_mut() {
                    d.sync = !d.sync;
                }
            }
            "import-unsure" | "import-missing" => {
                if let Some(d) = self.import.as_mut() {
                    if name == "import-unsure" { d.unsure_open = !d.unsure_open } else { d.missing_open = !d.missing_open }
                }
            }
            "import-settings" => {
                self.settings_query = arg;
                self.invalidate_page();
            }
            "import-scroll" => {
                if let Some(d) = self.import.as_ref() {
                    d.scroll.set_offset(gpui::point(px(0.0), px(-arg.parse::<f32>().unwrap_or(0.0))));
                }
            }
            "import-name" => {
                if let Some(d) = self.import.as_mut() {
                    d.name = arg;
                }
            }
            "import-disconnect-ask" => self.spotify_ask_disconnect(cx),
            "import-find" => {
                if let Some(d) = self.import.as_mut() {
                    d.find = arg;
                }
            }
            "import-pick" => {
                let (who, mode) = arg.rsplit_once(':').map_or((arg.as_str(), "once"), |(w, m)| (w, m));
                let mode = ImportMode::from_key(&mode.replace(' ', "-"));
                if let Some(p) = self.spotify_playlists().unwrap_or_default().into_iter().find(|p| p.name.starts_with(who))
                    && let Some(d) = self.import.as_mut()
                {
                    d.chosen.insert(p.id.clone());
                    d.modes.insert(p.id, mode);
                }
            }
            "import-start" => {
                let Some(lists) = self.spotify_playlists() else { return };
                let Some(d) = self.import.as_ref() else { return };
                let picks: Vec<BatchPick> = lists.into_iter().filter(|p| d.chosen.contains(&p.id)).filter(|p| !p.liked).map(|p| BatchPick { mode: d.modes.get(&p.id).copied().unwrap_or(ImportMode::Once), id: p.id.clone(), name: p.name.clone(), picture: p.picture.clone() }).collect();
                self.start_account_batch(picks, cx);
            }
            "import-menu" | "import-heading-menu" => {
                let rows = self.new_playlist_rows();
                self.open_menu(rows, gpui::point(px(if name == "import-menu" { 900.0 } else { 260.0 }), px(90.0)), name == "import-menu", cx);
                if let Some(menu) = self.menu.as_mut() {
                    menu.from_heading = name == "import-heading-menu";
                }
            }
            "sync-menu" => {
                if let Route::Playlist(id) = self.route.clone()
                    && let Some(p) = self.playlists_full.iter().find(|p| p.id == id).cloned()
                {
                    self.spotify_load_editable();
                    let rows = self.playlist_source_rows(&id, &p.name, p.owned);
                    self.open_menu(rows, gpui::point(px(700.0), px(420.0)), false, cx);
                }
            }
            "open-playlist" => {
                if let Some(p) = self.playlists_full.iter().find(|p| p.name.starts_with(arg.as_str())) {
                    let id = p.id.clone();
                    self.navigate(Route::Playlist(id), cx);
                }
            }
            "two-way-sync" => {
                if let Route::Playlist(id) = self.route.clone() {
                    self.spotify_sync_now(id.to_string(), None, cx);
                }
            }
            "liked-menu" => {
                let rows = self.spotify_liked_rows(None);
                self.open_menu(rows, gpui::point(px(700.0), px(420.0)), false, cx);
            }
            "import-remove" => {
                if let Route::Playlist(id) = self.route.clone()
                    && let Some(core) = self.core.as_ref()
                {
                    let places = arg.split(|c| c == '+' || c == ' ').filter_map(|p| p.parse().ok()).collect();
                    let name = self.playlists_full.iter().find(|p| p.id == id).map(|p| p.name.to_string()).unwrap_or_default();
                    core.lib.remove_from_playlist(id.to_string(), name, places);
                }
            }
            "import-remove-missing" => {
                if let Route::Playlist(id) = self.route.clone()
                    && let Some((_, entry)) = self.spotify_missing_rows(&id).into_iter().next()
                {
                    self.spotify_remove_missing_script(&id, &entry.remote_id.clone().unwrap_or_default(), &entry.title, cx);
                }
            }
            "update-source" => {
                if let Route::Playlist(id) = self.route.clone() {
                    self.update_source(id.to_string(), None, cx);
                }
            }
            _ => {}
        }
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_link_shows_its_service_before_it_is_read() {
        assert_eq!(link_service("https://open.spotify.com/playlist/37i9dQZF1DXcBWIGoYBM5M?si=x"), Some(Service::Spotify));
        assert_eq!(link_service(" spotify:playlist:abc "), Some(Service::Spotify));
        assert_eq!(link_service("https://www.deezer.com/en/playlist/867825522"), Some(Service::Deezer));
        assert_eq!(link_service("https://link.deezer.com/s/abc"), Some(Service::Deezer));
        assert_eq!(link_service("two words"), None);
        assert_eq!(link_service("https://example.org/playlist/1"), None);
    }
}
