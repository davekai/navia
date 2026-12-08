//! Albums: a grid or a split list.

use crate::i18n::{tr, trf, trn};
use gpui::prelude::*;
use crate::focus::FocusStop;
use std::rc::Rc;
use std::sync::Arc;

use gpui::{AnyElement, Context, SharedString, div};

use crate::pages::{AlbumScope, Block, CardItem, PageMetrics, Route, grid_fit};
use crate::persist::PlayerMode;
use crate::shell::{Layout, Shell};
use crate::theme::size::*;
use crate::view_split::{SplitPage, SplitPane, SplitRows, split_glyph};
use crate::view_cards::{ArtShape, song_count};
use crate::view_filters::FilterPage;
use crate::view_menu::MenuRow;
use navia_core::album_filters::AlbumFilterIndex;
use navia_core::song_filters::FilterId;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum AlbumSort {
    MostPlayed,
    /// Newest first, by the server's date added.
    Added,
    Name,
    Year,
}

impl AlbumSort {
    pub fn starts_descending(self) -> bool {
        self != AlbumSort::Name
    }
}

pub struct AlbumsView {
    pub sort: AlbumSort,
    pub descending: bool,
    pub query: String,
    pub pane: SplitPane,
    facts: Option<Arc<AlbumFilterIndex>>,
    /// how many albums the last build listed, for the title.
    shown: usize,
}

impl Default for AlbumsView {
    fn default() -> Self {
        Self { sort: AlbumSort::MostPlayed, descending: true, query: String::new(), pane: SplitPane::default(), facts: None, shown: 0 }
    }
}

const ALL: &str = "__all";

impl Shell {
    pub fn albums_sort_rows(&self) -> Vec<MenuRow> {
        let sorts: Vec<(AlbumSort, &str)> = vec![(AlbumSort::MostPlayed, tr("Most Played")), (AlbumSort::Added, tr("Date Added")), (AlbumSort::Name, tr("Name")), (AlbumSort::Year, tr("Year"))];
        let mut rows: Vec<MenuRow> = sorts.into_iter().map(|(sort, label)| MenuRow::check(label, self.albums_view.sort == sort, move |this, cx| {
            if this.albums_view.sort != sort {
                this.albums_view.sort = sort;
                this.albums_view.descending = sort.starts_descending();
            }
            this.invalidate_page();
            cx.notify();
        })).collect();
        rows.extend(MenuRow::directions(self.albums_view.descending, |this, descending, cx| {
            this.albums_view.descending = descending;
            this.invalidate_page();
            cx.notify();
        }));
        rows
    }

    fn request_album_filters(&mut self) {
        let Some(core) = self.core.as_ref() else { return };
        if !self.album_filters.wants_index() {
            return;
        }
        self.album_filters.ask();
        let (lib, tx) = (core.lib.clone(), core.events.clone());
        std::thread::spawn(move || {
            if let Ok(index) = lib.db.album_filters() {
                let _ = tx.unbounded_send(crate::core_player::CoreEvent::AlbumFilterIndex(index));
            }
        });
    }

    pub fn on_album_filter_index(&mut self, index: Arc<AlbumFilterIndex>, cx: &mut Context<Self>) {
        self.albums_view.facts = Some(index.clone());
        self.set_filter_index(FilterPage::Albums, index, cx);
    }

    pub fn route_scope(&self) -> AlbumScope {
        if let Route::Albums(scope) = &self.route { scope.clone() } else { AlbumScope::All }
    }

    fn album_list(&mut self, scope: &AlbumScope) -> Vec<u32> {
        let albums = self.albums.clone();
        let base: Vec<u32> = match scope {
            AlbumScope::Artist(id, section) => self.artist_section(id, *section),
            AlbumScope::All => (0..albums.len() as u32).collect(),
        };
        let needle = self.albums_view.query.trim().to_lowercase();
        let genres = self.albums_view.facts.as_ref().and_then(|f| f.genre_matches(&self.album_filters.state));
        let favorites = self.album_filters.state.is_set(FilterId::Favorite).then_some(&self.album_stars);
        let mut found: Vec<u32> = base
            .into_iter()
            .filter(|i| {
                let a = &albums[*i as usize];
                genres.as_ref().is_none_or(|g| g.contains(a.id.as_ref())) && favorites.is_none_or(|f| f.contains(&a.id)) && (needle.is_empty() || a.name.to_lowercase().contains(&needle) || a.artist.to_lowercase().contains(&needle))
            })
            .collect();
        match self.albums_view.sort {
            AlbumSort::Name => found.sort_by_cached_key(|i| albums[*i as usize].name.to_lowercase()),
            AlbumSort::Year => found.sort_by_key(|i| std::cmp::Reverse(albums[*i as usize].year)),
            AlbumSort::Added => found.sort_by_key(|i| std::cmp::Reverse(albums[*i as usize].added)),
            AlbumSort::MostPlayed => found.sort_by_key(|i| std::cmp::Reverse(albums[*i as usize].plays)),
        }
        if self.albums_view.descending != self.albums_view.sort.starts_descending() {
            found.reverse();
        }
        found
    }

    /// the count after the title: every album listed, or the matches while the list is narrowed.
    pub fn albums_title_detail(&self) -> Option<SharedString> {
        let shown = self.albums_view.shown;
        if !self.albums_view.query.trim().is_empty() || self.album_filters.is_filtering() {
            return Some(trn("{count} match", "{count} matches", shown).into());
        }
        (shown > 0).then(|| trn("{count} album", "{count} albums", shown).into())
    }

    pub fn build_albums(&mut self, scope: AlbumScope, layout: &Layout) -> Vec<Block> {
        let m = PageMetrics::of(layout);
        self.request_album_filters();
        let found = self.album_list(&scope);
        self.albums_view.shown = found.len();
        // Cards name the album artist, except in an artist's own sections.
        let by_artist = matches!(scope, AlbumScope::Artist(_, section) if section != crate::model::ReleaseSection::AppearsOn);
        let mut blocks = Vec::new();
        let filter_row = self.album_filters.has_row();
        if filter_row {
            blocks.push(Shell::plain_block(|this, layout, window, cx| this.render_filter_row(FilterPage::Albums, layout, window, cx).map_or_else(|| div().into_any_element(), |row| row.into_any_element())));
            blocks.push(Block::Spacer(FILTER_ROW_GAP));
        }
        if found.is_empty() {
            if self.album_filters.is_filtering() {
                blocks.push(Shell::plain_block(|this, _, _, cx| this.render_filters_empty(FilterPage::Albums, cx).into_any_element()));
                return blocks;
            }
            let query = self.albums_view.query.clone();
            blocks.push(Shell::plain_block(move |this, _, _, cx| {
                if query.trim().is_empty() {
                    return this.library_empty_state("stack-regular", tr("No albums"), "", false).into_any_element();
                }
                let t = this.theme;
                this.empty_state("magnifying-glass-regular", tr("No albums match"), trf("Nothing here matches \u{201c}{query}\u{201d}.", &[("query", &query)]), false)
                    .child(crate::ui_controls::empty_action(&t, "albums-clear-search").child(tr("Clear Search")).stop(&t).on_click(cx.listener(|this, _, _, cx| {
                        this.albums_view.query.clear();
                        this.search_active = false;
                        this.invalidate_page();
                        cx.notify();
                    })))
                    .into_any_element()
            }));
            return blocks;
        }
        if self.split_on(SplitPage::Albums) {
            let above = TOPBAR_H + if filter_row { CHIP_GAP + CHIP_H + FILTER_ROW_GAP } else { CONTENT_TOP };
            blocks.push(self.build_albums_split(found, above, layout));
            return blocks;
        }
        let (columns, _) = grid_fit(self.grid_width(layout), m.grid_card, m.card_gap);
        let items: Vec<CardItem> = found.into_iter().map(|index| CardItem::Album { index, by_artist, released: false }).collect();
        blocks.extend(grid_blocks(items, columns));
        blocks
    }

    fn build_albums_split(&mut self, found: Vec<u32>, above: f32, layout: &Layout) -> Block {
        let selected = self.albums_view.pane.selected.clone();
        let all = selected.as_deref() == Some(ALL);
        let current = if all { None } else { found.iter().copied().find(|i| selected.as_ref().is_none_or(|s| *s == self.albums[*i as usize].id)).or(found.first().copied()) };
        let shown = Some(current.map_or_else(|| SharedString::from(ALL), |i| self.albums[i as usize].id.clone()));
        let detail_layout = self.split_detail_layout(layout);
        let detail = match current {
            Some(i) => {
                let id = self.albums[i as usize].id.clone();
                self.build_album(&id, &detail_layout)
            }
            None => self.build_all_songs_table(&found, &detail_layout),
        };
        let total: u32 = found.iter().filter_map(|i| self.albums.get(*i as usize)).map(|a| a.song_count).sum();
        let count = found.len() + 1;
        let found = Rc::new(found);
        let rows: SplitRows = Rc::new(move |this, ix, layout, cx| this.render_album_split_row(ix, &found, total, layout, cx));
        self.split_block(SplitPage::Albums, shown, detail, count, above, rows, layout)
    }

    fn render_album_split_row(&mut self, ix: usize, found: &[u32], total: u32, layout: &Layout, cx: &mut Context<Self>) -> AnyElement {
        let t = self.theme;
        let shown = self.albums_view.pane.shown().cloned();
        if ix == 0 {
            let label = format!("{} • {}", trn("{count} Album", "{count} Albums", found.len()), song_count(total));
            return self.split_row("all", 0, shown.as_deref() == Some(ALL), found.is_empty(), split_glyph(&t, "stack-regular"), tr("All Albums").into(), label.into(), cx, |this, cx| this.split_select(SplitPage::Albums, ALL.into(), cx)).into_any_element();
        }
        let Some(album) = found.get(ix - 1).and_then(|i| self.albums.get(*i as usize)).cloned() else { return div().into_any_element() };
        let art = self.artwork(Some(&album.id), "music-notes-fill", SPLIT_ART, ArtShape::Rounded(R_SM), layout);
        let sub = [(album.year > 0).then(|| album.year.to_string()), Some(song_count(album.song_count).to_string())].into_iter().flatten().collect::<Vec<_>>().join(" • ");
        let (id, menu_id) = (album.id.clone(), album.id.clone());
        let carried = crate::view_cards::album_drag(&album);
        self.split_row("split", ix, shown.as_ref() == Some(&album.id), ix == found.len(), art, album.name.clone(), sub.into(), cx, move |this, cx| this.split_select(SplitPage::Albums, id.clone(), cx))
            .on_mouse_down(gpui::MouseButton::Left, cx.listener(move |this, event: &gpui::MouseDownEvent, _, cx| this.collection_press(carried.clone(), event, cx)))
            .on_mouse_down(gpui::MouseButton::Right, cx.listener(move |this, event: &gpui::MouseDownEvent, _, cx| this.open_album_menu(menu_id.clone(), event.position, cx)))
            .into_any_element()
    }

    fn build_all_songs_table(&mut self, found: &[u32], layout: &Layout) -> Vec<Block> {
        let albums = self.albums.clone();
        let mut songs = Vec::new();
        for ix in found {
            songs.extend(self.album_tracks_cached(&albums[*ix as usize].id));
        }
        let list = self.add_list(songs);
        let mut blocks = vec![Shell::plain_block(|this, layout, _, cx| this.render_table_header(layout, None, None, cx))];
        let count = self.page.lists[list].len();
        let _ = layout;
        blocks.extend((0..count).map(|pos| Block::Table { list, pos, variant: crate::pages::RowVariant::Full }));
        blocks
    }

    pub fn bottom_padding(&self, layout: &Layout) -> f32 {
        if layout.mode == PlayerMode::Bar && layout.player { BAR_H + 24.0 + PANEL_GAP / self.theme.token_scale() } else { 0.0 }
    }
}

pub fn grid_blocks(items: Vec<CardItem>, columns: usize) -> Vec<Block> {
    let total = items.len();
    let items = std::rc::Rc::new(items);
    (0..total).step_by(columns).map(|start| Block::Grid { items: items.clone(), start, count: columns }).collect()
}
