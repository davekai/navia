
use std::time::Duration;

use gpui::prelude::*;
use gpui::{AnyElement, Context, Hsla};
use navia_core::audio::sleep::SleepTimer;

use crate::i18n::{n_, tr};
use crate::shell::Shell;
use crate::theme::size::*;
use crate::view_menu::{MenuRow, Submenu};

const MINUTES: [(u32, &str); 4] = [(15, n_("15 Minutes")), (30, n_("30 Minutes")), (45, n_("45 Minutes")), (60, n_("1 Hour"))];

impl Shell {
    pub fn set_sleep_timer(&mut self, timer: Option<SleepTimer>, cx: &mut Context<Self>) {
        if let Some(core) = self.core.as_ref() {
            core.player.set_sleep_timer(timer);
        }
        self.player.sleep = timer;
        if timer.is_some() {
            self.tick_sleep_badge(cx);
        }
        cx.notify();
    }

    pub fn sleep_menu_rows(&self) -> Vec<MenuRow> {
        let now = self.player.sleep;
        let mut rows: Vec<MenuRow> = MINUTES
            .iter()
            .map(|&(minutes, label)| {
                let timer = SleepTimer::minutes(minutes);
                MenuRow::check(tr(label), now == Some(timer), move |this, cx| this.set_sleep_timer(Some(timer), cx))
            })
            .collect();
        if self.player.station.is_none() {
            for (timer, label) in [(SleepTimer::EndOfSong, n_("End of Song")), (SleepTimer::EndOfAlbum, n_("End of Album"))] {
                rows.push(MenuRow::check(tr(label), now == Some(timer), move |this, cx| this.set_sleep_timer(Some(timer), cx)));
            }
        }
        if now.is_some() {
            rows.push(MenuRow::Divider);
            rows.push(MenuRow::plain(tr("Off"), |this, cx| this.set_sleep_timer(None, cx)));
        }
        rows
    }

    pub fn sleep_menu_row(&self) -> MenuRow {
        MenuRow::submenu(tr("Sleep Timer"), "moon-regular", Submenu { lead: Vec::new(), items: self.sleep_menu_rows(), find: None, empty: None })
    }

    pub fn sleep_badge(&mut self, id: &'static str, ink: Hsla, cx: &mut Context<Self>) -> Option<AnyElement> {
        self.player.sleep?;
        let t = self.theme;
        let left = self.core.as_ref().and_then(|c| c.player.sleep_timer()).and_then(|s| s.remaining_ms);
        let badge = crate::ui::player_badge(&t, "moon-regular", ink)
            .id(id)
            .h(t.s(SLEEP_BADGE_H))
            .px(t.s(SLEEP_BADGE_PAD))
            .mx(-t.s(SLEEP_BADGE_PAD))
            .rounded(t.s(R_XS))
            .whitespace_nowrap()
            .opacity(PLAYER_BADGE_REST)
            .hover(|s| s.bg(t.hover()).opacity(1.0))
            .tooltip(crate::ui::tip(&t, tr("Sleep Timer")))
            .children(left.map(|ms| crate::ui::clock_long(ms.div_ceil(1000) as u32)));
        Some(crate::ui::menu_on_press(badge, cx, |this, at, cx| {
            let rows = this.sleep_menu_rows();
            this.open_menu(rows, at, false, cx);
        })
        .into_any_element())
    }

    pub fn tick_sleep_badge(&mut self, cx: &mut Context<Self>) {
        self.sleep_badge_gen += 1;
        let generation = self.sleep_badge_gen;
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(Duration::from_secs(1)).await;
                let going = this
                    .update(cx, |this, cx| {
                        if this.sleep_badge_gen != generation || this.player.sleep.is_none() {
                            return false;
                        }
                        this.notify_position(cx);
                        true
                    })
                    .unwrap_or(false);
                if !going {
                    break;
                }
            }
        })
        .detach();
    }
}
