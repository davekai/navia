
use std::sync::{Arc, OnceLock};

use gpui::prelude::*;
use gpui::{AnyElement, Context, FontWeight, Image, ImageFormat, deferred, div, img, point, px};

use crate::focus::FocusStop;
use crate::i18n::{tr, trf};
use crate::shell::Shell;
use crate::theme::size::*;
use crate::ui::icon;
use crate::ui_controls::{DialogButton, dialog_button};
use crate::updates::UpdateStatus;

const PILL_KEY: &str = "update-pill";

fn app_icon() -> Arc<Image> {
    static ICON: OnceLock<Arc<Image>> = OnceLock::new();
    ICON.get_or_init(|| Arc::new(Image::from_bytes(ImageFormat::Png, include_bytes!("../assets/app-icon-128.png").to_vec()))).clone()
}

impl Shell {
    pub fn render_update_pill(&mut self, cx: &mut Context<Self>) -> Option<AnyElement> {
        if !self.update_pill_shown() {
            return None;
        }
        let t = self.theme;
        let open = self.update_notice.open;
        let disc = div()
            .flex()
            .items_center()
            .justify_center()
            .flex_none()
            .size(t.s(UPDATE_GLYPH))
            .rounded_full()
            .bg(t.accent.hsla(1.0))
            .child(icon(&t, "arrow-down-bold", UPDATE_GLYPH_ARROW, t.on_accent.hsla(1.0)))
            .into_any_element();
        let button = crate::view_album::glass_text_button(&t, PILL_KEY, Some(disc), tr("Update"), true, open, t.t1().into())
            .stop(&t)
            .on_mouse_down(gpui::MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_click(cx.listener(|this, _, _, cx| {
                if !this.close_update_notice(cx) {
                    this.open_update_notice(cx);
                }
            }));
        let bounds = self.bounds_store(PILL_KEY);
        Some(button.occlude().child(crate::view_topbar::track_bounds(bounds)).into_any_element())
    }

    pub fn render_update_popover(&mut self, cx: &mut Context<Self>) -> Option<AnyElement> {
        if !self.update_notice.open {
            return None;
        }
        let Some(version) = self.update_status.newer() else {
            self.update_notice.open = false;
            return None;
        };
        let t = self.theme;
        let ready = matches!(self.update_status, UpdateStatus::Ready { .. });
        let title = if ready { trf("Navia {version} is ready", &[("version", version)]) } else { trf("Navia {version} is available", &[("version", version)]) };
        let running = env!("CARGO_PKG_VERSION");
        let head = div()
            .flex()
            .flex_row()
            .items_center()
            .gap(t.s(UPDATE_POP_HEAD_GAP))
            .child(img(app_icon()).flex_none().size(t.s(UPDATE_POP_ICON)))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .min_w(px(0.0))
                    .child(div().text_size(t.text(TEXT_LG)).font_weight(FontWeight::SEMIBOLD).text_color(t.t1()).child(title))
                    .child(div().text_size(t.text(TEXT_SM)).text_color(t.t2()).child(trf("You have {version}", &[("version", &running)]))),
            );
        let later = dialog_button(&t, "update-later", DialogButton::Ghost, true).child(tr("Later")).stop(&t).on_click(cx.listener(|this, _, _, cx| this.put_off_update(cx)));
        let action = dialog_button(&t, "update-action", DialogButton::Primary, true)
            .child(if ready { tr("Restart to update") } else { tr("Download") })
            .stop(&t)
            .on_click(cx.listener(|this, _, _, cx| this.run_update_action(cx)));
        let info = dialog_button(&t, "update-info", DialogButton::Ghost, true).child(tr("More Info")).stop(&t).on_click(cx.listener(|this, _, _, cx| this.open_release_page(cx)));
        let actions = div().flex().flex_row().gap(t.s(BUTTON_GAP)).child(info).child(div().flex_1()).child(later).child(action);
        let panel = crate::ui::float_panel(&t)
            .id("update-popover")
            .flex()
            .flex_col()
            .w(t.s(UPDATE_POP_W))
            .p(t.s(UPDATE_POP_PAD))
            .gap(t.s(UPDATE_POP_GAP))
            .child(head)
            .child(actions)
            .on_mouse_down(gpui::MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_mouse_down_out(cx.listener(|this, _, _, cx| {
                this.close_update_notice(cx);
            }));
        let pill = *self.bounds_store(PILL_KEY).borrow();
        let anchor = if pill.size.width > px(0.0) { pill } else { *self.bounds_store("account-button").borrow() };
        let at = point(anchor.center().x, anchor.bottom() + t.s(UPDATE_POP_OFFSET));
        Some(
            deferred(gpui::anchored().position(at).anchor(gpui::Anchor::TopCenter).snap_to_window_with_margin(self.float_margin_by(t.s(UPDATE_POP_EDGE))).child(panel))
                .with_priority(9)
                .into_any_element(),
        )
    }
}
