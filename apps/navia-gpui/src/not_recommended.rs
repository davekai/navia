
use gpui::prelude::*;
use gpui::{AnyElement, Context, FontWeight, MouseButton, SharedString, Window, div, px};
use navia_core::library::not_recommended::NotRecommendedKind;

use crate::focus::FocusStop;
use crate::i18n::{fmt_int, tr, trf};
use crate::shell::Shell;
use crate::theme::size::*;
use crate::ui::FullTextTip;
use crate::ui_controls::{DialogButton, dialog_button, small_glass_action};
use crate::view_menu::MenuRow;
use crate::view_settings::{ClickHandler, SettingRow};

impl Shell {
    pub fn load_not_recommended(&mut self) {
        self.not_recommended = self.core.as_ref().and_then(|c| c.lib.db.not_recommended().ok()).unwrap_or_default();
    }

    fn is_not_recommended(&self, kind: NotRecommendedKind, id: &str) -> bool {
        self.not_recommended.iter().any(|e| e.kind == kind && e.id == id)
    }

    pub fn not_recommended_song_row(&self, id: SharedString, title: SharedString) -> Option<MenuRow> {
        self.not_recommended_row(NotRecommendedKind::Song, id, title.clone(), tr("Suggest Less").into())
    }

    pub fn not_recommended_artist_row(&self, id: SharedString, name: SharedString) -> Option<MenuRow> {
        let label = tr("Suggest Less").into();
        self.not_recommended_row(NotRecommendedKind::Artist, id, name, label)
    }

    fn not_recommended_row(&self, kind: NotRecommendedKind, id: SharedString, name: SharedString, label: SharedString) -> Option<MenuRow> {
        self.core.as_ref()?;
        let on = self.is_not_recommended(kind, &id);
        Some(MenuRow::check(label, on, move |this, cx| this.toggle_recommending(kind, id.clone(), name.clone(), cx)).with_icon("thumbs-down-regular"))
    }

    pub fn toggle_recommending(&mut self, kind: NotRecommendedKind, id: SharedString, name: SharedString, cx: &mut Context<Self>) {
        if self.is_not_recommended(kind, &id) {
            self.allow_recommending(kind, id, cx);
            return;
        }
        self.change_recommending(kind, id.clone(), true, cx, move |this, cx| {
            let text = match kind {
                NotRecommendedKind::Song => trf("You'll hear less of “{name}”", &[("name", &name)]),
                NotRecommendedKind::Artist => trf("You'll hear less of {name}", &[("name", &name)]),
            };
            let undo = id.clone();
            this.show_toast_action(text, tr("Undo"), move |this, cx| this.allow_recommending(kind, undo.clone(), cx), cx);
        });
    }

    pub fn allow_recommending(&mut self, kind: NotRecommendedKind, id: SharedString, cx: &mut Context<Self>) {
        self.change_recommending(kind, id, false, cx, |_, _| {});
    }

    fn change_recommending(&mut self, kind: NotRecommendedKind, id: SharedString, add: bool, cx: &mut Context<Self>, done: impl FnOnce(&mut Shell, &mut Context<Shell>) + 'static) {
        let Some(db) = self.core.as_ref().map(|c| c.lib.db.clone()) else { return };
        let job = cx.background_executor().spawn(async move {
            let changed = if add { db.dont_recommend(kind, &id) } else { db.allow_recommending(kind, &id) };
            changed.unwrap_or_else(|e| {
                eprintln!("navia: couldn't change what isn't recommended: {e}");
                false
            })
        });
        cx.spawn(async move |this, cx| {
            let changed = job.await;
            let _ = this.update(cx, |this, cx| {
                this.load_not_recommended();
                if changed {
                    this.recommendations_changed(cx);
                    done(this, cx);
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn recommendations_changed(&mut self, cx: &mut Context<Self>) {
        if let Some(library) = self.library.as_ref() {
            library.recommendations_changed();
        }
        if self.prefs.autoplay && self.player.station.is_none() && self.player.auto_tail > 0
            && let Some(core) = self.core.as_mut()
        {
            let edits = core.pq.drop_other_tail();
            self.queue_edits(edits);
        }
        self.autoplay_update(None, cx);
    }

    pub fn not_recommended_setting(&self, cx: &mut Context<Self>) -> Option<SettingRow> {
        self.core.as_ref()?;
        let t = self.theme;
        let count = self.not_recommended.len();
        let value = (count > 0).then(|| div().text_color(t.t2()).child(fmt_int(count as i64)).into_any_element());
        let open: ClickHandler = Box::new(cx.listener(|this, _, _, cx| {
            this.not_recommended_open = true;
            cx.notify();
        }));
        Some(SettingRow::link(&t, "not-recommended-link", tr("Suggested less"), tr("Songs and artists you asked to hear less of.").into(), value, Some(open)))
    }

    pub fn close_not_recommended(&mut self, cx: &mut Context<Self>) -> bool {
        let open = std::mem::take(&mut self.not_recommended_open);
        if open {
            cx.notify();
        }
        open
    }

    pub fn render_not_recommended(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        if !self.not_recommended_open {
            return None;
        }
        let t = self.theme;
        let head = div()
            .flex()
            .flex_col()
            .gap(t.s(6.0))
            .child(crate::ui::dialog_title(&t, tr("Suggested Less")))
            .child(crate::ui::dialog_text(&t, tr("Navia keeps these out of Autoplay, radio, mixes and Home. You can still play them yourself.")));
        let mut body = div().id("not-recommended-body").flex_1().min_h(px(0.0)).mx(-t.s(DIALOG_PAD)).px(t.s(DIALOG_PAD)).pb(t.s(DIALOG_GAP)).overflow_y_scroll().flex().flex_col();
        if self.not_recommended.is_empty() {
            body = body.child(self.empty_state("thumbs-down-regular", tr("Nothing here"), tr("Choose Suggest Less in a song's or an artist's menu."), true));
        }
        for (i, entry) in self.not_recommended.iter().enumerate() {
            let (kind, id) = (entry.kind, SharedString::from(entry.id.clone()));
            let sub: SharedString = match kind {
                NotRecommendedKind::Song => entry.artist.clone().into(),
                NotRecommendedKind::Artist => tr("Artist").into(),
            };
            let name = SharedString::from(entry.name.clone());
            let remove = small_glass_action(&t, ("not-recommended-remove", i))
                .child(tr("Remove"))
                .stop(&t)
                .on_click(cx.listener(move |this, _, _, cx| this.allow_recommending(kind, id.clone(), cx)));
            let text = div()
                .flex_1()
                .min_w(px(0.0))
                .flex()
                .flex_col()
                .gap(t.s(1.0))
                .child(div().id(("not-recommended-name", i)).truncate().font_weight(FontWeight::MEDIUM).text_color(t.t1()).child(name.clone()).full_text_tip(&t, name))
                .child(div().truncate().text_size(t.text(TEXT_SM)).text_color(t.t2()).child(sub));
            body = body.child(div().flex().flex_row().items_center().gap(t.s(16.0)).py(t.s(INFO_ROW_PAD_Y)).when(i > 0, |d| d.border_t_1().border_color(t.line())).child(text).child(remove));
        }
        let done = dialog_button(&t, "not-recommended-done", DialogButton::Primary, true)
            .child(tr("Done"))
            .stop_top(&t)
            .on_click(cx.listener(|this, _, _, cx| {
                this.close_not_recommended(cx);
            }));
        Some(
            crate::ui::dialog_scrim(&t, "not-recommended-scrim")
                .on_mouse_down(MouseButton::Left, cx.listener(|this, _, _, cx| {
                    this.close_not_recommended(cx);
                }))
                .child(crate::ui::dialog_sheet(&t, "not-recommended", window.viewport_size().height).child(head).child(body).child(crate::ui::dialog_sheet_actions(&t).child(done)))
                .into_any_element(),
        )
    }
}
