//! keys in song lists: select all, arrows, Return, and the page keys.

use std::sync::Arc;

use gpui::{Context, ListState, Pixels, Window, point};

use crate::focus::{self, StopKind};
use crate::pages::{Block, Route};
use crate::shell::{ListId, Shell};
use crate::theme::size::TOPBAR_H;
use crate::ui_scroll::ScrollKey;

impl Shell {
    /// a field, a menu, a dialog, the full screen player or a button reached by Tab keeps these keys.
    fn list_keys_blocked(&self, window: &Window, cx: &Context<Self>) -> bool {
        self.shortcut_blocked() || self.expanded || self.route == Route::Equalizer || (focus::keyboard() && focus::focused_kind(window, cx) == Some(StopKind::Button))
    }

    /// the songs of a list while it shows, in its order and keyed as its selection is.
    fn shown_list(&self, list: ListId, window: &Window) -> Option<Arc<Vec<u32>>> {
        match list {
            ListId::Songs => (self.route == Route::Songs).then(|| Arc::new(self.order.clone())),
            ListId::Cached => (self.route == Route::CachedSongs).then(|| Arc::new(self.cached_view.keys())),
            ListId::Downloads => (self.route == Route::Downloads).then(|| Arc::new(self.downloads_view.keys())),
            ListId::Queue => self.menu_state(window).queue_shown.then(|| self.queue_view_list().0),
            ListId::Page(ix) => (self.route != Route::Songs).then(|| self.page.lists.get(ix).cloned()).flatten(),
        }
    }

    /// the list holding the selection, else the page's song table.
    fn key_list(&self, window: &Window) -> Option<(ListId, Arc<Vec<u32>>)> {
        if !self.selection.is_empty()
            && let Some(songs) = self.shown_list(self.selection_list, window)
        {
            return Some((self.selection_list, songs));
        }
        let list = match self.route {
            Route::Songs => ListId::Songs,
            Route::CachedSongs => ListId::Cached,
            Route::Downloads => ListId::Downloads,
            _ => ListId::Page(self.block_lists().flat_map(|(_, blocks)| blocks).find_map(|b| if let Block::Table { list, .. } = b { Some(*list) } else { None })?),
        };
        self.shown_list(list, window).filter(|songs| !songs.is_empty()).map(|songs| (list, songs))
    }

    /// the page's blocks and those of the split's side showing, each with its list state. a pane
    /// keeps its blocks after its page closes, so only the open page's counts.
    fn block_lists(&self) -> impl Iterator<Item = (&ListState, &[Block])> {
        let albums = matches!(self.route, Route::Albums(_)) && self.split_on(crate::view_split::SplitPage::Albums);
        let artists = self.route == Route::Artists && self.split_on(crate::view_split::SplitPage::Artists);
        [(true, &self.page.state, &self.page.blocks), (albums, &self.albums_view.pane.state, &self.albums_view.pane.blocks), (artists, &self.artists_view.pane.state, &self.artists_view.pane.blocks)]
            .into_iter()
            .filter(|(open, _, _)| *open)
            .map(|(_, state, blocks)| (state, blocks.as_slice()))
    }

    pub fn select_all_songs(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.list_keys_blocked(window, cx) {
            cx.propagate();
            return;
        }
        let Some((list, songs)) = self.key_list(window) else {
            cx.propagate();
            return;
        };
        self.select_in(list);
        self.selection.select_all(&songs);
        self.selection_changed(list, cx);
    }

    pub fn move_selection(&mut self, by: isize, extend: bool, window: &mut Window, cx: &mut Context<Self>) {
        if self.list_keys_blocked(window, cx) {
            cx.propagate();
            return;
        }
        let Some((list, songs)) = self.key_list(window) else {
            cx.propagate();
            return;
        };
        self.select_in(list);
        let Some(row) = self.selection.step(by, &songs, extend) else { return };
        self.reveal_row(list, row, window);
        self.selection_changed(list, cx);
    }

    /// the Return key plays the lead row of the list holding the selection.
    pub fn play_selected(&mut self, window: &Window, cx: &mut Context<Self>) {
        if self.search_active || self.selection.is_empty() {
            return;
        }
        let list = self.selection_list;
        let Some(row) = self.shown_list(list, window).and_then(|songs| self.selection.lead_in(&songs)) else { return };
        match list {
            ListId::Songs => self.play_row(row, cx),
            ListId::Page(ix) => self.play_page_list(ix, row, false, cx),
            ListId::Queue => self.jump_in_queue(row, cx),
            ListId::Cached => self.play_cached(row, cx),
            ListId::Downloads => self.play_download_at(row, cx),
        }
    }

    pub fn scroll_page_key(&mut self, key: ScrollKey, window: &mut Window, cx: &mut Context<Self>) {
        if self.list_keys_blocked(window, cx) {
            cx.propagate();
            return;
        }
        let t = self.theme;
        let layout = self.layout_ref(window);
        let bottom = t.s(self.bottom_padding(&layout));
        // what shows between the top bar (or the songs' header) and the bottom player, less a row kept in sight.
        let shown = if self.route == Route::Songs {
            let handle = self.list_scroll.0.borrow().base_handle.clone();
            layout.viewport.height - (handle.bounds().size.height - layout.viewport.height) - bottom
        } else {
            layout.viewport.height - t.s(TOPBAR_H) - bottom
        };
        let h = self.row_height();
        self.page_scroll_source().scroll_key(key, f32::from((shown - h).max(h)));
        cx.notify();
    }

    fn selection_changed(&mut self, list: ListId, cx: &mut Context<Self>) {
        // cached rows are page blocks, which keep their look until the page rebuilds.
        if matches!(list, ListId::Cached | ListId::Downloads) {
            self.invalidate_page();
        }
        cx.notify();
    }

    /// scrolls a row moved to by an arrow fully into view, clear of the top bar and the bottom player.
    fn reveal_row(&self, list: ListId, row: usize, window: &Window) {
        match list {
            ListId::Songs => self.reveal_song_row(row, window),
            ListId::Queue => self.queue_list.scroll_to_reveal_item(self.queue_item_ix(row)),
            ListId::Cached => self.reveal_block(&self.page.state.clone(), crate::view_cached::cached_row_block(row), window),
            ListId::Downloads => self.reveal_block(&self.page.state.clone(), self.downloads_view.song_block + row, window),
            ListId::Page(ix) => {
                let holds = |b: &Block| match b {
                    Block::Table { list, pos, .. } => *list == ix && *pos == row,
                    Block::Mini { list, pos, columns } => *list == ix && (*pos == row || *columns && *pos + 1 == row),
                    _ => false,
                };
                let found = self.block_lists().find_map(|(state, blocks)| blocks.iter().position(holds).map(|i| (state.clone(), i)));
                if let Some((state, block)) = found {
                    self.reveal_block(&state, block, window);
                }
            }
        }
    }

    /// the table reaches below the window by its top padding, so its own bottom edge isn't the view's.
    fn reveal_song_row(&self, row: usize, window: &Window) {
        let layout = self.layout_ref(window);
        let handle = self.list_scroll.0.borrow().base_handle.clone();
        let h = self.row_height();
        let padding = handle.bounds().size.height - layout.viewport.height;
        let shown = layout.viewport.height - padding - self.theme.s(self.bottom_padding(&layout));
        // row 0 of the list is the header.
        let y = h * (row + 1) as f32;
        let scrolled = -handle.offset().y;
        let to = if y < scrolled {
            y
        } else if y + h > scrolled + shown {
            y + h - shown
        } else {
            return;
        };
        handle.set_offset(point(handle.offset().x, -to));
    }

    fn reveal_block(&self, state: &ListState, ix: usize, window: &Window) {
        let t = self.theme;
        let top = t.s(TOPBAR_H);
        let bottom: Pixels = t.s(self.bottom_padding(&self.layout_ref(window)));
        let view = state.viewport_bounds();
        match state.bounds_for_item(ix) {
            Some(b) if b.top() < view.top() + top => state.scroll_by(b.top() - (view.top() + top)),
            Some(b) if b.bottom() > view.bottom() - bottom => state.scroll_by(b.bottom() - (view.bottom() - bottom)),
            Some(_) => {}
            None => {
                let above = ix < state.logical_scroll_top().item_ix;
                state.scroll_to_reveal_item(ix);
                if above {
                    state.scroll_by(-top);
                }
            }
        }
    }
}
