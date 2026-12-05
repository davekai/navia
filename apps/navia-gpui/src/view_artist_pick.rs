
use std::sync::Arc;

use gpui::prelude::*;
use gpui::{AnyElement, Context, FontWeight, SharedString, Window, div, px, relative};

use crate::focus::FocusStop;
use crate::i18n::{tr, trn};
use crate::pages::{Block, PageMetrics};
use crate::shell::{Layout, Shell};
use crate::theme::size::*;
use crate::ui::FullTextTip;
use crate::ui_controls::{TextTarget, glass_action, primary_action};
use crate::view_cards::ArtShape;

#[derive(Default)]
pub struct ArtistPickUi {
    picked: Vec<SharedString>,
    pinned: Vec<SharedString>,
    pub query: String,
    pages: usize,
}

impl Shell {
    pub fn artist_pick_blocks(&mut self) -> Vec<Block> {
        match self.library.as_ref().and_then(|l| l.artist_picks()) {
            Some(offer) => vec![Shell::plain_block(move |this, layout, window, cx| this.render_artist_pick(&offer, layout, window, cx))],
            None => Vec::new(),
        }
    }

    fn render_artist_pick(&mut self, offer: &Arc<Vec<u32>>, layout: &Layout, _window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let t = self.theme;
        let m = PageMetrics::of(layout);
        let tile = PICK_PHOTO + 2.0 * (PICK_RING + PICK_RING_GAP);
        let (columns, width) = crate::pages::grid_fit((self.grid_width(layout) - 2.0 * PICK_CARD_PAD).max(tile), tile, PICK_GAP);
        let wanted = PICK_PAGE * self.artist_pick.pages.max(1);
        let shown = wanted.div_ceil(columns) * columns;
        let query = self.artist_pick.query.trim().to_string();
        let searching = !query.is_empty();
        let pinned: Vec<u32> = self.artist_pick.pinned.iter().filter_map(|id| self.artists.iter().position(|a| a.id == *id)).map(|i| i as u32).collect();
        let artists: Vec<u32> = if searching {
            self.search_artists(&query)
        } else {
            pinned.iter().copied().chain(offer.iter().copied().filter(|i| !pinned.contains(i)).take(shown.saturating_sub(pinned.len()))).collect()
        };
        let picked = self.artist_pick.picked.len();
        let note: String = match picked {
            0 => tr("They shape your mixes, For You and Autoplay until you've played more.").to_string(),
            n if n < PICK_SUGGEST => trn("{count} picked. A few more make better mixes.", "{count} picked. A few more make better mixes.", n),
            n => trn("{count} picked. Done starts your mixes from them.", "{count} picked. Done starts your mixes from them.", n),
        };
        let heading = div()
            .flex()
            .flex_col()
            .flex_grow(1.0)
            .flex_shrink(1.0)
            .flex_basis(t.s(PICK_HEAD_MIN))
            .min_w(px(0.0))
            .child(self.section_title(tr("Pick a few artists you like").into(), None, cx))
            .child(div().mt(t.s(2.0)).text_size(t.text(TEXT_SM)).text_color(t.t2()).child(note));
        let later = glass_action(&t, "pick-later").child(tr("Not now")).stop(&t).on_click(cx.listener(|this, _, _, cx| {
            if let Some(l) = this.library.as_ref() {
                l.artist_picks_later();
            }
            this.artist_pick = ArtistPickUi::default();
            this.invalidate_page();
            cx.notify();
        }));
        let done = primary_action(&t, "pick-done", picked > 0).child(tr("Done")).stop(&t).on_click(cx.listener(|this, _, _, cx| this.artist_picks_done(cx)));
        let value = self.artist_pick.query.clone();
        let line = self.field_line(&TextTarget::ArtistPick, &value, tr("Search Artists"), "pick-find-text", t.text(TEXT_MD));
        let clear = self.search_clear(TextTarget::ArtistPick, "pick-find-clear", &value, crate::ui::SearchSize::Toolbar.clear(), cx);
        let focused = self.focused_target() == Some(TextTarget::ArtistPick);
        let main_tokens = f32::from(layout.main_width) / t.token_scale();
        let search = crate::ui::search_field(&t, "pick-find", crate::ui::SearchSize::Toolbar, crate::ui::SearchWidth::Fixed(crate::ui::pill_search_width(main_tokens)), focused, line, clear)
            .on_click(cx.listener(|this, _, _, cx| this.focus_field(TextTarget::ArtistPick, cx)));
        let head = div()
            .flex()
            .flex_row()
            .flex_wrap()
            .items_center()
            .gap_x(t.s(DIALOG_ACTIONS_GAP))
            .gap_y(t.s(SHELF_HEAD_GAP))
            .child(heading)
            .child(div().flex().flex_row().items_center().gap(t.s(DIALOG_ACTIONS_GAP)).child(search).child(later).child(done));
        let mut card = div()
            .mx(t.s(m.gutter))
            .p(t.s(PICK_CARD_PAD))
            .rounded(t.s(R_LG))
            .bg(t.panel())
            .flex()
            .flex_col()
            .gap(t.s(SHELF_HEAD_GAP))
            .child(head);
        if searching && artists.is_empty() {
            card = card.child(div().text_size(t.text(TEXT_MD)).text_color(t.t2()).child(tr("No matches")));
        } else {
            let mut grid = div().flex().flex_col().gap(t.s(PICK_GAP));
            for row in artists.chunks(columns) {
                let mut line = div().flex().flex_row().items_start().gap(t.s(PICK_GAP));
                for index in row {
                    line = line.child(self.render_pick_tile(*index, width, layout, cx));
                }
                grid = grid.child(line);
            }
            card = card.child(grid);
        }
        if !searching && offer.len() > shown {
            let more = glass_action(&t, "pick-more").child(tr("Show More")).stop(&t).on_click(cx.listener(|this, _, _, cx| {
                this.artist_pick.pages = this.artist_pick.pages.max(1) + 1;
                this.invalidate_page();
                cx.notify();
            }));
            card = card.child(div().flex().justify_center().child(more));
        }
        card.into_any_element()
    }

    fn render_pick_tile(&mut self, index: u32, width: f32, layout: &Layout, cx: &mut Context<Self>) -> AnyElement {
        let t = self.theme;
        let Some(artist) = self.artists.get(index as usize).cloned() else { return div().into_any_element() };
        let picked = self.artist_pick.picked.contains(&artist.id);
        let photo = width - 2.0 * (PICK_RING + PICK_RING_GAP);
        let art = self.artwork(artist.image.as_ref(), "user-fill", photo, ArtShape::Circle, layout);
        let check = div()
            .absolute()
            .right(t.s(photo * PICK_CHECK_INSET - PICK_RING_GAP))
            .bottom(t.s(photo * PICK_CHECK_INSET - PICK_RING_GAP))
            .size(t.s(PICK_CHECK + 2.0 * PICK_RING_GAP))
            .rounded_full()
            .bg(t.panel())
            .flex()
            .items_center()
            .justify_center()
            .child(
                div()
                    .size(t.s(PICK_CHECK))
                    .rounded_full()
                    .bg(t.accent_hsla())
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(crate::ui::icon(&t, "check-bold", PICK_CHECK_GLYPH, t.on_accent.hsla(1.0))),
            );
        let ring = div()
            .relative()
            .flex_none()
            .p(t.s(PICK_RING + PICK_RING_GAP))
            .rounded_full()
            .when(picked, |d| d.border(t.s(PICK_RING)).border_color(t.accent_hsla()).p(t.s(PICK_RING_GAP)))
            .child(art)
            .when(picked, |d| d.child(check));
        let name: SharedString = artist.name.clone();
        div()
            .id(("pick", index as usize))
            .flex()
            .flex_col()
            .items_center()
            .flex_none()
            .w(t.s(width))
            .line_height(relative(1.3))
            .child(ring)
            .child(
                div()
                    .id("name")
                    .mt(t.s(CARD_TEXT_GAP))
                    .w_full()
                    .text_center()
                    .truncate()
                    .text_size(t.text(TEXT_MD))
                    .font_weight(if picked { FontWeight::SEMIBOLD } else { FontWeight::MEDIUM })
                    .text_color(if picked { t.t_em() } else { t.t1() })
                    .child(name.clone())
                    .full_text_tip(&t, name),
            )
            .stop(&t)
            .on_click(cx.listener(move |this, _, _, cx| this.toggle_artist_pick(index, cx)))
            .into_any_element()
    }

    fn toggle_artist_pick(&mut self, index: u32, cx: &mut Context<Self>) {
        let Some(id) = self.artists.get(index as usize).map(|a| a.id.clone()) else { return };
        let ui = &mut self.artist_pick;
        if let Some(at) = ui.picked.iter().position(|i| *i == id) {
            ui.picked.remove(at);
        } else {
            ui.picked.push(id.clone());
            let searching = !ui.query.trim().is_empty();
            let in_grid = self.library.as_ref().and_then(|l| l.artist_picks()).is_some_and(|offer| offer.iter().take(PICK_PAGE * ui.pages.max(1)).any(|i| *i == index));
            if searching && !in_grid && !ui.pinned.contains(&id) {
                ui.pinned.push(id);
            }
        }
        cx.notify();
    }

    fn artist_picks_done(&mut self, cx: &mut Context<Self>) {
        let ids: Vec<String> = self.artist_pick.picked.iter().map(|id| id.to_string()).collect();
        if ids.is_empty() {
            return;
        }
        if let Some(l) = self.library.as_ref() {
            l.save_artist_picks(&ids);
        }
        self.artist_pick = ArtistPickUi::default();
        self.invalidate_page();
        self.show_toast(tr("Your mixes are on the way"), cx);
    }
}
