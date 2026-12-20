//! moving covers (animated GIF or WebP) for large artwork. each is its own view, so a frame redraws only its slot.

use std::collections::{HashMap, VecDeque};
use std::sync::Arc;
use std::time::Duration;

use gpui::prelude::*;
use gpui::{AnyElement, Context, Entity, Pixels, RenderImage, SharedString, Task, Window};

use crate::shell::Shell;

/// where a cover is drawn, so the same cover in two places gets two views.
pub type AnimKey = (SharedString, u32, &'static str);

pub enum AnimEntry {
    Loading,
    Still { asked: u64 },
    Moving { view: Entity<AnimCover>, asked: u64 },
}

#[derive(Default)]
pub struct AnimCache {
    map: HashMap<AnimKey, AnimEntry>,
}

impl AnimCache {
    pub fn moving(&self) -> usize {
        self.map.values().filter(|entry| matches!(entry, AnimEntry::Moving { .. })).count()
    }
}

/// frames decoded ahead of the one shown. only these, the shown one and the first are held.
const AHEAD: usize = 2;

pub struct AnimCover {
    art: Arc<navia_core::artwork::AnimatedArt>,
    px: u32,
    first: Arc<RenderImage>,
    shown: Arc<RenderImage>,
    delays: Vec<Duration>,
    ix: usize,
    ahead: VecDeque<(usize, Arc<RenderImage>)>,
    decoding: bool,
    /// the next frame was due before it was decoded.
    waiting: bool,
    retired: Vec<Arc<RenderImage>>,
    /// `None` is a circle.
    radius: Option<Pixels>,
    drawn: bool,
    timer: Option<Task<()>>,
}

impl AnimCover {
    fn tick(&mut self, cx: &mut Context<Self>) {
        self.timer = None;
        if !std::mem::replace(&mut self.drawn, false) {
            return;
        }
        let next = (self.ix + 1) % self.delays.len();
        let image = if next == 0 {
            Some(self.first.clone())
        } else {
            self.ahead.iter().position(|(i, _)| *i == next).and_then(|at| self.ahead.remove(at)).map(|(_, image)| image)
        };
        let Some(image) = image else {
            self.waiting = true;
            self.drawn = true;
            self.fetch_ahead(cx);
            return;
        };
        self.waiting = false;
        let old = std::mem::replace(&mut self.shown, image);
        if !Arc::ptr_eq(&old, &self.first) {
            self.retired.push(old);
        }
        self.ix = next;
        self.fetch_ahead(cx);
        cx.notify();
    }

    /// decodes the next frame not yet held, one at a time, off the main thread.
    fn fetch_ahead(&mut self, cx: &mut Context<Self>) {
        let count = self.delays.len();
        if self.decoding || count < 2 {
            return;
        }
        let Some(next) = (1..=AHEAD).map(|step| (self.ix + step) % count).find(|i| *i != 0 && !self.ahead.iter().any(|(held, _)| held == i)) else { return };
        self.decoding = true;
        let (art, px) = (self.art.clone(), self.px);
        cx.spawn(async move |this, cx| {
            let image = cx.background_executor().spawn(async move { art.frame(next).ok().map(|f| crate::art::thumbnail(&f, px)) }).await;
            let _ = this.update(cx, |this, cx| {
                this.decoding = false;
                if let Some(image) = image {
                    this.ahead.push_back((next, image));
                }
                if this.waiting {
                    this.tick(cx);
                } else {
                    this.fetch_ahead(cx);
                }
            });
        })
        .detach();
    }

    /// every image it holds, for the window to drop.
    fn release(&mut self) -> Vec<Arc<RenderImage>> {
        let mut out = std::mem::take(&mut self.retired);
        out.extend(self.ahead.drain(..).map(|(_, image)| image));
        out.push(self.first.clone());
        if !Arc::ptr_eq(&self.shown, &self.first) {
            out.push(self.shown.clone());
        }
        self.timer = None;
        out
    }
}

impl Render for AnimCover {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        for image in self.retired.drain(..) {
            let _ = window.drop_image(image);
        }
        if crate::theme::motion::reduced() {
            self.ix = 0;
            self.shown = self.first.clone();
            self.timer = None;
        } else if self.timer.is_none() && !self.waiting {
            let delay = self.delays[self.ix];
            self.timer = Some(cx.spawn(async move |this, cx| {
                cx.background_executor().timer(delay).await;
                let _ = this.update(cx, |this, cx| this.tick(cx));
            }));
            self.fetch_ahead(cx);
        }
        self.drawn = true;
        let el = crate::ui::image(self.shown.clone()).size_full();
        match self.radius {
            Some(r) => el.rounded(r),
            None => el.rounded_full(),
        }
    }
}

impl Shell {
    /// the moving cover at `px` device pixels, if it moves; until it arrives the caller shows the still image.
    pub fn moving_cover(&mut self, key: &SharedString, px: u32, site: &'static str, radius: Option<Pixels>, cx: &mut Context<Self>) -> Option<AnyElement> {
        if key.is_empty() || crate::low_power::on() {
            return None;
        }
        let frame = self.frame;
        let id: AnimKey = (key.clone(), px, site);
        match self.anim.map.get_mut(&id) {
            Some(AnimEntry::Moving { view, asked }) => {
                *asked = frame;
                return Some(view.clone().into_any_element());
            }
            Some(AnimEntry::Still { asked }) => {
                *asked = frame;
                return None;
            }
            Some(AnimEntry::Loading) => return None,
            None => {}
        }
        let library = self.library.clone()?;
        self.anim.map.insert(id.clone(), AnimEntry::Loading);
        let lookup = key.to_string();
        cx.spawn(async move |this: gpui::WeakEntity<Self>, cx: &mut gpui::AsyncApp| {
            let found = cx
                .background_executor()
                .spawn(async move {
                    let art = library.animated_cover(&lookup, px)?;
                    let delays = art.delays_ms.iter().map(|ms| Duration::from_millis(u64::from(*ms))).collect::<Vec<_>>();
                    let first = crate::art::thumbnail(&art.frame(0).ok()?, px);
                    (delays.len() > 1 && delays.len() == art.frame_count()).then_some((Arc::new(art), first, delays))
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                let asked = this.frame;
                let entry = match found {
                    Some((art, first, delays)) => AnimEntry::Moving {
                        view: cx.new(|_| AnimCover {
                            art,
                            px,
                            shown: first.clone(),
                            first,
                            delays,
                            ix: 0,
                            ahead: VecDeque::new(),
                            decoding: false,
                            waiting: false,
                            retired: Vec::new(),
                            radius,
                            drawn: false,
                            timer: None,
                        }),
                        asked,
                    },
                    None => AnimEntry::Still { asked },
                };
                this.anim.map.insert(id, entry);
                this.notify_visual(cx);
            });
        })
        .detach();
        None
    }

    /// every moving cover's frames, for the hidden release. they come back as their covers are drawn again.
    pub fn release_moving_covers(&mut self, cx: &mut Context<Self>) -> Vec<Arc<RenderImage>> {
        let mut out = Vec::new();
        for (_, entry) in self.anim.map.drain() {
            if let AnimEntry::Moving { view, .. } = entry {
                out.extend(view.update(cx, |v, _| v.release()));
            }
        }
        out
    }

    /// frees the frames of moving covers that weren't drawn in the last full frames.
    pub fn evict_moving_covers(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let frame = self.frame;
        self.anim.map.retain(|_, entry| match entry {
            AnimEntry::Moving { view, asked } if *asked + 2 < frame => {
                for image in view.update(cx, |v, _| v.release()) {
                    let _ = window.drop_image(image);
                }
                false
            }
            // a still answer is cheap to keep, but not forever.
            AnimEntry::Still { asked } => *asked + 600 >= frame,
            _ => true,
        });
    }
}
