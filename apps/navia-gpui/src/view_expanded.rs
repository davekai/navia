//! The expanded player. It fills the whole window, sidebar included, over a baked backdrop.

use gpui::prelude::*;
use crate::focus::FocusStop;
use gpui::{AnyElement, Context, div, px};
use navia_core::apple_music::fit::TallFit;

use crate::color::{glow_scrim_alpha, player_fg, player_fg_dim};
use crate::persist::DockView;
use crate::shell::{Layout, Shell};
use crate::theme::{motion, size::*};
use crate::view_window_buttons::Side;

/// how far the player has moved aside for lyrics or the queue, 0 to 1.
pub const SPLIT: &str = "expanded-split";
/// how far the cover has grown for a tall loop, 0 to 1.
pub const COVER_GROWN: &str = "expanded-tall";

impl Shell {
    pub fn render_expanded(&mut self, layout: &Layout, cx: &mut Context<Self>) -> AnyElement {
        let t = self.theme;
        let Some(song) = self.current_song().cloned() else { return div().into_any_element() };
        let tint = self.tint();
        let fg: gpui::Hsla = player_fg(tint).hsla(1.0);
        let dim: gpui::Hsla = player_fg_dim(tint).hsla(1.0);
        // The text scrim is as dark as the brightest baked pixel under the controls needs. It uses last frame's bounds,
        // and a change redraws.
        let [root_b, controls_b] = *self.expanded_controls.borrow();
        let scrim = self.expanded_peaks.as_ref().filter(|_| self.expanded_bg.is_some()).map_or(0.0, |grid| {
            let s = layout.scale;
            let (x0, y0) = (f32::from(controls_b.origin.x - root_b.origin.x) * s, f32::from(controls_b.origin.y - root_b.origin.y) * s);
            glow_scrim_alpha(grid.max_in(x0, y0, x0 + f32::from(controls_b.size.width) * s, y0 + f32::from(controls_b.size.height) * s), tint)
        });
        let head_extra = self.expanded_peaks.as_ref().filter(|_| self.expanded_bg.is_some()).map_or(0.0, |grid| {
            let s = layout.scale;
            let peak = grid.max_in(0.0, 0.0, f32::from(layout.viewport.width) * s, f32::from(t.s(TOPBAR_H)) * s);
            crate::color::head_shade_alpha(peak, fg, 0.0)
        });
        // the last song's colors stay until the new ones are here, which fade in over them.
        let (bg, bg_ticker) = crate::ui::swap("expanded-bg", &self.expanded_bg.as_ref().map(|(album, ..)| album.clone()), motion::MOTION_REVEAL);
        if bg.leaving.is_none() {
            let gone = self.expanded_bg_before.take().map(|(_, image)| image);
            self.retire_images(gone);
        }
        let backdrops: Vec<_> = self.expanded_bg_before.iter().map(|(_, image)| (image.clone(), 1.0)).chain(self.expanded_bg.iter().map(|(_, _, _, image)| (image.clone(), bg.shown))).collect();
        // CSS vw units inside the page zoom, as a fraction of the real window width in tokens.
        let vw = f32::from(layout.viewport.width);
        let side_pad = (vw * 0.0825).clamp(36.0, 132.0);
        let gap = (vw * 0.12).clamp(36.0, 193.0);
        let view = self.shown_view();
        let solo = view == DockView::Artwork;
        if !solo {
            self.expanded_panel = view;
        }
        let (split, split_ticker) = crate::ui::ease_to(SPLIT, !solo, motion::PANEL_SLIDE, motion::EASE);
        let panel_on = split > 0.0;
        if !panel_on {
            crate::ui::view_swap("expanded-view", &None::<DockView>);
        }

        let between = |from: f32, to: f32| from + (to - from) * split;
        let col_w = between(420.0, 412.0);
        // Wide windows put the player left and lyrics or queue right. The 820px breakpoint is in window pixels. Narrow
        // windows stack, and the panel takes the rest.
        let stacked = panel_on && vw <= 820.0;
        let vh_tokens = f32::from(layout.viewport.height) / t.token_scale();
        let controls_h = f32::from(controls_b.size.height) / t.token_scale();
        // the tall loop takes what the window has between the top bar and the bottom edge.
        let tall_h = (vh_tokens - TOPBAR_H - EXPANDED_EDGE - controls_h).min(col_w * COVER_TALL_RATIO).max(col_w);
        let cover = self.expanded_cover(&song.album_id, col_w, tall_h, !stacked, layout, cx);
        let centered_top = (vh_tokens - cover.height - controls_h) / 2.0;
        let drop = (TOPBAR_H - centered_top).max(0.0) * cover.grown;
        // alone it's in the middle, beside a panel at the left. stacked it sits at the top, so it moves there from the middle.
        let alone_x = (layout.tokens_w - col_w) / 2.0;
        let (shift_x, shift_y) = if stacked { ((alone_x - STACKED_X) * (1.0 - split), (centered_top + drop - STACKED_TOP) * (1.0 - split)) } else { (0.0, drop) };
        let (art_el, has_video) = (cover.element, cover.has_video);
        let player_col = div()
            .flex()
            .flex_col()
            .flex_none()
            .relative()
            .left(t.s(shift_x))
            .top(t.s(shift_y))
            .w(t.s(col_w))
            .text_color(fg)
            .child(art_el)
            .child(
                div()
                    .relative()
                    .child(bounds_slot(self.expanded_controls.clone(), 1))
                    // A blurred black box past the controls at the sides and below.
                    .when(scrim > 0.0, |d| {
                        d.child(crate::ui::blurred_fill(gpui::black().opacity(scrim), t.s(GLOW_SCRIM_REACH), t.s(GLOW_SCRIM_BLUR)).top(px(0.0)).bottom(t.s(-GLOW_SCRIM_REACH)).left(t.s(-GLOW_SCRIM_REACH)).right(t.s(-GLOW_SCRIM_REACH)))
                    })
                    .child(div().pt(t.s(22.0)).when_some(self.render_player_chip(false, dim, fg, cx), |d, offer| d.child(offer)).child(self.render_meta_row(&song, fg, dim, crate::ui::Feel::PLAYER, cx)))
                    .child(self.render_scrubber(crate::view_dock::ScrubVariant::Stacked, t.player_track(), fg, dim, crate::ui::Feel::PLAYER, cx))
                    .child(self.render_transport(fg, crate::ui::Feel::PLAYER, cx))
                    .child(self.render_volume_row(dim, fg, crate::ui::Feel::PLAYER, cx)),
            );

        let mut layout_row = if stacked {
            div().relative().flex_1().min_h(px(0.0)).flex().flex_col().items_start().gap(t.s(18.0)).pt(t.s(STACKED_TOP)).px(t.s(STACKED_X)).pb(t.s(20.0)).child(player_col)
        } else {
            div().relative().flex_1().min_h(px(0.0)).flex().flex_row().items_center().pl(t.s(between(alone_x, side_pad))).child(player_col)
        };
        layout_row = layout_row.child(split_ticker);
        if panel_on {
            let view = self.expanded_panel;
            let tokens_w = layout.tokens_w;
            let room = (tokens_w - side_pad * 2.0 - gap - 412.0).max(0.0);
            // The panel's width, so lyrics wrap at the right measure.
            let panel_tokens = if stacked { tokens_w - STACKED_X * 2.0 } else { room.max(240.0) };
            let top_inset = px(0.0);
            let mut panel_of = |this: &mut Self, view: DockView| -> AnyElement {
                match view {
                    DockView::Lyrics => this.render_lyrics_panel(true, t.s(panel_tokens), top_inset, layout, cx),
                    _ => this.render_queue_panel(top_inset, layout.scale, cx),
                }
            };
            // coming from the artwork alone the panel slides in instead, so there's nothing to cross-fade from.
            let (swap, swap_ticker) = crate::ui::view_swap("expanded-view", &Some(view));
            let (shown, leaving) = match swap.leaving {
                Some(Some(old)) => (swap.shown, Some(old)),
                _ => (1.0, None),
            };
            let mut panel = div().relative().size_full().child(swap_ticker);
            if let Some(old) = leaving {
                panel = panel.child(crate::ui::swap_layer(panel_of(self, old), shown, false));
            }
            let panel = panel.child(crate::ui::swap_layer(panel_of(self, view), shown, true));
            let area = if stacked {
                let switcher = self.render_view_switcher(SWITCHER_CELL_W, fg, cx);
                let switcher = self.with_lyric_layer_button(switcher, cx);
                div()
                    .id("stacked-panel")
                    .relative()
                    .w_full()
                    .h(t.s((vh_tokens * 0.42).max(160.0)))
                    .opacity(split)
                    .flex()
                    .flex_col()
                    .child(div().flex().flex_row().justify_center().mb(t.s(10.0)).child(switcher))
                    .child(div().relative().flex_1().min_h(px(0.0)).child(panel))
            } else {
                // it moves with the player, keeping its gap, and fades on the way.
                div()
                    .id("side-panel")
                    .absolute()
                    .top(px(0.0))
                    .bottom(px(0.0))
                    .left(t.s(between(alone_x, side_pad) + col_w + gap))
                    .w(t.s(room))
                    .pt(t.s(EXPANDED_PANEL_TOP))
                    .pb(t.s(EXPANDED_EDGE))
                    .opacity(split)
                    .child(panel)
            };
            layout_row = layout_row.child(area);
        }

        let close = crate::ui::player_button(&t, "collapse", crate::i18n::tr("Collapse player"), "nv-collapse", 24.0, t.t_on_art(), t.t_on_art(), crate::ui::Feel::PLAYER)
            .occlude()
            .stop(&t).on_click(cx.listener(|this, _, _, cx| {
                this.expanded = false;
                cx.notify();
            }));

        let cover_video = has_video.then(|| {
            let on = self.prefs.expanded_video;
            let (label, glyph) = if on { (crate::i18n::tr("Show cover"), "nv-video-fill") } else { (crate::i18n::tr("Show video"), "nv-video") };
            crate::ui::player_button_fading(&t, "cover-video", label, glyph, 24.0, t.t_on_art(), t.t_on_art(), crate::ui::Feel::PLAYER).occlude().stop(&t).on_click(cx.listener(|this, _, _, cx| {
                this.prefs.expanded_video = !this.prefs.expanded_video;
                this.prefs.save();
                cx.notify();
            }))
        });

        let switcher = (!stacked).then(|| {
            let switcher = self.render_view_switcher(SWITCHER_CELL_W, fg, cx);
            let switcher = self.with_lyric_layer_button(switcher, cx);
            div().absolute().top(px(0.0)).left(px(0.0)).right(px(0.0)).h(t.s(TOPBAR_H)).flex().flex_row().justify_center().items_center().child(switcher)
        });
        let right_edge = if self.has_window_buttons(Side::Right) { WINDOW_CORNER_GAP } else { 32.0 };
        let top_right = div()
            .absolute()
            .top(px(0.0))
            .h(t.s(TOPBAR_H))
            .right(t.s(right_edge))
            .flex()
            .flex_row()
            .items_center()
            .gap(t.s(12.0))
            .children(cover_video)
            .child(close)
            .child(self.render_window_buttons(Side::Right, true));
        let top_left = div().absolute().top(px(0.0)).h(t.s(TOPBAR_H)).left(t.s(WINDOW_CORNER_GAP)).flex().flex_row().items_center().child(self.render_window_buttons(Side::Left, true));
        let top_strip = div().absolute().top(px(0.0)).left(px(0.0)).right(px(0.0)).h(t.s(TOPBAR_H)).map(|d| Shell::drag_area(d, cx));

        let corners = self.edge.corners;
        let wash = self.render_duet_wash(false, layout.viewport, corners);
        crate::chrome::round_corners(div().id("expanded-player").absolute().inset_0().occlude().flex().flex_col().bg(gpui::rgb(crate::theme::EXPANDED_BG)).child(bounds_slot(self.expanded_controls.clone(), 0)), corners)
            .child(bg_ticker)
            .children(backdrops.into_iter().map(|(image, shown)| crate::chrome::round_corners(crate::ui::image(image).absolute().inset_0().size_full(), corners).opacity(shown)))
            .children(wash)
            .child(layout_row)
            .when(head_extra > 0.0, |d| d.child(crate::ui::head_shade(&t, None, head_extra)))
            .child(top_strip)
            .child(top_left)
            .children(switcher)
            .child(top_right)
            .into_any_element()
    }

    /// the cover `col_w` wide: the album's art, and over it its loop video when that's chosen, square or grown to
    /// `tall_h`, which needs `roomy`. a click on the loop switches between the two, as `CoverMorph` says, once the other
    /// one's picture is up at the same moment of the loop. another album's loop fades in over the one before it, or over
    /// the art, and a song without one shrinks back to its square cover.
    fn expanded_cover(&mut self, album: &gpui::SharedString, col_w: f32, tall_h: f32, roomy: bool, layout: &Layout, cx: &mut Context<Self>) -> ExpandedCover {
        let t = self.theme;
        let art_px = (f32::from(t.s(420.0)) * layout.scale).round() as u32;
        let side = art_px as f32;
        let tall_box = side * COVER_TALL_RATIO;
        let can_grow = roomy && tall_h > col_w;
        let pick_tall = can_grow && self.prefs.expanded_video_tall;
        let tall_video = if pick_tall { self.album_motion(album, side, tall_box, true) } else { None };
        let on = self.prefs.expanded_video;
        // known before the video is here, so the button and the cover's height are right on the first frame.
        let known = self.album_motion_known(album, side);
        // the square one stands in for a tall one only once there's none.
        let square = !(pick_tall && known.tall);
        let video = tall_video.or_else(|| square.then(|| self.album_motion(album, side, side, false)).flatten());
        let has_video = known.shows || video.is_some();
        let grows = on && can_grow && known.tall;

        // what plays stays, unless another shape or a sharper variant comes.
        let before = self.expanded_loop.take().filter(|l| on && l.album == *album);
        let next = video.filter(|_| on).map(|video| match &before {
            Some(l) if l.tall() == (video.height > video.width) && l.video.width >= video.width => l.clone(),
            _ => CoverLoop { album: album.clone(), video },
        });
        let look = crate::motion_video::MotionLook { with_song: true, ..Default::default() };
        let key = next.as_ref().map(CoverLoop::key).unwrap_or_default();
        let beside = before.as_ref().map(CoverLoop::key).filter(|shown| *shown != key);
        let incoming = next.as_ref().and_then(|next| self.motion_video_beside(&key, &next.video, look, beside.as_deref(), cx));
        self.expanded_loop = if incoming.is_some() && self.motion_ready(&key, cx) { next } else { before };
        let shown_loop = self.expanded_loop.as_ref().map(|l| (l.album.clone(), l.tall()));
        let (loops, loop_ticker) = crate::ui::swap("expanded-loop", &shown_loop, motion::MOTION_REVEAL);
        let album_of = |shown: &Option<(gpui::SharedString, bool)>| shown.as_ref().map(|(album, _)| album.clone());
        // the album's other shape isn't faded from, the growing cover changes over to it.
        let leaving = loops.leaving.clone().filter(|left| album_of(left) != album_of(&shown_loop));
        let fade = if leaving.is_some() { loops.shown } else { 1.0 };
        // grown for the tall loop once its picture is up, and covers what was there, so it never opens over nothing. before
        // any is up it stays as it is, or opens in the chosen shape.
        let up = shown_loop.as_ref().filter(|_| leaving.is_none()).map(|(_, tall)| *tall);
        let shape = up.unwrap_or_else(|| crate::animation::target(COVER_GROWN).map_or(pick_tall, |to| to > 0.0));
        let (grown, growing) = crate::ui::eased(COVER_GROWN, grows && shape, motion::MOTION_REVEAL, motion::EASE);
        let grow_ticker = crate::ui::ease_ticker(COVER_GROWN);
        let height = col_w + (tall_h - col_w) * grown;

        let (art, art_ticker) = crate::ui::swap("expanded-art", album, motion::SONG_FADE);
        // the art keeps its size while the frame moves, under the loop the frame moves for.
        let art_h = if grown < 1.0 { col_w } else { height };
        let still = |this: &mut Self, album: &gpui::SharedString, shown: f32, cx: &mut Context<Self>| -> AnyElement {
            let cover = this.thumb_faded(album, art_px);
            let layer = div().absolute().left_0().top(t.s((height - art_h) / 2.0)).w_full().h(t.s(art_h)).rounded(t.s(R_LG)).opacity(shown);
            match (this.moving_cover(album, art_px, "full", Some(t.s(R_LG)), cx), cover) {
                (Some(view), _) => layer.child(view),
                (None, Some((image, fade))) => layer.child(crate::ui::image(image).size_full().rounded(t.s(R_LG)).opacity(fade)),
                (None, None) => layer.bg(t.on_art_placeholder()),
            }
            .into_any_element()
        };
        let old_art = art.leaving.as_ref().map(|old| still(self, old, 1.0, cx));
        let new_art = still(self, album, art.shown, cx);

        let mut videos: Vec<AnyElement> = Vec::new();
        let morph = CoverMorph { width: col_w, height, grown, fit: known.fit };
        // `place` from the middle of the cover, each loop at least as tall as its own shape.
        let layer = |element: AnyElement, tall: bool, place: CoverPlace| {
            let own = col_w * if tall { COVER_TALL_RATIO } else { 1.0 };
            let (w, h) = (col_w * place.scale, if growing { own } else { own.max(height) } * place.scale);
            let (left, top) = ((col_w - w) / 2.0 + place.x, (height - h) / 2.0 + place.y);
            div().absolute().left(t.s(left)).top(t.s(top)).w(t.s(w)).h(t.s(h)).opacity(place.opacity).child(element).into_any_element()
        };
        let still_at = |opacity: f32| CoverPlace { scale: 1.0, x: 0.0, y: 0.0, opacity };
        // under the loop taking its place it stays whole, over the cover alone it fades out.
        if let Some(Some((old, tall))) = &leaving
            && let Some(element) = self.motion_held(&loop_key(old, *tall), cx)
        {
            videos.push(layer(element, *tall, still_at(if shown_loop.is_some() { 1.0 } else { 1.0 - loops.shown })));
        }
        let (showing, waiting) = match &shown_loop {
            Some((album, tall)) if loop_key(album, *tall) == key => (incoming, None),
            Some((album, tall)) => (self.motion_held(&loop_key(album, *tall), cx), incoming),
            None => (None, incoming),
        };
        if let (Some(element), Some((album, tall))) = (showing, &shown_loop) {
            let other = if growing && fade >= 1.0 { self.motion_held(&loop_key(album, !tall), cx) } else { None };
            match other {
                Some(other) => {
                    let mut both = [(element, *tall), (other, !tall)];
                    both.sort_by_key(|(_, tall)| morph.above(*tall));
                    videos.extend(both.map(|(element, tall)| layer(element, tall, morph.place(tall))));
                }
                None => videos.push(layer(element, *tall, still_at(fade))),
            }
        }
        // asked for before it has a picture too, so it opens.
        videos.extend(waiting.map(|element| layer(element, pick_tall, still_at(0.0))));

        // smaller while paused.
        let (playing, ticker) = crate::ui::ease_to("expanded-cover", self.player.playing, motion::COVER_PAUSE, motion::LYRIC_EASE);
        let element = div()
            .id("expanded-cover")
            .relative()
            .w(t.s(col_w))
            .h(t.s(height))
            .rounded(t.s(R_LG))
            .shadow(vec![crate::ui::shadow_player_art(&t)])
            .paint_scale(COVER_PAUSED_SCALE + (1.0 - COVER_PAUSED_SCALE) * playing)
            .children([ticker, loop_ticker, grow_ticker, art_ticker])
            .children(old_art)
            .child(new_art)
            .child(div().absolute().inset_0().rounded(t.s(R_LG)).overflow_hidden().children(videos))
            .when(grows && shown_loop.is_some(), |d| {
                d.stop(&t).on_click(cx.listener(|this, _, _, cx| {
                    this.prefs.expanded_video_tall = !this.prefs.expanded_video_tall;
                    this.prefs.save();
                    cx.notify();
                }))
            })
            .into_any_element();
        ExpandedCover { element, height, grown, has_video }
    }
}

#[derive(Clone)]
pub struct CoverLoop {
    album: gpui::SharedString,
    video: navia_core::apple_music::art::MotionVideo,
}

impl CoverLoop {
    fn tall(&self) -> bool {
        self.video.height > self.video.width
    }

    fn key(&self) -> String {
        loop_key(&self.album, self.tall())
    }
}

/// a loop's player's place, one for each shape, so both show while the cover changes from one to the other.
fn loop_key(album: &str, tall: bool) -> String {
    format!("{}:{album}", if tall { "full-tall" } else { "full" })
}

/// where an album's two loops are drawn while the cover grows from one to the other. the same picture stays in place: both
/// follow the spot where they match, and the frame only shows more of it. two different pictures keep their own sizes and
/// cross-fade.
struct CoverMorph {
    width: f32,
    height: f32,
    grown: f32,
    fit: Option<TallFit>,
}

/// a loop's size against its own, its move from the middle of the cover, and its opacity.
#[derive(Clone, Copy, Debug)]
struct CoverPlace {
    scale: f32,
    x: f32,
    y: f32,
    opacity: f32,
}

impl CoverMorph {
    fn matched(&self) -> f32 {
        self.fit.map_or(1.0, |fit| fit.scale as f32 / 1000.0)
    }

    /// the tall one is cut from the square one, so the square one fills the frame and the tall one fades in over it. else
    /// the tall one fills it and the square one fades away.
    fn square_fills(&self) -> bool {
        self.matched() < COVER_FIT_WHOLE
    }

    fn above(&self, tall: bool) -> bool {
        tall == self.square_fills()
    }

    fn place(&self, tall: bool) -> CoverPlace {
        let (grown, matched) = (self.grown, self.matched());
        let fade = (grown / COVER_FADE_SHARE).min(1.0);
        let scale = matched + (1.0 - matched) * grown;
        let shift = |thousandths: i32| thousandths as f32 / 1000.0 * self.width;
        let (shift_x, shift_y) = self.fit.map_or((0.0, 0.0), |fit| (shift(fit.x), shift(fit.y)));
        let left = 1.0 - grown;
        let (x, y) = (shift_x * left, shift_y * left);
        // the one underneath is drawn large enough to reach every edge of the frame from where it's moved to.
        if tall {
            let reach = |frame: f32, own: f32, by: f32| (frame + 2.0 * by.abs()) / own;
            let least = reach(self.width, self.width, x).max(reach(self.height, self.width * COVER_TALL_RATIO, y));
            return CoverPlace { scale: if self.square_fills() { scale } else { scale.max(least) }, x, y, opacity: if self.square_fills() { fade } else { 1.0 } };
        }
        let reach = |frame: f32, shift: f32| (frame - 2.0 * shift.abs() * left) / (self.width - 2.0 * shift.abs());
        let least = reach(self.width, shift_x).max(reach(self.height, shift_y));
        let drawn = if self.square_fills() { (scale / matched).max(least) } else { scale / matched };
        CoverPlace { scale: drawn, x: x - shift_x * drawn, y: y - shift_y * drawn, opacity: if self.square_fills() { 1.0 } else { 1.0 - fade } }
    }
}

/// the full screen player's cover: its height now, and how far it has grown for a tall loop.
struct ExpandedCover {
    element: AnyElement,
    height: f32,
    grown: f32,
    has_video: bool,
}

/// Keeps one element's bounds in `store[slot]` and redraws when they move, so the scrim follows.
fn bounds_slot(store: std::rc::Rc<std::cell::RefCell<[gpui::Bounds<gpui::Pixels>; 2]>>, slot: usize) -> impl IntoElement {
    gpui::canvas(
        move |bounds, window, _| {
            let mut s = store.borrow_mut();
            if s[slot] != bounds {
                s[slot] = bounds;
                window.refresh();
            }
        },
        |_, _, _, _| {},
    )
    .absolute()
    .inset_0()
}

impl Shell {
    fn with_lyric_layer_button(&mut self, switcher: AnyElement, cx: &mut Context<Self>) -> gpui::Div {
        let t = self.theme;
        let on = self.shown_view() == DockView::Lyrics && !self.lyric_layers().is_empty();
        let (shown, ticker) = crate::ui::ease_to("expanded-layer", on, motion::VIEW_FADE, motion::EASE);
        let button = if shown > 0.0 { self.render_lyric_layer_button(true, cx) } else { None };
        div().relative().occlude().child(switcher).child(ticker).children(button.map(|b| div().absolute().top(px(0.0)).right(t.s(-(SWITCHER_H + SWITCHER_SIDE_GAP))).opacity(shown).child(b)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_changing_cover_keeps_the_picture_in_place_and_is_never_bare() {
        let (width, tall_h) = (400.0, 400.0 * COVER_TALL_RATIO);
        for fit in [None, Some((985, 0, -6)), Some((750, 0, 0)), Some((740, 119, 0)), Some((760, 0, 25)), Some((990, -6, -169))] {
            let fit = fit.map(|(scale, x, y)| TallFit { scale, x, y });
            for step in 0..=20 {
                let grown = step as f32 / 20.0;
                let height = width + (tall_h - width) * grown;
                let morph = CoverMorph { width, height, grown, fit };
                let (tall, square) = (morph.place(true), morph.place(false));
                let (under, own) = if morph.square_fills() { (square, width) } else { (tall, tall_h) };
                assert_eq!(under.opacity, 1.0);
                let spare = 0.001 * width;
                assert!(own * under.scale / 2.0 - under.y.abs() + spare >= height / 2.0 && width * under.scale / 2.0 - under.x.abs() + spare >= width / 2.0, "{fit:?} at {grown}: {under:?}");
                let Some(fit) = fit else { continue };
                let shift = |v: i32| v as f32 / 1000.0 * width * square.scale;
                let apart = (tall.x - square.x - shift(fit.x)).abs().max((tall.y - square.y - shift(fit.y)).abs());
                assert!(apart < 0.5 && (tall.scale / square.scale - fit.scale as f32 / 1000.0).abs() < 0.05, "{fit:?} at {grown}: {tall:?} {square:?}");
            }
        }
    }
}
