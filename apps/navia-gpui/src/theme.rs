//! The design tokens as a Rust theme. The Mac app's `Tokens.swift` uses the same names and values.
//!
//! Numbers are token units drawn at 87.5%, so `Theme::s` multiplies by 0.875 and by the user's
//! interface size. At 100%, `TEXT_MD` (16) is 14px.

use gpui::{Hsla, Pixels, Rgba, px, rgb, rgba};

use crate::color::{Srgb, apca_lc};

pub const BASE_SCALE: f32 = 0.875 * 0.95;

pub const fn text_style(points: f32) -> f32 {
    points / BASE_SCALE
}

/// a size the system's own controls have in points, in tokens.
pub const fn system_pt(points: f32) -> f32 {
    points / BASE_SCALE
}

pub const fn display_text(token: f32) -> f32 {
    ((token * BASE_SCALE + 0.5) as i32) as f32 / BASE_SCALE
}

// Colors that are the same in every theme.
pub const BG: u32 = 0x171718;
pub const PANEL: u32 = 0x1f1f21;
pub const DIALOG_FILL: u32 = PANEL;
pub const PANEL_2: u32 = 0x2a2a2d;
/// `--active-fill`: behind a held player control (`Theme::active_fill`).
pub const ACTIVE_FILL: u32 = 0x00000038;
/// shown before the expanded player's backdrop is baked.
pub const EXPANDED_BG: u32 = 0x101014;
/// The danger color.
pub const DANGER: u32 = 0xe5484d;
pub const STATION_ON_AIR: u32 = DANGER;
/// The tint used when an album has none.
pub const TINT_FALLBACK: u32 = 0x34506b;
/// The shade the dock's gradient darkens toward at its foot. The player shades that follow are
/// the expanded player's diagonal gradient corners.
pub const DOCK_SHADE: u32 = 0x0a0e16;
pub const PLAYER_SHADE_START: u32 = 0x081018;
pub const PLAYER_SHADE_END: u32 = 0x060a14;
/// How much of the tint stays where the dock, mini player and expanded player darken toward a shade.
pub const PLAYER_SHADE_MIX: f32 = 0.72;
pub const ACCENT_WHEEL_CHECK_SHADOW: u32 = 0x000000d9;
pub const ACCENT_WHEEL_CHECK_BLUR: f32 = 2.0;
/// `--glass-edge`: the inset 1px ring and the faint top highlight of every glass surface.
pub const GLASS_ALPHA: f32 = 0.52;
pub const GLASS_EDGE: u32 = 0xffffff29;
pub const GLASS_EDGE_TOP: u32 = 0xffffff0f;
/// `--glass-rim`, `--glass-rim-edge`, `--glass-glow`, `--glass-rim-shade`: the system glass's edge, its light from
/// above and below. a light line inside the edge, a fainter one inside that (`RIM_EDGE`) and a soft light that fades
/// inward over `GLOW_REACH`, strongest where the edge faces up or down and fading linearly with the facing's angle,
/// gone at `RIM_SPREAD` radians (the glow at `GLOW_SHARE` of it), that fade raised to `RIM_FALLOFF`, and a thin shade
/// outside it where it faces sideways (the facing to `RIM_SHADE_FALLOFF`).
pub const GLASS_RIM: u32 = 0xffffff2f;
pub const GLASS_RIM_W: f32 = system_pt(0.5);
pub const GLASS_RIM_EDGE: u32 = 0xffffff16;
pub const GLASS_RIM_EDGE_W: f32 = system_pt(0.5);
pub const GLASS_GLOW: u32 = 0xffffff17;
pub const GLASS_GLOW_REACH: f32 = system_pt(2.05);
pub const GLASS_RIM_SPREAD: f32 = 1.396;
pub const GLASS_GLOW_SHARE: f32 = 0.65;
pub const GLASS_RIM_FALLOFF: f32 = 1.15;
pub const GLASS_RIM_SHADE: u32 = 0x00000085;
pub const GLASS_RIM_SHADE_W: f32 = system_pt(0.54);
pub const GLASS_RIM_SHADE_FALLOFF: f32 = 1.9;
/// `--switch-lens-shade`, `--switch-lens-shade-w`: the held switch's lens has the system glass's edge with a darker
/// shade all around it.
pub const SWITCH_LENS_SHADE: u32 = 0x000000c4;
pub const SWITCH_LENS_SHADE_W: f32 = system_pt(1.0);
/// `--switch-track`: the switch's track while off.
pub const SWITCH_TRACK: u32 = 0xffffff19;
/// `--switch-track-press`: the light laid over the whole track, off or on, while the switch is held.
pub const SWITCH_TRACK_PRESS: u32 = 0xffffff19;
/// `--shadow-switch-knob`: the knob's wide soft shadow and its close one.
pub const SHADOW_SWITCH_KNOB: [(u32, f32, f32); 2] = [(0x0000001a, system_pt(3.0), system_pt(24.0)), (0x0000001a, system_pt(1.0), system_pt(4.0))];
/// `--segmented-ink`: an unselected segment's label.
pub const SEGMENTED_INK: u32 = 0xffffffd9;
pub const SCROLL_ARROW_FILL: u32 = 0x2d2e328c;
pub const SCROLL_ARROW_SOLID: u32 = 0x333438fa;
/// `--menu-rim-spread-*`, `--menu-rim-oval*`, `--menu-rim-shade`: a menu's or panel's glass edge is the system glass's with
/// a darker shade, its light widening from `GLASS_RIM_SPREAD` to `MENU_RIM_SPREAD_MAX` as its shorter side
/// grows from `MENU_RIM_SPREAD_FROM` over `MENU_RIM_SPREAD_OVER`, and from `MENU_RIM_OVAL_FROM` its facing bent
/// `MENU_RIM_OVAL` toward the middle, so the light is brightest at the middle of the top and bottom.
pub const MENU_RIM_SPREAD_MAX: f32 = std::f32::consts::FRAC_PI_2;
pub const MENU_RIM_SPREAD_FROM: f32 = system_pt(96.0);
pub const MENU_RIM_SPREAD_OVER: f32 = system_pt(96.0);
pub const MENU_RIM_OVAL: f32 = 0.5;
pub const MENU_RIM_OVAL_FROM: f32 = system_pt(64.0);
pub const MENU_RIM_SHADE: u32 = 0x000000d9;
pub const MENU_RIM_SHADE_W: f32 = system_pt(0.5);
pub const MENU_RULE: u32 = 0xffffff24;
/// whether menu rows show their keyboard shortcut at the end. off, the rows keep the shortcut for nothing but this.
pub const MENU_SHOW_SHORTCUTS: bool = false;
/// `--menu-shortcut-ink`: a menu row's shortcut, as faint as the system's.
pub const MENU_SHORTCUT_INK: u32 = 0xffffff40;
/// `--button-edge`: a filled button's light hairline.
pub const BUTTON_EDGE: u32 = 0xffffff38;
/// The dark fade at the top of the dock, under its buttons.
pub const DOCK_HEAD_SHADE: u32 = 0x00000057;
/// `--window-button-ink`: a window button's glyph off the artwork.
pub const WINDOW_BUTTON_INK: u32 = 0xffffffd1;
/// `--window-button-on-art`, `--window-button-on-art-hover`: a window button's fill over artwork.
pub const WINDOW_BUTTON_ON_ART: u32 = 0x00000038;
pub const WINDOW_BUTTON_ON_ART_HOVER: u32 = 0x00000059;
/// a flat window button's hover fill on a panel, and the close button's under the pointer.
pub const WINDOW_BUTTON_HOVER: u32 = 0xffffff24;
pub const WINDOW_CLOSE: u32 = 0xda4453;
/// `--eq-grid`, `--eq-grid-band`, `--eq-grid-zero`, `--eq-handle-ring`, `--eq-handle-active-ring`.
pub const EQ_GRID: u32 = 0xffffff17;
pub const EQ_GRID_BAND: u32 = 0xffffff0a;
pub const EQ_GRID_ZERO: u32 = 0xffffff42;
pub const EQ_HANDLE_RING: u32 = 0x00000040;
pub const EQ_HANDLE_ACTIVE_RING: u32 = 0xffffff4d;
/// the fill under the EQ curve.
pub const EQ_AREA_OPACITY: f32 = 0.14;
/// `--status-fill`; `--danger-fill` and `--danger-ink` are `danger_fill` and `danger_ink`.
pub const STATUS_FILL: u32 = 0xffffff0f;
pub const DANGER_FILL_ALPHA: f32 = 0.14;
/// The ring around an invalid field.
pub const INVALID_RING: u32 = 0xff7878b3;
/// The invalid ring's width, thin so a problem is marked quietly in place.
pub const INVALID_RING_W: f32 = 1.0;
pub const DANGER_INK_MIX: f32 = 0.7;
/// The dark app icon's gradient, top to bottom, behind the sign-in screen and installer splash.
pub const BRAND_TOP: u32 = 0x3a3a40;
pub const BRAND_BOTTOM: u32 = 0x0b0b0d;

pub const SPOTIFY_FILL: u32 = 0x1ed760;
pub const SPOTIFY_FILL_HOVER: u32 = 0x3be477;
pub const SPOTIFY_INK: u32 = 0x000000;
pub const MARK_DEEZER: u32 = 0xa238ff;

pub fn danger_fill() -> Hsla {
    Hsla::from(rgb(DANGER)).alpha(DANGER_FILL_ALPHA)
}

/// A problem's icon color.
pub fn danger_ink() -> Hsla {
    Hsla::from(rgb(DANGER)).blend(gpui::white().opacity(1.0 - DANGER_INK_MIX))
}
/// The overlay scrollbar thumb's white opacity, at rest and when hovered or dragged.
pub const SCROLL_THUMB: f32 = 0.32;
pub const SCROLL_THUMB_HOVER: f32 = 0.5;
/// `--explicit-fill`, `--explicit-ink`: the explicit "E" mark.
pub const EXPLICIT_FILL: u32 = 0xffffff73;
pub const EXPLICIT_INK: u32 = 0x000000d1;
pub const TITLE_MARK_RATIO: f32 = 0.4;
pub const TITLE_MARK_MIN: f32 = display_text(13.0);

pub const BG_WINDOW_ALPHA: f32 = 0.91;
pub const SIDEBAR_WINDOW_ALPHA: f32 = 0.90;
pub const SIDEBAR_WINDOW_LIFT: f32 = 0.045;
pub const SIDEBAR_FILL_ALPHA: f32 = 0.28;
/// the system's dark glass as a flat fill: a tenth of white plus four tenths of what's under it, so white ends at half.
pub const DARK_GLASS: u32 = 0x2b2b2b99;
pub const DARK_GLASS_HOVER: u32 = 0x3d3d3d99;
/// a banner this light or lighter (0 to 1) has the dark glass over it.
pub const BANNER_BRIGHT: f32 = 0.58;

pub mod size {
    use super::{display_text, system_pt, text_style};
    use gpui::FontWeight;

    pub const TEXT_XS: f32 = text_style(11.0);
    pub const TEXT_SM: f32 = text_style(12.0);
    pub const TEXT_MD: f32 = text_style(13.0);
    pub const TEXT_LG: f32 = text_style(15.0);
    pub const TEXT_SECTION: f32 = text_style(18.0);
    pub const TEXT_FEATURE: f32 = text_style(17.0);
    pub const TEXT_SUBTITLE: f32 = display_text(23.0);
    /// album, playlist and mix titles.
    pub const TEXT_TITLE: f32 = text_style(26.0);
    /// the artist's name over its photo or banner.
    pub const TEXT_HERO: f32 = text_style(42.0);
    /// plain text where a weight has to be named.
    pub const BODY_WEIGHT: FontWeight = FontWeight::NORMAL;
    /// a line or word that stands out a little: names in short lists, counts, field labels, status lines.
    pub const EMPHASIS_WEIGHT: FontWeight = FontWeight::MEDIUM;
    /// a line that stands out clearly without heading anything: a picked or current name, figures, the top result.
    pub const STRONG_WEIGHT: FontWeight = FontWeight::SEMIBOLD;
    /// small labels: kinds, uppercase labels, tags, badges, group headings in menus and lists, MORE.
    pub const LABEL_WEIGHT: FontWeight = FontWeight::SEMIBOLD;
    /// headings of panels, dialogs, notices and empty states.
    pub const HEADING_WEIGHT: FontWeight = FontWeight::SEMIBOLD;
    pub const SECTION_WEIGHT: FontWeight = FontWeight::SEMIBOLD;
    /// the smart playlist editor's section headings, bolder than a page's.
    pub const EDITOR_SECTION_WEIGHT: FontWeight = FontWeight::BOLD;
    /// page, hero and sheet titles, names on station and mix tiles.
    pub const TITLE_WEIGHT: FontWeight = FontWeight::BOLD;
    /// Roundup's big figures and year.
    pub const DISPLAY_WEIGHT: FontWeight = FontWeight::EXTRA_BOLD;
    pub const BUTTON_WEIGHT: FontWeight = FontWeight::MEDIUM;
    pub const PRIMARY_BUTTON_WEIGHT: FontWeight = FontWeight::SEMIBOLD;
    /// a button in a connected service's colors.
    pub const SERVICE_BUTTON_WEIGHT: FontWeight = FontWeight::BOLD;
    pub const PLAYER_TITLE_WEIGHT: FontWeight = FontWeight::MEDIUM;
    pub const QUALITY_WEIGHT: FontWeight = FontWeight::MEDIUM;
    /// timed lyric lines and backing vocals, untimed lyrics, a translation or pronunciation line.
    pub const LYRIC_WEIGHT: FontWeight = FontWeight::BOLD;
    pub const LYRIC_PLAIN_WEIGHT: FontWeight = FontWeight::SEMIBOLD;
    pub const LYRIC_SECOND_WEIGHT: FontWeight = FontWeight::SEMIBOLD;
    pub const ROUNDUP_TEXT_WEIGHT: FontWeight = FontWeight::MEDIUM;
    pub const ROUNDUP_LABEL_WEIGHT: FontWeight = FontWeight::BOLD;
    /// small marks: the explicit E, the repeat-one badge.
    pub const GLYPH_WEIGHT: FontWeight = FontWeight::BOLD;
    pub const ROW_TITLE_WEIGHT: FontWeight = BODY_WEIGHT;
    pub const CARD_TEXT: f32 = text_style(12.0);
    pub const CARD_TITLE_WEIGHT: FontWeight = BODY_WEIGHT;
    pub const SETTINGS_LABEL_WEIGHT: FontWeight = BODY_WEIGHT;
    pub const ALBUM_ARTIST_WEIGHT: FontWeight = BODY_WEIGHT;
    pub const ALBUM_META_TEXT: f32 = TEXT_SM;
    pub const ALBUM_META_WEIGHT: FontWeight = LABEL_WEIGHT;
    pub const TABLE_HEAD_TEXT: f32 = TEXT_SM;
    pub const TABLE_HEAD_WEIGHT: FontWeight = LABEL_WEIGHT;
    pub const LATEST_YEAR_TEXT: f32 = TEXT_XS;
    pub const LATEST_YEAR_WEIGHT: FontWeight = LABEL_WEIGHT;
    pub const LATEST_TITLE_TEXT: f32 = TEXT_LG;
    pub const LATEST_TITLE_WEIGHT: FontWeight = BODY_WEIGHT;
    pub const LATEST_COUNT_TEXT: f32 = TEXT_LG;
    pub const BADGE_TEXT: f32 = display_text(12.0);
    pub const QUALITY_TEXT: f32 = display_text(12.0);
    pub const QUALITY_BAR_TEXT: f32 = display_text(11.5);
    pub const MODE_BADGE_TEXT: f32 = display_text(9.5);
    pub const TOP_RESULT_NAME: f32 = display_text(24.0);
    pub const TOP_RESULT_ART: f32 = 54.0;
    pub const TOP_RESULT_ART_GAP: f32 = 14.0;
    /// the top result card's top and leading padding.
    pub const TOP_RESULT_INSET: f32 = 16.0;
    pub const TOP_RESULT_INSET_END: f32 = 24.0;
    /// the top result card's bottom padding, the gap under its header and between its buttons.
    pub const TOP_RESULT_SPACE: f32 = 12.0;
    pub const TOP_RESULT_SONGS: usize = 6;
    pub const SONG_COLUMN_GAP: f32 = 38.0;

    pub const R_XS: f32 = 6.0;
    pub const R_SM: f32 = 8.0;
    pub const R_MD: f32 = 12.0;
    pub const R_ROW: f32 = 13.0;
    pub const R_LG: f32 = 22.0;
    /// The corner radius of every floating panel.
    pub const R_FLOAT: f32 = 16.0;
    /// a submenu's width, its maximum height before it scrolls, how far it overlaps its parent menu (the parent's
    /// pad), and the room above and below its find field.
    pub const SUBMENU_W: f32 = 260.0;
    pub const SUBMENU_MAX_H: f32 = 440.0;
    pub const SUBMENU_OVERLAP: f32 = system_pt(5.0);
    pub const SUBMENU_FIND_SPACE: f32 = system_pt(4.0);
    /// how much wider than the lines to a submenu's near corners a move still counts as heading into it, in radians,
    /// and how far the pointer may drift while it rests, across plus down.
    pub const SUBMENU_AIM_WIDEN: f32 = 0.2618;
    pub const SUBMENU_AIM_STILL: f32 = system_pt(3.0);
    pub const MENU_BUTTON_GAP: f32 = 4.0;
    /// The anchored popover's width and maximum height, for the smart rules panel and the Songs
    /// filters, which set their own width. Content scrolls past the maximum.
    pub const POP_W: f32 = 380.0;
    pub const POP_MAX_H: f32 = 440.0;
    /// Song filters. The chip's height, padding and glyph, the gap between chips and below the top
    /// bar, the filter popover's width and list height, the number field's width, the gap above the
    /// table header, and an active chip's maximum value width.
    pub const CHIP_H: f32 = 32.0;
    pub const CHIP_PAD: f32 = 13.0;
    pub const CHIP_GLYPH: f32 = 12.0;
    pub const CHIP_GAP: f32 = 6.0;
    pub const FILTER_ROW_GAP: f32 = 16.0;
    pub const CHIP_VALUE_MAX_W: f32 = 180.0;
    pub const RECENT_CHIP_GAP: f32 = 8.0;
    pub const RECENT_CHIP_MAX_W: f32 = 240.0;
    pub const RECENT_QUERIES_SHOWN: usize = 8;
    pub const RECENT_OPENED_SHOWN: usize = 6;
    pub const SEARCH_SCOPE_PAGE: usize = 120;
    pub const FILTER_POP_W: f32 = 300.0;
    pub const FILTER_LIST_MAX_H: f32 = 300.0;
    pub const NUMBER_FIELD_W: f32 = 76.0;
    /// The smart playlist editor. Rule field and condition pills, the gap between rule rows, the
    /// indent per group level, the sort rows' pill and label column, and the limit field.
    pub const SMART_FIELD_W: f32 = 220.0;
    pub const SMART_OP_W: f32 = 175.0;
    pub const SMART_ROW_GAP: f32 = 8.0;
    pub const SMART_GROUP_INDENT: f32 = 14.0;
    pub const SMART_SORT_W: f32 = 220.0;
    pub const SMART_SORT_LABEL_W: f32 = 64.0;
    pub const SMART_LIMIT_W: f32 = 140.0;
    /// How far a toast floats above the bottom of the content column.
    pub const TOAST_GAP: f32 = 32.0;
    /// Listening Now's rows. The cover beside each person, and the live mark's three accent bars.
    pub const PERSON_ART: f32 = 30.0;
    pub const LIVE_MARK_H: f32 = 10.0;
    pub const LIVE_BAR_W: f32 = 2.0;
    pub const LIVE_BAR_GAP: f32 = 1.5;
    /// A Spotify friend's row. The friend mark on the avatar's corner, its glyph, and the initials
    /// shown without an avatar.
    pub const FRIEND_MARK: f32 = 13.0;
    pub const FRIEND_MARK_GLYPH: f32 = 8.0;
    pub const FRIEND_INITIALS: f32 = display_text(11.0);
    pub const TOAST_H: f32 = 42.0;
    pub const TOAST_PAD: f32 = 18.0;
    /// How long a toast stays. One with an action stays longer, and hovering keeps it.
    pub const TOAST_MS: u64 = 3000;
    pub const TOAST_ACTION_MS: u64 = 5000;
    /// The space above each of the queue's section headings.
    pub const QUEUE_SECTION_GAP: f32 = 14.0;
    pub const QUEUE_LINE_INK: f32 = 0.7;
    pub const QUEUE_TIME_INK: f32 = 0.65;
    pub const QUEUE_AUTO_DIM: f32 = 0.6;
    pub const QUEUE_FINDING_ROWS: usize = 3;
    /// A placeholder row's two text lines as quiet blocks. Their height, the gap between them and
    /// their widths as fractions of the row.
    pub const ROW_PLACEHOLDER_LINE: f32 = 9.0;
    pub const ROW_PLACEHOLDER_GAP: f32 = 8.0;
    pub const ROW_PLACEHOLDER_TITLE_W: f32 = 0.55;
    pub const ROW_PLACEHOLDER_ARTIST_W: f32 = 0.35;
    pub const LATE_SHELF_PLACEHOLDERS: usize = 6;
    pub const CARD_LINE_HEIGHT: f32 = 1.3;
    pub const QUEUE_HEAD_ICON: f32 = 18.0;
    pub const QUEUE_HEAD_GAP: f32 = 8.0;
    /// The square X button that removes a queue row.
    pub const QUEUE_REMOVE_W: f32 = 28.0;
    pub const QUEUE_ROW_GLYPH: f32 = 13.0;
    /// the three-line grip that takes a movable queue row's time on hover, its box, and its ink at rest and lifted.
    pub const QUEUE_GRIP_GLYPH: f32 = 15.0;
    pub const QUEUE_GRIP_W: f32 = 36.0;
    pub const QUEUE_GRIP_INK: f32 = 0.6;
    pub const QUEUE_GRIP_LIFTED_INK: f32 = 0.9;
    pub const DRAG_OUT_CARD_W: f32 = 280.0;
    pub const DRAG_OUT_OFFSET_X: f32 = 14.0;
    pub const DRAG_OUT_OFFSET_Y: f32 = 12.0;
    pub const DRAG_OUT_DIM: f32 = 0.4;
    pub const DROP_PAD_CARD: f32 = 8.0;
    /// `--dialog-*`, `--field-pad`, `--cover-pick-*`.
    pub const COVER_PICK_SIZE: f32 = 200.0;
    pub const COVER_PICK_GAP: f32 = 14.0;
    pub const COVER_PICK_ARROW_INSET: f32 = 10.0;
    pub const COVER_PICK_RING_W: f32 = 3.0;
    pub const COVER_PICK_RING_GAP: f32 = 3.0;
    pub const COVER_PICK_UPLOAD_ICON: f32 = 28.0;
    pub const COVER_PICK_UPLOAD_GAP: f32 = 8.0;
    pub const COVER_PICK_DOT: f32 = 7.0;
    pub const COVER_PICK_DOT_GAP: f32 = 10.0;
    pub const COVER_PICK_PAGER_TOP: f32 = 10.0;
    pub const COVER_PICK_PAGER_ICON: f32 = 13.0;
    pub const DIALOG_W: f32 = 420.0;
    pub const DIALOG_R: f32 = R_LG;
    pub const DIALOG_PAD: f32 = 22.0;
    pub const DIALOG_GAP: f32 = 14.0;
    pub const DIALOG_ACTIONS_GAP: f32 = 10.0;
    pub const DIALOG_ACTIONS_TOP: f32 = 4.0;
    /// `--menu-*`: every menu, select list and submenu. one text size (`--text-sm`, 13 px at the base scale, as the
    /// platforms' own menus), and `--menu-detail-text` for a row's second line, counts and the account's host. menus and
    /// submenus take the Mac's native menu metrics, in its points.
    pub const MENU_TEXT: f32 = TEXT_MD;
    pub const MENU_DETAIL_TEXT: f32 = TEXT_XS;
    pub const MENU_MIN_W: f32 = 100.0;
    pub const MENU_MAX_W: f32 = 380.0;
    pub const MENU_HEADER_W: f32 = 260.0 / super::BASE_SCALE;
    /// `--menu-r`: a menu's and submenu's corner, a step tighter than other floating panels.
    pub const MENU_R: f32 = system_pt(12.0);
    pub const MENU_PAD: f32 = system_pt(5.0);
    pub const MENU_ROW_H: f32 = system_pt(24.0);
    /// `--menu-row-pad-x`, `--menu-row-pad-end`: a row's content from the menu's content edge, before and after.
    pub const MENU_ROW_PAD_X: f32 = system_pt(11.0);
    pub const MENU_ROW_PAD_END: f32 = system_pt(15.5);
    pub const MENU_ROW_PAD_Y: f32 = 6.0;
    /// a select list's row and a find field.
    pub const MENU_ROW_R: f32 = 10.0;
    /// `--menu-lit-r`: the accent fill of a menu's pointed or focused row and quick button.
    pub const MENU_LIT_R: f32 = system_pt(7.0);
    /// the account header's gap between the avatar and the name.
    pub const MENU_GAP: f32 = 12.0;
    /// `--menu-icon-cell`, `--menu-icon`, `--menu-icon-gap`: the cell every row icon is centered in, so labels line up
    /// whatever the glyph's width, and the room after it. the icon is sized so the glyphs' drawn ink matches the Mac's
    /// symbols on average, not by their point size.
    pub const MENU_ICON_CELL: f32 = system_pt(20.0);
    pub const MENU_ICON: f32 = system_pt(16.25);
    pub const MENU_ICON_GAP: f32 = system_pt(7.25);
    /// `--menu-end-gap`: the least room between the labels and the column of shortcuts and carets.
    pub const MENU_END_GAP: f32 = system_pt(24.0);
    pub const MENU_CARET: f32 = system_pt(12.5);
    /// the caret glyph's empty right side, hung into the row's end pad so its ink ends where a shortcut's does.
    pub const MENU_CARET_BEARING: f32 = MENU_CARET * 0.26;
    /// `--menu-check`, `--menu-check-pad`, `--menu-check-gap`: the check column a list with a chosen row keeps.
    pub const MENU_CHECK: f32 = system_pt(12.0);
    pub const MENU_CHECK_PAD: f32 = system_pt(7.25);
    pub const MENU_CHECK_GAP: f32 = system_pt(6.25);
    pub const MENU_SPINNER: f32 = 15.0;
    pub const MENU_RULE_INSET: f32 = system_pt(11.0);
    pub const MENU_RULE_GAP: f32 = system_pt(5.0);
    pub const MENU_EMPTY_PAD_Y: f32 = 10.0;
    pub const MENU_AVATAR: f32 = 34.0;
    pub const MENU_HEADER_PAD_Y: f32 = 8.0;
    pub const MENU_FIND_H: f32 = 24.0 / super::BASE_SCALE;
    pub const MENU_FIND_SPACE: f32 = 4.0;
    pub const MENU_FIND_PAD: f32 = 8.0 / super::BASE_SCALE;
    pub const MENU_FIND_GAP: f32 = 6.0 / super::BASE_SCALE;
    pub const MENU_FIND_GLYPH: f32 = 15.0;
    /// `--menu-heading-h`, `--menu-heading-icon`, `--menu-heading-gap`.
    pub const MENU_HEADING_H: f32 = 30.0;
    pub const MENU_HEADING_ICON: f32 = 15.0;
    pub const MENU_HEADING_GAP: f32 = 7.0;
    /// `--menu-content-inset`: the quick row and a submenu's find field from the menu's edge.
    pub const MENU_CONTENT_INSET: f32 = system_pt(14.0);
    /// `--menu-quick-*`: a song menu's square quick action buttons, spread over the content width, never closer than
    /// `MENU_QUICK_GAP_RATIO` of a square. the icon is larger than the Mac's symbol points, as its glyphs fill less
    /// of their box.
    pub const MENU_QUICK_SIZE: f32 = system_pt(34.0);
    pub const MENU_QUICK_ICON: f32 = system_pt(19.0);
    pub const MENU_QUICK_PAD_TOP: f32 = system_pt(5.0);
    pub const MENU_QUICK_PAD_BOTTOM: f32 = system_pt(4.0);
    pub const MENU_QUICK_R: f32 = system_pt(8.0);
    pub const MENU_QUICK_GAP_RATIO: f32 = 0.4;
    /// a select's pill: its text inset, the room after the caret and the gap between them.
    pub const SELECT_PAD_LEAD: f32 = 16.0;
    pub const SELECT_PAD_TRAIL: f32 = 12.0;
    pub const SELECT_PILL_GAP: f32 = 6.0;
    /// a select's list under its pill, on the menu glass: taller rows than a menu's, the chosen one marked at its end
    /// in the accent. it flips above the pill when it fits better there, keeping at least `SELECT_MIN_H`.
    pub const SELECT_GAP: f32 = 6.0;
    pub const SELECT_MIN_W: f32 = 240.0;
    pub const SELECT_MIN_H: f32 = 160.0;
    pub const SELECT_ROW_H: f32 = 34.0;
    pub const SELECT_ROW_PAD_X: f32 = 11.0;
    pub const SELECT_CHECK_GAP: f32 = 10.0;
    pub const SELECT_CHECK_GLYPH: f32 = 13.0;
    /// `--pin-box-w`, `--pin-box-h`, `--pin-gap`, `--pin-text`.
    pub const PIN_BOX_W: f32 = 54.0;
    pub const PIN_BOX_H: f32 = 62.0;
    pub const PIN_GAP: f32 = 10.0;
    pub const PIN_TEXT: f32 = TEXT_SECTION;
    /// The padding around a command to copy, which uses `assets::font_mono`.
    pub const CODE_PAD: f32 = 12.0;
    /// The AirPlay output badge. The gap from glyph to name, the name's maximum width beside the
    /// bar's title, and the bar width below which only the glyph shows.
    pub const OUTPUT_BADGE_GAP: f32 = 6.0;
    pub const OUTPUT_BADGE_MAX_W: f32 = 200.0;
    pub const OUTPUT_BADGE_NARROW: f32 = 960.0;
    /// `--quality-glyph`, `--quality-glyph-twin-gap`: the quality badge's lossless wave, as parts of
    /// bar width `QUALITY_BADGE_NARROW` the badge keeps the wave and drops its words.
    pub const QUALITY_GLYPH: f32 = 0.905;
    pub const QUALITY_GLYPH_TWIN_GAP: f32 = 0.419;
    pub const QUALITY_BADGE_NARROW: f32 = 840.0;
    /// `--search-pill-pad`, `--search-pill-gap`: a toolbar search field's side padding and the gap after its glyph.
    pub const SEARCH_PILL_PAD: f32 = 15.0;
    pub const SEARCH_PILL_GAP: f32 = 9.0;
    /// between a top bar title and its detail (a count, an owner).
    pub const TITLE_DETAIL_GAP: f32 = 10.0;
    /// a toolbar search field's narrowest: wide, under 1000 and under 620 of page.
    pub const SEARCH_PILL_W: f32 = 187.0;
    pub const SEARCH_PILL_W_MID: f32 = 168.0;
    pub const SEARCH_PILL_W_NARROW: f32 = 120.0;
    /// the Search page's field: wide, under 1000 of page, and as a share of the window at most.
    pub const SEARCH_FIELD_W: f32 = 384.0;
    pub const SEARCH_FIELD_W_MID: f32 = 260.0;
    pub const SEARCH_FIELD_MAX_SHARE: f32 = 0.42;
    pub const SEARCH_FIELD_MIN_W: f32 = 120.0;
    pub const GLASS_PILL_PAD: f32 = 3.0;
    pub const GLASS_DIVIDER_GAP: f32 = 3.0;
    pub const TOPBAR_GAP: f32 = 12.0;
    pub const BAR_TOOL_GAP: f32 = 10.0;
    /// `--quality-pop-*`: the quality popover's widest, padding, column and row gaps, its gap above
    /// the badge and its distance from the window's edge.
    pub const PLAYER_BADGE_GLYPH: f32 = 14.0;
    pub const PLAYER_BADGE_GAP: f32 = 4.0;
    pub const PLAYER_BADGE_REST: f32 = 0.8;
    pub const SLEEP_BADGE_H: f32 = 18.0;
    pub const SLEEP_BADGE_PAD: f32 = 4.0;
    pub const MODE_DOT: f32 = 4.0;
    pub const SMART_SPARKLE: f32 = 0.5;
    pub const SMART_SPARKLE_OUT: f32 = 0.22;
    pub const RECOMMENDED_GLYPH: f32 = 11.0;
    pub const RECOMMENDED_GAP: f32 = 3.0;
    pub const QUALITY_POP_MAX_W: f32 = 400.0;
    pub const QUALITY_POP_PAD_TOP: f32 = 10.0;
    pub const QUALITY_POP_PAD_X: f32 = 14.0;
    pub const QUALITY_POP_PAD_BOTTOM: f32 = 11.0;
    pub const QUALITY_POP_COL_GAP: f32 = 14.0;
    pub const QUALITY_POP_ROW_GAP: f32 = 7.0;
    pub const QUALITY_POP_GAP: f32 = 8.0;
    pub const QUALITY_POP_EDGE: f32 = 10.0;
    pub const UPDATE_GLYPH: f32 = 20.0;
    pub const UPDATE_GLYPH_ARROW: f32 = 12.0;
    pub const UPDATE_POP_W: f32 = 500.0;
    pub const UPDATE_POP_PAD: f32 = 22.0;
    pub const UPDATE_POP_ICON: f32 = 55.0;
    pub const UPDATE_POP_GAP: f32 = 18.0;
    pub const UPDATE_POP_HEAD_GAP: f32 = 15.0;
    pub const UPDATE_POP_OFFSET: f32 = 6.0;
    pub const UPDATE_POP_EDGE: f32 = 10.0;
    /// the busy glyph's turn, in milliseconds.
    pub const SPIN_PERIOD: u64 = 900;
    /// `--button-small-h`, `--button-small-pad`.
    pub const BUTTON_SMALL_H: f32 = 30.0;
    pub const BUTTON_SMALL_PAD: f32 = 12.0;
    /// a compact glass action, such as a Settings row's button: the system's large glass button, its padding to the
    /// label.
    pub const BUTTON_COMPACT_H: f32 = system_pt(28.0);
    pub const BUTTON_COMPACT_PAD: f32 = system_pt(14.0);
    /// `--button-glass-h`, `--button-glass-pad`: a glass text button, the system's extra large glass button.
    pub const BUTTON_GLASS_H: f32 = system_pt(36.0);
    pub const BUTTON_GLASS_PAD: f32 = system_pt(18.0);
    /// The gap between a button's glyph and its label.
    pub const BUTTON_GAP: f32 = 8.0;
    pub const FIELD_PAD: f32 = 15.0;
    /// A labeled text field. Label to field, field to message, and an inner action's inset.
    pub const FIELD_LABEL_GAP: f32 = 7.0;
    pub const FIELD_MESSAGE_GAP: f32 = 7.0;
    pub const FIELD_INSET: f32 = 3.0;
    /// A status box's padding and the gap after its icon.
    pub const STATUS_PAD_Y: f32 = 11.0;
    pub const STATUS_PAD_X: f32 = 14.0;
    pub const STATUS_GAP: f32 = 12.0;
    /// A prompt card's padding, and the gap between its title, fact and answers.
    pub const PROMPT_CARD_PAD: f32 = 16.0;
    pub const PROMPT_CARD_GAP: f32 = 10.0;
    /// The lockup's wordmark size and gap from the mark, as fractions of the mark's size.
    pub const BRAND_WORD_RATIO: f32 = 1.1;
    pub const BRAND_GAP_RATIO: f32 = 0.3;
    /// The sign-in screen. The form's width, the gaps between fields and under the heading, the
    /// card's padding and the lockup's mark size.
    pub const CONNECT_W: f32 = 420.0;
    pub const CONNECT_GAP: f32 = 16.0;
    pub const CONNECT_HEADING_GAP: f32 = 8.0;
    pub const CONNECT_CARD_PAD: f32 = 28.0;
    pub const CONNECT_MARK: f32 = 55.0;
    /// The inset of window buttons in a corner of a screen with no top bar, like sign-in.
    pub const WINDOW_CORNER_GAP: f32 = 12.0;
    /// A disabled text button's opacity, or the alpha of a disabled primary or danger fill.
    pub const DISABLED_OPACITY: f32 = 0.4;
    pub const SETTINGS_PILL_MIN_W: f32 = 240.0;
    /// previous and Next glyphs: the docked player, the bar, the mini player and the large mini player.
    pub const DOCK_SKIP: f32 = 32.0;
    pub const BAR_SKIP: f32 = system_pt(17.5);
    pub const MINI_SKIP: f32 = 20.0;
    pub const MINI_SKIP_LARGE: f32 = 26.0;
    pub const ICON_DISABLED: f32 = 0.3;
    /// a section that does nothing while its switch is off, like the Equalizer's controls.
    pub const SECTION_OFF_OPACITY: f32 = 0.45;
    /// The sheet dialog's width and maximum height, and its info rows' art, label column, padding
    /// and section gap.
    pub const SHEET_W: f32 = 560.0;
    pub const SHEET_MAX_H: f32 = 780.0;
    /// `--settings-max-w`.
    pub const SETTINGS_MAX_W: f32 = 900.0;
    pub const INFO_ART: f32 = 88.0;
    pub const INFO_LABEL_W: f32 = 148.0;
    pub const INFO_ROW_PAD_Y: f32 = 9.0;
    pub const INFO_ROW_PAD_X: f32 = 14.0;
    pub const INFO_SECTION_GAP: f32 = 18.0;
    /// The cover sheet. The picture's height, how far text rises over its fade, its focus point and
    /// fade start as fractions of its height, and the gaps between and within blocks.
    pub const SHEET_COVER_H: f32 = 420.0;
    pub const SHEET_COVER_OVERLAP: f32 = 120.0;
    pub const SHEET_COVER_FOCUS_Y: f32 = 0.22;
    pub const SHEET_COVER_FADE_FROM: f32 = 0.45;
    /// the sheet with Apple's picture of the artist on top, square across it: where the text starts over it, as a share
    /// of the sheet's width.
    pub const SHEET_PORTRAIT_TEXT_TOP: f32 = 0.69;
    pub const SHEET_SECTION_GAP: f32 = 22.0;
    pub const SHEET_LABEL_GAP: f32 = 8.0;
    /// the Keyboard Shortcuts list: a row's text to its keys, alternative keys apart, a group's head over its rows,
    /// the In Other Apps title over its groups and that part below the app's own, and the media keys' glyphs, whose
    /// fill icons sit in a box larger than their ink, to match the Mac's symbols at `shortcutGlyphScale`.
    pub const SHORTCUT_ROW_GAP: f32 = 16.0;
    pub const SHORTCUT_KEY_GAP: f32 = 10.0;
    pub const SHORTCUT_HEAD_GAP: f32 = 4.0;
    pub const SHORTCUT_TITLE_GAP: f32 = 16.0;
    pub const SHORTCUT_PART_GAP: f32 = 40.0;
    pub const SHORTCUT_MEDIA_ICON: f32 = 16.0;
    /// a shortcut field: its width, its clear mark's inset and the room the text leaves for it.
    #[cfg_attr(not(windows), allow(dead_code))]
    pub const KEY_FIELD_W: f32 = 140.0;
    #[cfg_attr(not(windows), allow(dead_code))]
    pub const KEY_CLEAR_INSET: f32 = 8.0;
    #[cfg_attr(not(windows), allow(dead_code))]
    pub const KEY_CLEAR_ROOM: f32 = 26.0;
    pub const IMPORT_STATUS_GAP: f32 = 8.0;
    pub const IMPORT_TOOLS_GAP: f32 = 12.0;
    pub const IMPORT_ROW_GAP: f32 = 12.0;
    pub const IMPORT_MODE_W: f32 = 150.0;
    pub const IMPORT_SPINNER: f32 = 15.0;
    pub const IMPORT_STATUS_ICON: f32 = 15.0;
    pub const SPINNER_BUTTON: f32 = 16.0;
    pub const PAGE_SPINNER: f32 = 28.0;
    pub const SERVICE_MARK: f32 = 21.0;
    pub const SERVICE_MARK_GAP: f32 = 8.0;
    pub const SERVICE_BUTTON_PAD_START: f32 = 12.0;
    pub const SYNC_BADGE_GAP: f32 = 4.0;
    pub const SYNC_BADGE_PAD_X: f32 = 8.0;
    pub const SYNC_BADGE_PAD_Y: f32 = 2.0;
    pub const SYNC_BADGE_GLYPH: f32 = 10.0;
    pub const SYNC_OFF_OPACITY: f32 = 0.4;
    pub const SYNC_MARK: f32 = 14.0;
    pub const SYNC_STATE_GLYPH: f32 = 16.0;
    pub const MISSING_TAG_GAP: f32 = 10.0;
    pub const CHECKBOX_SIZE: f32 = 20.0;
    pub const CHECKBOX_R: f32 = R_XS;
    pub const CHECKBOX_GLYPH: f32 = 13.0;
    pub const SIDEBAR_HEADING_ADD_RIGHT: f32 = 26.0;
    pub const SIDEBAR_HEADING_ADD_GLYPH: f32 = 13.0;
    pub const SIDEBAR_HEADING_ADD_BOX: f32 = 22.0;
    /// a hovered link's underline, in device pixels.
    pub const LINK_UNDERLINE: f32 = 1.0;
    /// `--download-mark`, `--download-glyph`, `--download-mark-gap`.
    pub const DOWNLOAD_MARK: f32 = 14.0;
    pub const DOWNLOAD_GLYPH: f32 = 20.0;
    pub const DOWNLOAD_MARK_GAP: f32 = 6.0;

    /// The page's side margin, the same at every window width.
    pub const GUTTER: f32 = 45.0;
    /// The split view for Albums and Artists. The list's width and gap before the divider, the row's
    /// height, padding, picture, text gap, highlight inset and separator start, and the All row's
    /// glyph. The page beside it uses `SPLIT_GUTTER` and `SPLIT_END`. Below `SPLIT_MIN_W` it's a grid.
    pub const SPLIT_LIST_W: f32 = 315.0;
    pub const SPLIT_LIST_PAD: f32 = 20.0;
    pub const SPLIT_ROW_H: f32 = 78.0;
    pub const SPLIT_ROW_PAD: f32 = 5.0;
    pub const SPLIT_ART: f32 = 45.0;
    pub const SPLIT_ROW_GAP: f32 = 13.0;
    pub const SPLIT_ROW_INSET: f32 = 6.0;
    pub const SPLIT_LINE_FROM: f32 = 60.0;
    pub const SPLIT_GLYPH: f32 = 26.0;
    pub const SPLIT_GUTTER: f32 = 20.0;
    pub const SPLIT_END: f32 = 25.0;
    pub const SPLIT_MIN_W: f32 = 760.0;
    pub const CONTENT_TOP: f32 = 32.0;
    pub const SIDEBAR_W: f32 = 245.0;
    /// The range the sidebar can be dragged to, and the grab strip on its right edge, the same as
    /// `DOCK_GRAB_W`.
    pub const SIDEBAR_W_MIN: f32 = 200.0;
    pub const SIDEBAR_W_MAX: f32 = 360.0;
    pub const SIDEBAR_GRAB_W: f32 = 12.0;
    /// `--marquee-fade`, `--marquee-gap`.
    pub const MARQUEE_FADE: f32 = 18.0;
    pub const MARQUEE_GAP: f32 = 48.0;
    /// `--marquee-roll-fade`: a rolling line's leading fade, as wide as the gap, so the copy leaving is faded out by the time the next one rests.
    pub const MARQUEE_ROLL_FADE: f32 = MARQUEE_GAP;
    /// `--sidebar-cover`, `--sidebar-cover-r`.
    pub const SIDEBAR_COVER: f32 = 22.0;
    pub const SIDEBAR_COVER_R: f32 = 5.0;
    /// `--sidebar-cover-glyph`: the play or pause glyph over a sidebar playlist cover.
    pub const SIDEBAR_COVER_GLYPH: f32 = 12.0;
    /// icon sizes named as the Mac's symbol sizes for the same place, in this icon set's own boxes.
    pub const POPUP_GLYPH: f32 = 14.0;
    pub const ACCENT_CHECK_GLYPH: f32 = 13.0;
    pub const SECTION_CHEVRON_GLYPH: f32 = 19.0;
    pub const SETTINGS_CHEVRON_GLYPH: f32 = 16.0;
    pub const ROW_CHEVRON_GLYPH: f32 = 12.0;
    pub const ALBUM_ARTIST_CHEVRON_GLYPH: f32 = 21.0;
    pub const HI_RES_GLYPH: f32 = 16.0;
    pub const DISC_GLYPH: f32 = 18.0;
    pub const QUALITY_SYNC_GLYPH: f32 = 10.0;
    pub const ROW_PLAY_GLYPH: f32 = 16.0;
    pub const OFFLINE_GLYPH: f32 = 20.0;
    pub const SMART_HEAD_GLYPH: f32 = 16.0;
    pub const SMART_WARNING_GLYPH: f32 = 15.0;
    pub const SMART_HINT_GLYPH: f32 = 15.0;
    pub const SMART_NOTE_GLYPH: f32 = 14.0;
    pub const SMART_PILL_GLYPH: f32 = 13.0;
    pub const SMART_PILL_CARET_GLYPH: f32 = 11.0;
    pub const INFO_SMART_GLYPH: f32 = 13.0;
    pub const SPOTIFY_CONNECTED_GLYPH: f32 = 20.0;
    /// `--search-clear`, `--search-clear-lg`, `--search-clear-sm`: the clear button at the end of a search field with text (toolbar fields, the Search page's field, find fields in menus and filters).
    pub const SEARCH_CLEAR: f32 = 16.0;
    /// `--settings-section-gap`: between the Settings sections.
    pub const SETTINGS_SECTION_GAP: f32 = 30.0;
    pub const SETTINGS_BUTTONS_GAP: f32 = 10.0;
    pub const SETTINGS_CARD_R: f32 = 14.0;
    /// `--settings-text-min`: the least a Settings row's text keeps beside its control; narrower, the control goes under the text.
    pub const SETTINGS_TEXT_MIN: f32 = 240.0;
    /// a Settings row's label and hint lines, as the system font's own line height.
    pub const SETTINGS_TEXT_LINE: f32 = 1.2;
    pub const SEARCH_CLEAR_LG: f32 = 20.0;
    pub const SEARCH_CLEAR_SM: f32 = 14.0;
    /// `--sidebar-heading-top`, `--sidebar-heading-pad-y`: the room above a sidebar heading, and the padding above and below its text (where a foldable one's hover fill reaches).
    pub const SIDEBAR_HEADING_TOP: f32 = 18.0;
    pub const SIDEBAR_HEADING_PAD_Y: f32 = 7.0;
    /// the leading padding of sidebar rows and headings.
    pub const SIDEBAR_ITEM_PAD_X: f32 = 14.0;
    /// an accent preset's round swatch in Settings.
    pub const ACCENT_SWATCH: f32 = 26.0;
    /// `--sidebar-active-weight`.
    pub const SIDEBAR_ACTIVE_WEIGHT: FontWeight = STRONG_WEIGHT;
    pub const DOCK_W: f32 = 437.0;
    pub const DOCK_MIN_W: f32 = 340.0;
    pub const DOCK_MAX_W: f32 = 640.0;
    /// the grab strip on the dock's left edge, `--sidebar-grab-w`'s twin.
    pub const DOCK_GRAB_W: f32 = SIDEBAR_GRAB_W;
    pub const GLASS_BLUR: f32 = 24.0;
    pub const GLASS_SATURATION: f32 = 1.5;
    /// The backdrop blur of menus, popovers, dialogs and toasts.
    pub const FLOAT_BLUR: f32 = 30.0;
    pub const FLOAT_CHIP_PAD_X: f32 = 8.0;
    pub const FLOAT_CHIP_PAD_Y: f32 = 3.0;
    pub const FLOAT_CHIP_LINE: f32 = 1.2;
    pub const FLOAT_SATURATION: f32 = 1.6;
    pub const MENU_BLUR: f32 = FLOAT_BLUR;
    pub const MENU_SATURATION: f32 = 1.9;
    /// `--bar-blur`.
    pub const BAR_BLUR: f32 = 44.0;
    pub const BAR_SATURATION: f32 = 1.6;
    pub const SIDEBAR_BLUR: f32 = 14.0;
    pub const SIDEBAR_UNDER_BLUR: f32 = 30.0;
    pub const SIDEBAR_BLUR_WIDE: f32 = 57.0;
    pub const SIDEBAR_NEAR_SHARE: f32 = 0.3;
    pub const SIDEBAR_WIDE_SHARE: f32 = 0.4;
    pub const SIDEBAR_BLEED: f32 = 3.0 * SIDEBAR_BLUR_WIDE;
    pub const GLOW_SCRIM_REACH: f32 = 96.0;
    pub const GLOW_SCRIM_BLUR: f32 = 64.0;
    pub const GLOW_SCRIM_MAX: f32 = 0.32;
    pub const HEAD_SHADE_H: f32 = 100.0;
    pub const HEAD_SHADE_HOLD: f32 = 0.5;
    pub const HEAD_SHADE_MAX: f32 = 0.5;
    pub const LYRIC_DIM_NEAR: f32 = 0.46;
    pub const LYRIC_DIM_STEP: f32 = 0.07;
    pub const LYRIC_DIM_MIN: f32 = 0.14;
    /// White's opacity on the unsung part of the current lyric line.
    pub const LYRIC_UNSUNG: f32 = 0.58;
    /// A hovered lyric line's opacity.
    pub const LYRIC_HOVER: f32 = 0.9;
    /// A lyric line's blur by distance from the current line, in CSS pixels.
    pub const LYRIC_BLUR_NEAR: f32 = 1.2;
    pub const LYRIC_BLUR_STEP: f32 = 0.9;
    pub const LYRIC_BLUR_MAX: f32 = 5.5;
    pub const LYRIC_LIVE_BLUR_MIN: f32 = 0.02;
    /// a lyric line's height as a share of its type size; `--lyric-glow` measures from it.
    pub const LYRIC_LINE_HEIGHT: f32 = 1.22;
    /// `--lyric-glow`: radii are shares of the line height.
    pub const LYRIC_GLOW_TIGHT: f32 = 0.025;
    pub const LYRIC_GLOW_TIGHT_ALPHA: f32 = 0.7;
    pub const LYRIC_GLOW_WIDE: f32 = 0.05;
    pub const LYRIC_GLOW_WIDE_ALPHA: f32 = 0.38;
    /// `--lyric-fill-pace` (characters a second), `--lyric-hold-min`, `--lyric-glow-fade` (seconds).
    pub const LYRIC_FILL_PACE: f32 = 14.0;
    pub const LYRIC_HOLD_MIN: f32 = 0.5;
    pub const LYRIC_GLOW_FADE: f32 = 0.3;
    pub const LYRIC_LINE_MAX: f32 = 6.0;
    /// `--lyric-peek`, `--lyric-top-clear`: shares of the type size.
    pub const LYRIC_PEEK: f32 = 1.0;
    pub const LYRIC_TOP_CLEAR: f32 = 0.1;
    /// `--lyric-backing-scale`.
    pub const LYRIC_BACKING_SCALE: f32 = 0.62;
    pub const LYRIC_SECOND_SCALE: f32 = 0.62;
    pub const LYRIC_SECOND_INK: f32 = 0.62;
    pub const LYRIC_SECOND_GAP: f32 = 5.0;
    /// `--lyric-gap-*`: sizes are shares of the type size, times in seconds.
    pub const LYRIC_GAP_MIN: f32 = 5.0;
    pub const LYRIC_GAP_BARS: usize = 4;
    pub const LYRIC_GAP_WIDTH: f32 = 0.23;
    pub const LYRIC_GAP_BAR_GAP: f32 = 0.18;
    pub const LYRIC_GAP_BAR_MIN: f32 = 0.23;
    pub const LYRIC_GAP_HEIGHT: f32 = 1.14;
    pub const LYRIC_GAP_SWELL: f32 = 0.65;
    pub const LYRIC_GAP_POP: f32 = 0.14;
    /// `--lyric-gap-swell-grow`, `--lyric-gap-pop-lead` (seconds).
    pub const LYRIC_GAP_SWELL_GROW: f32 = 0.35;
    pub const LYRIC_GAP_UNLIT: f32 = 0.24;
    pub const LYRIC_GAP_GLOW: f32 = 2.5;
    pub const LYRIC_GAP_SWELL_GLOW: f32 = 0.6;
    pub const LYRIC_GAP_GLOW_ROOM: f32 = 3.0;
    pub const LYRIC_GAP_POP_LEAD: f32 = 0.05;
    /// `--lyric-gap-bounce-*`: bar i loops at `rate + i * spread` radians a second, offset by `i * phase`.
    pub const LYRIC_GAP_BOUNCE_RATE: f32 = 2.1;
    pub const LYRIC_GAP_BOUNCE_SPREAD: f32 = 0.37;
    pub const LYRIC_GAP_BOUNCE_PHASE: f32 = 1.9;
    /// `--lyric-gap-bar-still`: the bars' level, 0 to 1, when they don't bounce.
    pub const LYRIC_GAP_BAR_STILL: f32 = 0.5;
    /// `--lyric-plain`, `--lyric-plain-gap`: unsynced lyrics' ink, and the full screen player's gap between their lines.
    pub const LYRIC_PLAIN: f32 = 0.85;
    pub const LYRIC_PLAIN_GAP: f32 = 18.0;
    pub const BAR_GLOW_STRENGTH: f32 = 0.36;
    pub const BAR_GLOW_RISE: f32 = 125.0;
    pub const BAR_GLOW_SIDE: f32 = 160.0;
    pub const BAR_GLOW_SPILL: f32 = 80.0;
    pub const BAR_GLOW_FALLOFF: f32 = 1.5;
    pub const BAR_GLOW_MASK_STEP: f32 = 4.0;
    pub const BAR_GLOW_SPREAD_START: f32 = 0.3;
    pub const BAR_GLOW_SPREAD: f32 = 0.4;
    pub const BAR_GLOW_DRIFT_PERIOD: f32 = 18.0;
    pub const BAR_GLOW_DRIFT_REACH: f32 = 0.1;
    pub const BAR_GLOW_DRIFT_PHASE: f32 = 2.1;
    pub const BAR_GLOW_DRIFT_RATE: f32 = 30.0;
    pub const BAR_GLOW_DRIFT_STEPS: u32 = 72;
    pub const BAR_UNDER_BLUR: f32 = 10.0;
    /// `--bar-under-blur-under`: how far the strip reaches up behind the bar, to its middle, where its round ends are widest.
    pub const BAR_UNDER_BLUR_UNDER: f32 = BAR_R;
    pub const BAR_UNDER_BLUR_FADE: f32 = 8.0;
    pub const MINI_W: f32 = 366.0;
    pub const MINI_H: f32 = 100.0;
    pub const MINI_LARGE: f32 = 366.0; // the large one is a square.
    pub const MINI_R: f32 = R_FLOAT;
    pub const MINI_PAD: f32 = 12.0;
    pub const MINI_GAP: f32 = 12.0;
    pub const MINI_BUTTON: f32 = 34.0;
    pub const MINI_CHROME_BUTTON: f32 = 28.0;
    pub const MINI_GLASS: f32 = 0.86;
    pub const MINI_SCRIM_START: f32 = 0.34;
    pub const MINI_SCRIM_STRENGTH: f32 = 0.92;
    pub const MINI_CORNER_MARGIN: f32 = 16.0;
    /// The one-time hint's width, at least the card's, and its gap from the card, on desktops
    /// without layer-shell.
    pub const MINI_HINT_W: f32 = 380.0;
    /// Resizing, from the compact size up to `MINI_MAX` either way. At least `MINI_STACK_H` tall with
    /// height at least `MINI_STACK_RATIO` of width it uses the stacked layout. Otherwise it's compact
    /// with a square cover. `MINI_GRIP` is the resize band, doubled at the corners.
    pub const MINI_MAX: f32 = 640.0;
    pub const MINI_STACK_H: f32 = 220.0;
    pub const MINI_STACK_RATIO: f32 = 0.6;
    pub const MINI_GRIP: f32 = 8.0;
    pub const MINI_HINT_GAP: f32 = 10.0;
    /// The mini player's hairline seek bar, its hover thumb and its time chip's edge limit. A sync's
    /// progress bar height, and its width under the empty state's text.
    pub const SYNC_BAR_H: f32 = 3.0;
    pub const SYNC_METER_W: f32 = 280.0;
    pub const SCRUB_THIN: f32 = 3.0;
    pub const SCRUB_THIN_HOVER: f32 = 5.0;
    /// `--scrub-line`, `--scrub-line-hover`, `--scrub-slot` (the grab height, taller than the line).
    pub const SCRUB_LINE: f32 = 4.0;
    pub const SCRUB_LINE_HOVER: f32 = 7.0;
    pub const SCRUB_SLOT: f32 = 14.0;
    pub const SCRUB_CHIP_EDGE: f32 = 46.0;
    /// `--live-line`: a station's line where a song's progress would be, the player's ink at this opacity.
    pub const LIVE_LINE: f32 = 0.3;
    /// A pressed small control's opacity, play and skip's scale when hovered and pressed, and an
    /// icon button's opacity at rest.
    pub const PRESS_DIM: f32 = 0.7;
    pub const HOVER_GROW: f32 = 1.08;
    pub const PRESS_SHRINK: f32 = 0.94;
    /// `PressPhase` scales: `--press-hold`, `--press-squash`, `--press-over`.
    pub const PRESS_HOLD: f32 = 0.86;
    pub const PRESS_SQUASH: f32 = 0.72;
    pub const PRESS_OVER: f32 = 1.08;
    /// gaps in the dock's stack under its artwork.
    pub const PLAYER_META_GAP: f32 = 16.0;
    pub const PLAYER_TRANSPORT_GAP: f32 = 12.0;
    pub const PLAYER_VOLUME_GAP: f32 = 8.0;
    /// `--expanded-panel-top`, `--expanded-edge`.
    pub const EXPANDED_PANEL_TOP: f32 = 88.0;
    pub const EXPANDED_EDGE: f32 = 24.0;
    /// the full screen player's place in a narrow window, over lyrics or the queue.
    pub const STACKED_X: f32 = 26.0;
    pub const STACKED_TOP: f32 = 60.0;
    /// `--lyric-expanded`: a share of the width, clamped; plain lyrics are `LYRIC_PLAIN_SCALE` of it.
    pub const LYRIC_EXPANDED_SHARE: f32 = 0.027;
    pub const LYRIC_EXPANDED_MIN: f32 = 28.0;
    pub const LYRIC_EXPANDED_MAX: f32 = 44.0;
    pub const LYRIC_PLAIN_SCALE: f32 = 1.0;
    /// `--lyric-word-lift*`: a share of the type size; none while motion is reduced.
    pub const LYRIC_WORD_LIFT: f32 = 0.09;
    /// `--lyrics-credit-scale`, `--lyrics-credit-opacity`.
    pub const LYRICS_CREDIT_SCALE: f32 = 0.5;
    pub const LYRICS_CREDIT_LINE: f32 = 1.35;
    pub const LYRICS_CREDIT_OPACITY: f32 = 0.6;
    /// `--cover-tall-ratio`: the full screen cover's height over its width with a tall loop video.
    pub const COVER_TALL_RATIO: f32 = 4.0 / 3.0;
    /// how far the cover has grown, as a share, once the tall loop has fully taken over from the square one.
    pub const COVER_FADE_SHARE: f32 = 0.85;
    /// a tall loop matching at less than this scale is cut from the square one, which then fills the growing cover.
    pub const COVER_FIT_WHOLE: f32 = 0.9;
    /// how far ahead of the loop it takes over from the other shape starts, in seconds.
    pub const COVER_JOIN_LEAD: f64 = 0.15;
    /// `--cover-paused-scale`.
    pub const COVER_PAUSED_SCALE: f32 = 0.73;
    pub const ICON_REST: f32 = 0.88;
    /// How much smaller the switch is inside a menu row.
    pub const SWITCH_COMPACT: f32 = 0.86;
    /// `--switch-*`: the system switch. held, the knob turns into a glass lens of `LENS` size over the track.
    pub const SWITCH_W: f32 = system_pt(54.0);
    pub const SWITCH_H: f32 = system_pt(24.0);
    pub const SWITCH_KNOB_W: f32 = system_pt(32.0);
    pub const SWITCH_KNOB_H: f32 = system_pt(20.0);
    pub const SWITCH_INSET: f32 = system_pt(2.0);
    pub const SWITCH_LENS_W: f32 = system_pt(50.0);
    pub const SWITCH_LENS_H: f32 = system_pt(31.0);
    /// a disabled switch's track shows at this opacity, its knob whole.
    pub const SWITCH_DISABLED: f32 = 0.5;
    /// Shuffle and repeat's opacity while off, and the player switcher's unselected segments.
    pub const MODE_REST: f32 = 0.62;
    /// A disabled mode button, like Shuffle during a station.
    pub const MODE_DISABLED: f32 = 0.35;
    pub const SWITCHER_REST: f32 = 0.85;
    pub const SWITCHER_CELL_W: f32 = 50.0;
    pub const SWITCHER_CELL_MIN_W: f32 = 30.0;
    pub const SWITCHER_CELL_H: f32 = 40.0;
    pub const SWITCHER_INSET: f32 = 4.0;
    pub const SWITCHER_H: f32 = SWITCHER_CELL_H + 2.0 * SWITCHER_INSET;
    pub const SWITCHER_SIDE_GAP: f32 = 10.0;
    pub const REFLECT_BLUR: f32 = 32.0;
    pub const REFLECT_SATURATION: f32 = 1.2;
    /// The dock reflection's opacity.
    pub const REFLECT_OPACITY: f32 = 0.52;
    /// The artist header. The photo's maximum aspect, its gap beside the name, the name's gap to its
    /// controls, and the gaps of the Top Songs and Latest Release columns side by side or stacked.
    pub const ARTIST_ART_MAX_RATIO: f32 = 1.6;
    pub const ARTIST_HEAD_GAP: f32 = 32.0;
    pub const ARTIST_HEAD_TITLE_GAP: f32 = 16.0;
    pub const ARTIST_COLUMNS_GAP: f32 = 44.0;
    pub const ARTIST_COLUMNS_STACK_GAP: f32 = 24.0;
    pub const ARTIST_TOP_ROWS: usize = 6;
    pub const PAGE_GLOW_SATURATION: f32 = 1.2;
    pub const PAGE_GLOW_STEP: f32 = 0.02;
    pub const PAGE_GLOW_CELLS: u32 = 8;
    pub const PAGE_TONE_L: f32 = 0.32;
    pub const PAGE_TONE_FLOOR_L: f32 = 0.18;
    pub const PAGE_TONE_STEP: f32 = 0.01;
    pub const PAGE_TONE_CONTRAST: f32 = 4.5;
    /// a page in a picture's own color keeps it, and its dim inks brighten to `PAGE_TONE_CONTRAST` over the page and to
    /// this over glass, at most to `PAGE_INK_BRIGHTEST`.
    pub const PAGE_PILL_CONTRAST: f32 = 3.0;
    pub const PAGE_INK_BRIGHTEST: f32 = 0.96;
    pub const PAGE_GLASS_LIGHT: f32 = 0.12;
    pub const GAMUT_FIT_MIN_C: f32 = 0.02;
    pub const GAMUT_FIT_STEP: f32 = 0.005;
    pub const PAGE_TONE_CHROMA_GAIN: f32 = 1.2;
    pub const PAGE_TONE_CHROMA_MAX: f32 = 0.105;
    pub const PAGE_LIFT_L: f32 = 0.045;
    pub const PAGE_LIFT_C: f32 = 1.08;
    pub const PAGE_GLASS_L: f32 = 0.1;
    pub const PAGE_GLASS_TINT: f32 = 0.38;
    /// `--page-glass-white`, `--page-glass-saturation`: a toned page's glass as the Mac's system glass draws it, its
    /// own white over the page, the tint over that, and the page under it not saturated.
    pub const PAGE_GLASS_WHITE: f32 = 0.082;
    pub const PAGE_GLASS_SATURATION: f32 = 1.0;
    pub const PAGE_INK_T3: (f32, f32, f32) = (0.78, 0.7, 0.05);
    pub const PAGE_INK_T2: (f32, f32, f32) = (0.86, 0.6, 0.045);
    pub const PAGE_INK_LINE: (f32, f32, f32) = (0.86, 0.6, 0.13);
    pub const PAGE_INK_ROW: (f32, f32, f32) = (0.9, 0.5, 0.08);
    pub const PAGE_TONE_SOLID: f32 = 0.28;
    pub const PAGE_TONE_FADE: f32 = 0.62;
    pub const PAGE_TONE_FADE_OPACITY: f32 = 0.55;
    pub const PAGE_TONE_REACH: f32 = 1100.0;
    pub const PAGE_TONE_REACH_WINDOW: f32 = 1.25;
    pub const PAGE_TINT_H: f32 = 460.0;
    pub const PAGE_TINT_TOP: f32 = 0.56;
    pub const PAGE_TINT_MID: f32 = 0.34;
    pub const PAGE_TINT_MID_AT: f32 = 0.62;
    pub const HERO_GLOW_OPACITY: f32 = 0.6;
    /// the blur's deviation as a share of the card's height.
    pub const HERO_GLOW_BLUR: f32 = 0.17;
    pub const HERO_GLOW_SATURATION: f32 = 1.3;
    /// the art under the blur fills a box this much larger than the card, centered.
    pub const HERO_GLOW_OVERSIZE: f32 = 1.4;
    /// Discover's featured cards: their picture's height and the gap between two.
    pub const FEATURE_H: f32 = 284.0;
    pub const FEATURE_GAP: f32 = 13.0;
    /// the Radio page's On Air card: the station's picture, its padding and line gap, the live dot, and how far the
    /// picture's tint is darkened under the glow.
    pub const STATION_HERO_ART: f32 = 186.0;
    pub const STATION_HERO_PAD: f32 = 32.0;
    pub const STATION_HERO_LINE_GAP: f32 = 6.0;
    pub const STATION_HERO_TITLE: f32 = display_text(32.0);
    pub const STATION_LIVE_DOT: f32 = 7.0;
    pub const STATION_HERO_SHADE: f32 = 0.55;
    /// a group's heading in the station list: its icon and the room above and below it.
    pub const STATION_GROUP_ICON: f32 = 24.0;
    pub const STATION_GROUP_TOP: f32 = 18.0;
    pub const STATION_GROUP_BOTTOM: f32 = 6.0;
    pub const PAGE_GLOW_OPACITY: f32 = 0.72;
    pub const PLAYER_GLOW_OPACITY: f32 = 0.55;
    /// The brightness multiplier applied in the page and player glows.
    pub const PAGE_GLOW_BRIGHTNESS: f32 = 0.72;
    pub const PLAYER_GLOW_BRIGHTNESS: f32 = 0.82;
    pub const PLAYER_GLOW_SATURATION: f32 = 1.3;
    /// The expanded backdrop glow's deviation, in CSS pixels.
    pub const PLAYER_GLOW_BLUR: f32 = 110.0;
    pub const DUET_INK_L: f32 = 0.86;
    pub const DUET_INK_C: f32 = 0.14;
    pub const DUET_GLOW_TINT: f32 = 0.35;
    pub const DUET_LIGHT: f32 = 0.26;
    pub const DUET_LIGHT_DOCK_SHARE: f32 = 0.5;
    pub const DUET_LIGHT_SPOT: (f32, f32) = (0.7, 0.35);
    pub const DUET_LIGHT_REACH: f32 = 0.55;
    pub const DUET_LIGHT_FAR: f32 = 0.35;
    pub const DUET_LIGHT_PLAIN: f32 = 0.32;
    /// the soft edge under the top bar: the page's backdrop shown again over what scrolls under
    /// the bar, this opaque at the window's top, thinning linearly to nothing at its foot.
    pub const SCROLL_EDGE_OPACITY: f32 = 0.85;
    /// how far the soft edge reaches past the top bar's foot.
    pub const SCROLL_EDGE_REACH: f32 = 10.0;
    /// a slight blur of what's right under the bar, fading out by `SCROLL_EDGE_BLUR_REACH` below the window's top.
    pub const SCROLL_EDGE_BLUR: f32 = 3.0;
    pub const SCROLL_EDGE_BLUR_REACH: f32 = 24.0;
    /// the artist banner's art: across the page from the window's top, this tall per width, filled from its center.
    pub const APPLE_BANNER_ASPECT: f32 = 1.0 / 2.0;
    /// the cells a banner's light is read in: all of them, those beside the sidebar and those under the window buttons.
    pub const APPLE_LIGHT_COLUMNS: u32 = 8;
    pub const APPLE_LIGHT_ROWS: u32 = 4;
    pub const APPLE_LIGHT_SIDE: u32 = 2;
    pub const APPLE_LIGHT_TOP: u32 = 2;
    /// the banner's header, where its title and buttons sit, grows by this share of the page width over `HEAD_BASE`.
    pub const APPLE_BANNER_HEAD_SHARE: f32 = 11.0 / 32.0;
    pub const APPLE_BANNER_HEAD_BASE: f32 = system_pt(219.0);
    /// Apple's art fades evenly into the color under it from `FADE_FROM` to `FADE_TO` of its height, its last row
    /// stretched down past its foot to there. nothing darkens it.
    pub const APPLE_BANNER_FADE_FROM: f32 = 0.5;
    pub const APPLE_BANNER_FADE_TO: f32 = 1.3;
    /// the blur at its foot, from none at `FROM` to full at `FULL`, shares of its height.
    pub const APPLE_BANNER_FOOT_BLUR: f32 = 36.0;
    pub const APPLE_BANNER_FOOT_BLUR_FROM: f32 = 0.8;
    pub const APPLE_BANNER_FOOT_BLUR_FULL: f32 = 1.15;
    /// how many stacked blurs a live one is made of.
    pub const APPLE_BANNER_FOOT_BLUR_STEPS: usize = 2;
    pub const APPLE_BANNER_CONTENT_BOTTOM: f32 = 40.0;
    pub const APPLE_LOGO_MAX_W: f32 = 420.0;
    pub const APPLE_LOGO_MAX_H: f32 = 120.0;
    /// the logo keeps its own color only with this contrast over the banner's lower part and the page.
    pub const APPLE_LOGO_CONTRAST_MIN: f32 = 3.0;
    pub const APPLE_LOGO_SAMPLE_FROM: f32 = 0.55;
    /// the banner moves at this share of the scroll.
    pub const APPLE_BANNER_PARALLAX: f32 = 0.5;
    /// the banner blurs and fades into the page color while these shares of its art's height scroll by.
    pub const APPLE_COLLAPSE_FROM: f32 = 0.28;
    pub const APPLE_COLLAPSE_TO: f32 = 0.6;
    pub const APPLE_COLLAPSE_BLUR: f32 = 40.0;
    /// a motion frame is letterboxed when rows and columns this share dark (at most `APPLE_BAR_INK`) frame its art,
    /// the widest at least `APPLE_BAR_LEAST` of the side, read at `APPLE_BAR_SAMPLE` a side.
    pub const APPLE_BAR_INK: u8 = 8;
    pub const APPLE_BAR_SHARE: f32 = 0.98;
    pub const APPLE_BAR_LEAST: f32 = 0.05;
    pub const APPLE_BAR_SAMPLE: u32 = 384;
    /// a letterboxed band's foot reaches this share of the title's height into the title.
    pub const APPLE_BAND_TITLE_REACH: f32 = 0.22;
    /// the side player's video: shade from top to bottom, faded out from `MOTION_FADE_FROM` down.
    pub const MOTION_SHADE_TOP: f32 = 0.0;
    pub const MOTION_SHADE: f32 = 0.0;
    pub const MOTION_FADE_FROM: f32 = 0.75;
    /// art is asked for at sizes rounded up to this many pixels, so a resize asks again only now and then.
    pub const APPLE_ART_SIZE_STEP: f32 = 64.0;
    /// how many of Home's artists keep their banners and top songs ready.
    pub const ARTIST_PREFETCH_HOME: usize = 8;
    /// seconds Home rests before its prefetch, and the pointer rests on an artist card before its own.
    pub const HOME_PREFETCH_WAIT: f32 = 1.5;
    pub const HOVER_PREFETCH_WAIT: f32 = 0.15;
    /// `--banner-wait`, `--search-prefetch-wait`: an artist page nothing is known of waits this long for Apple's
    /// answer before it draws without it, and search results are looked up once typing has stopped this long.
    pub const BANNER_WAIT: f32 = 0.4;
    pub const SEARCH_PREFETCH_WAIT: f32 = 0.3;
    pub const PANEL_GAP: f32 = 6.0;
    pub const SIDEBAR_ROW_INSET: f32 = 12.0;
    pub const WINDOW_MIN_W: f32 = 620.0;
    /// page widths in tokens where layouts change. the Mac's `pageBreaks` lists the same widths.
    pub const BREAK_STACK: f32 = 620.0;
    pub const BREAK_FORM: f32 = 720.0;
    pub const BREAK_COMPACT: f32 = 760.0;
    pub const BREAK_WIDE: f32 = 900.0;
    pub const BREAK_FULL: f32 = 1000.0;
    pub const WINDOW_MIN_H: f32 = 480.0;
    #[cfg_attr(target_os = "windows", allow(dead_code))]
    pub const WINDOW_RADIUS: f32 = 16.0;
    #[cfg_attr(not(target_os = "windows"), allow(dead_code))]
    pub const WINDOW_RADIUS_WINDOWS: f32 = 8.0;
    pub const FRAME_OUTLINE_WIDTH: f32 = 1.0;
    pub const FRAME_OUTLINE_ALPHA: f32 = 0.11;
    pub const FRAME_SHADOW_BLUR: f32 = 20.0;
    pub const FRAME_SHADOW_ALPHA: f32 = 0.42;
    pub const FRAME_SHADOW_ALPHA_INACTIVE: f32 = 0.2;
    /// Room around the window for the shadow. GPUI's blur reaches about 1.8 times its radius, so a
    /// smaller margin would cut it off. Only `FRAME_GRIP_OUTSIDE` of it takes the pointer.
    pub const FRAME_SHADOW_MARGIN: f32 = 36.0;
    /// How far the resize grips reach out over the shadow and into the window. Thin like native
    /// grips, which run about 4 to 8 px.
    pub const FRAME_GRIP_OUTSIDE: f32 = 8.0;
    pub const FRAME_GRIP_INSIDE: f32 = 4.0;
    /// How far a corner grip extends past the edge grips, so corners are easier to catch.
    pub const FRAME_GRIP_CORNER: f32 = 10.0;
    /// `--bar-w`: the bottom bar's widest, narrower pages keep `PANEL_GAP` at its sides.
    pub const BAR_W: f32 = 1010.0;
    /// `--bar-h`: the bottom bar's height, a capsule (`--bar-r`). `--bar-inset` from the window's bottom edge is `Theme::bar_inset`.
    pub const BAR_H: f32 = system_pt(54.0);
    pub const BAR_R: f32 = BAR_H / 2.0;
    /// `--bar-pad`: inside the bar's ends and between its three groups, `--bar-info-pad` around the artwork and title.
    pub const BAR_PAD: f32 = system_pt(9.0);
    pub const BAR_INFO_PAD: f32 = system_pt(8.0);
    /// `--bar-transport-box`, `--bar-play-box`: previous, next, shuffle and repeat, and play, side by side with no gap.
    pub const BAR_TRANSPORT_BOX: f32 = system_pt(28.0);
    pub const BAR_PLAY_BOX: f32 = system_pt(36.0);
    /// `--bar-play`, `--bar-mode`: the play and the shuffle and repeat sizes (`BAR_SKIP` for previous and next).
    pub const BAR_PLAY: f32 = system_pt(22.5);
    pub const BAR_MODE: f32 = system_pt(14.0);
    /// `--bar-icon-box`, `--bar-icon`, `--bar-icon-gap`: the bar's other buttons and the space between them.
    pub const BAR_ICON_BOX: f32 = system_pt(36.0);
    pub const BAR_ICON: f32 = system_pt(15.0);
    pub const BAR_ICON_GAP: f32 = system_pt(1.0);
    /// `--bar-group-gap`: between the right group's clusters, 9 pt with the icon gap on each side.
    pub const BAR_GROUP_GAP: f32 = system_pt(7.0);
    pub const BAR_TITLE_WEIGHT: FontWeight = STRONG_WEIGHT;
    /// The player chip over the bar, centered above the play controls. Its maximum width and gap.
    pub const CHIP_ABOVE_MAX_W: f32 = 360.0;
    pub const CHIP_ABOVE_GAP: f32 = 10.0;
    pub const TOPBAR_H: f32 = 76.0;
    pub const PILL_H: f32 = 56.0;
    pub const CONTROL_H: f32 = 40.0;
    pub const SCROLL_ARROW_W: f32 = 34.0;
    pub const SCROLL_ARROW_H: f32 = 62.0;
    pub const SCROLL_ARROW_GLYPH: f32 = 31.0;
    /// `--segmented-*`: the system segmented control, every segment as wide as the widest. `GLASS` is the larger
    /// page size, a full pill.
    pub const SEGMENTED_H: f32 = system_pt(24.0);
    pub const SEGMENTED_R: f32 = system_pt(6.0);
    pub const SEGMENTED_GLASS_H: f32 = system_pt(28.0);
    pub const SEGMENTED_PAD_X: f32 = system_pt(12.0);
    pub const SEGMENTED_GLASS_PAD_X: f32 = system_pt(14.0);
    pub const SEGMENTED_DIVIDER_W: f32 = system_pt(1.0);
    pub const SEGMENTED_DIVIDER_INSET: f32 = system_pt(5.0);
    pub const ICON_W: f32 = 38.0;
    pub const ICON_BUTTON_H: f32 = 34.0;
    pub const ICON_BUTTON_GLYPH: f32 = 20.0;
    /// a Mac symbol size as the icon box that draws a glyph as large: `ICON_BUTTON_GLYPH` against the Mac icon button's 17.
    pub const SYMBOL_TO_ICON: f32 = ICON_BUTTON_GLYPH / 17.0;
    pub const BAR_ART: f32 = system_pt(34.0);
    pub const BAR_ART_R: f32 = system_pt(5.0);
    pub const BAR_ART_TOP: f32 = system_pt(10.0);
    pub const BAR_ART_LEAD: f32 = BAR_PAD + BAR_INFO_PAD;
    pub const BAR_LINE_GAP: f32 = system_pt(3.5);
    /// `--bar-art-grow`, `--bar-art-expand`.
    pub const BAR_ART_EXPAND: f32 = 22.0;
    pub const BAR_ART_GROW: f32 = 1.08;
    pub const BAR_SCRUB_REST: f32 = system_pt(2.0);
    pub const BAR_SCRUB_HOVER: f32 = 5.0;
    pub const BAR_SCRUB_RISE: f32 = 6.0;
    pub const BAR_SCRUB_REACH: f32 = 8.0;
    pub const BAR_ROWS_BLUR: f32 = 5.0;
    pub const BAR_ROWS_DIM: f32 = 0.45;
    /// `--active-fill-size`: a multiple of the glyph.
    pub const ACTIVE_FILL_SIZE: f32 = 1.7;
    /// `--active-fill-start`: a share of the full size.
    pub const ACTIVE_FILL_START: f32 = 0.9;
    /// `--active-fill-pad`: twice this at the sides.
    pub const ACTIVE_FILL_PAD: f32 = 3.0;
    pub const ACTION_W: f32 = 41.0;
    pub const SONG_ACTIONS_PAD: f32 = 12.0;
    /// a compact song row's length to its actions, with the row's gap.
    pub const ROW_TIME_GAP: f32 = 4.0;
    pub const ROW_H: f32 = 78.0;
    /// song table number columns: Time and Plays, right-aligned with `NUM_CELL_PAD` after them; the song name ends with `NAME_CELL_PAD`, other cells with `CELL_PAD`.
    pub const TIME_COL_W: f32 = 78.0;
    pub const PLAYS_COL_W: f32 = 76.0;
    pub const NUM_CELL_PAD: f32 = 20.0;
    pub const CELL_PAD: f32 = 14.0;
    pub const NAME_CELL_PAD: f32 = 12.0;
    /// `--popularity-col-w`, `--popularity-bar-w`, `--popularity-bar-gap`, `--popularity-bar-h`: the Heat meter, drawn on whole device pixels.
    pub const POPULARITY_COL_W: f32 = 64.0;
    pub const POPULARITY_BAR_W: f32 = 2.0;
    pub const POPULARITY_BAR_GAP: f32 = 2.0;
    pub const POPULARITY_BAR_H: f32 = 14.0;
    /// `--list-page-w` and the list page's gaps.
    pub const LIST_PAGE_W: f32 = 980.0;
    pub const LIST_PAGE_GAP: f32 = 30.0;
    pub const LIST_ROW_PAD_X: f32 = 10.0;
    /// A list page's song or collection row height.
    pub const LIST_ROW_H: f32 = 68.0;
    /// Share links. The cover's gap to its title, the end-date and visits columns, and the button gap.
    pub const SHARE_SUBJECT_GAP: f32 = 12.0;
    pub const SHARE_ENDS_W: f32 = 170.0;
    pub const SHARE_VISITS_W: f32 = 170.0;
    pub const SHARE_ACTIONS_GAP: f32 = 2.0;
    pub const ROW_COMPACT_H: f32 = 44.0;
    pub const THUMB: f32 = 42.0;
    /// Card and grid sizes, and their narrow-window values (`NARROW_*`) with title sizes.
    pub const CARD_W: f32 = 200.0;
    pub const CARD_GAP: f32 = 32.0;
    pub const TILE_GAP: f32 = 20.0;
    pub const GRID_CARD: f32 = 224.0;
    pub const SECTION_GAP: f32 = 42.0;
    /// A section heading's gap above its rows or cards, and to a button at its right.
    pub const SHELF_HEAD_GAP: f32 = 16.0;
    pub const TOP_ROW_GAP: f32 = 24.0;
    /// `--shelf-fade` and `--shelf-gap` with the dock fully in: a shelf fades out over the first and stops the second short of the dock.
    pub const SHELF_FADE: f32 = 130.0;
    pub const SHELF_GAP: f32 = 4.0;
    /// the shelf fade's mask stops (place from the clear edge, opacity).
    pub const SHELF_FADE_STOPS: [(f32, f32); 2] = [(0.28, 0.22), (0.62, 0.62)];
    /// how far past the window the page list builds blocks, so a later section is asked for once.
    pub const NEAR_VIEW_MARGIN: f32 = 420.0;
    /// The gap below a playlist's action pills before the sorted-order note. The table follows the
    /// note directly, so the column labels sit about as far below it.
    pub const ORDER_NOTE_GAP: f32 = 28.0;
    pub const HERO_ART: f32 = 250.0;
    pub const NARROW_CARD_W: f32 = 148.0;
    pub const NARROW_CARD_GAP: f32 = 14.0;
    pub const NARROW_TILE_GAP: f32 = 14.0;
    pub const NARROW_GRID_CARD: f32 = 150.0;
    pub const NARROW_SECTION_GAP: f32 = 30.0;
    pub const NARROW_TEXT_SECTION: f32 = text_style(16.0);
    pub const NARROW_TEXT_TITLE: f32 = text_style(22.0);
    pub const NARROW_TEXT_HERO: f32 = text_style(35.0);
    pub const NARROW_HERO_ART: f32 = 180.0;
    /// Compact two-line rows, such as album tracks and genre rows.
    pub const MINI_ROW_H: f32 = 65.0;
    /// room before a compact row's art, and between its art, text and actions.
    pub const MINI_ROW_LEAD: f32 = 5.0;
    pub const MINI_ROW_GAP: f32 = 12.0;
    pub const HEAD_META_GAP: f32 = 14.0;
    /// a list page's head to its action pills, and the pills to its list (`headActionsGap`, `sectionGap`).
    pub const HEAD_ACTIONS_GAP: f32 = SECTION_GAP + 6.0;
    pub const ACTION_ROW_GAP: f32 = 8.0;
    pub const ACTIONS_LIST_GAP: f32 = SECTION_GAP;
    pub const WIDE_ROW_MIN_W: f32 = 225.0;
    pub const WIDE_ROW_ROWS: usize = 3;
    pub const WIDE_ROW_H: f32 = 64.0;
    pub const WIDE_ROW_GAP: f32 = 10.0;
    pub const WIDE_ROW_PAD: f32 = 8.0;
    pub const WIDE_ROW_THUMB: f32 = 48.0;
    pub const GENRE_TILE_RATIO: f32 = 4.0 / 3.0;
    pub const GENRE_CHIP_W: f32 = 250.0;
    /// The name's inset from a genre tile's top and left, as fractions of the tile's width.
    pub const GENRE_TILE_PAD_Y: f32 = 0.07;
    pub const GENRE_TILE_PAD_X: f32 = 0.08;
    pub const NARROW_GENRE_CHIP_W: f32 = 200.0;
    /// A genre row's side padding and the gap between its cover and text.
    pub const GENRE_ROW_PAD: f32 = 8.0;
    pub const GENRE_ROW_GAP: f32 = 13.0;
    /// The fan of covers in a genre tile's corner. A cover's width as a fraction of the tile's, the
    /// front cover's overhang past the right and bottom edges, each card's shift and rotation front to
    /// back at rest and on hover, and the single-cover case.
    pub const GENRE_FAN_SIZE: f32 = 0.46;
    pub const GENRE_FAN_RIGHT: f32 = -0.05;
    pub const GENRE_FAN_BOTTOM: f32 = -0.17;
    pub const GENRE_FAN: [FanCard; 3] = [FanCard { x: 0.0, y: 0.0, deg: 10.0 }, FanCard { x: -0.30, y: 0.0, deg: -2.0 }, FanCard { x: -0.56, y: 0.0, deg: -14.0 }];
    pub const GENRE_FAN_HOVER: [FanCard; 3] = [FanCard { x: 0.0, y: -0.03, deg: 13.0 }, FanCard { x: -0.34, y: -0.02, deg: -3.0 }, FanCard { x: -0.64, y: 0.0, deg: -18.0 }];
    pub const GENRE_FAN_SINGLE: FanCard = FanCard { x: 0.0, y: 0.0, deg: 6.0 };
    pub const TILE_FILL_ANGLE: f32 = 150.0;
    pub const TILE_FILL_SHADE: f32 = 0.7;
    pub const TILE_INK_L: f32 = 0.86;
    pub const TILE_INK_CHROMA: f32 = 0.11;
    pub const TILE_INK_BOOST: f32 = 1.6;
    pub const TINT_TEXT_SAFE_L: f32 = 0.47;
    /// `--album-*`.
    pub const ALBUM_HEAD_GAP: f32 = 25.0;
    pub const ALBUM_INFO_PAD_TOP: f32 = 20.0;
    pub const ALBUM_ARTIST_GAP: f32 = 14.0;
    pub const ALBUM_META_GAP: f32 = 12.0;
    pub const ALBUM_SECTION_GAP: f32 = 32.0;
    pub const ALBUM_FOOTER_TOP: f32 = 20.0;
    pub const ALBUM_FOOTER_LINE_GAP: f32 = 4.0;
    /// `--countdown-*`; `PAD_X` once it says "Out now".
    pub const COUNTDOWN_R: f32 = R_FLOAT;
    pub const COUNTDOWN_GAP: f32 = 20.0;
    pub const COUNTDOWN_PAD_Y: f32 = 14.0;
    pub const COUNTDOWN_PAD_X: f32 = 28.0;
    pub const COUNTDOWN_CELL_W: f32 = 92.0;
    pub const COUNTDOWN_NUMBER: f32 = display_text(34.0);
    pub const COUNTDOWN_LABEL: f32 = TEXT_XS;
    pub const COUNTDOWN_LABEL_GAP: f32 = 4.0;
    /// `--row-unavailable-opacity`.
    pub const ROW_UNAVAILABLE_OPACITY: f32 = 0.4;
    /// `--cover-label-inset`, `--cover-label-pad-y`, `--cover-label-pad-x`.
    pub const COVER_LABEL_INSET: f32 = 8.0;
    pub const COVER_LABEL_PAD_Y: f32 = 2.0;
    pub const COVER_LABEL_PAD_X: f32 = 8.0;
    /// `--cover-mark-*`: shares of the cover's width. GPUI text has no letter spacing, so `--cover-mark-tracking` has no counterpart.
    pub const COVER_MARK_INSET: f32 = 0.057;
    pub const COVER_MARK_TEXT: f32 = 0.052;
    pub const COVER_MARK_GLYPH: f32 = 0.076;
    pub const COVER_MARK_GAP: f32 = 0.029;
    pub const COVER_BRAND_LOCKUP: f32 = 0.055;
    pub const COVER_BRAND_TOP: f32 = 0.04;
    pub const COVER_BRAND_END: f32 = 0.045;
    /// `--art-glyph`: the stand-in glyph's icon box as a share of its artwork's size.
    pub const ART_GLYPH: f32 = 0.406;
    /// `--card-text-gap`.
    pub const CARD_TEXT_GAP: f32 = 10.0;
    /// most lines of the artist line under a mix or station tile.
    pub const TILE_LINES: u32 = 2;
    /// `--station-*`: shares of the tile's width, except `STATION_FACE_HOVER` (a scale), `STATION_SHADE` (the tint's
    /// share at the bottom of the shade) and the `*_SHADE_END` stops (shares of the height).
    pub const STATION_PAD: f32 = 0.057;
    pub const STATION_NAME: f32 = 0.10;
    pub const STATION_NAME_BOTTOM: f32 = 0.052;
    pub const STATION_FACE: f32 = 0.133;
    pub const STATION_FACE_GAP: f32 = 0.019;
    pub const STATION_FACES_BOTTOM: f32 = 0.19;
    pub const STATION_INSET: f32 = 0.029;
    pub const STATION_FACE_HOVER: f32 = 1.12;
    pub const STATION_FACE_SPREAD: f32 = 0.014;
    pub const STATION_SHADE: f32 = 0.88;
    pub const STATION_SHADE_END: f32 = 0.55;
    pub const STATION_MARK_SHADE_END: f32 = 0.34;
    pub const MIX_TILE_PAD: f32 = STATION_PAD;
    pub const MIX_WASH_CONTRAST: f32 = 1.1;
    pub const MIX_WASH_TINT: f32 = 0.25;
    pub const MIX_WASH_SHADE_END: f32 = 0.4;
    pub const MIX_FAN_SIZE: f32 = 0.40;
    pub const MIX_FAN_MID: f32 = 0.48;
    pub const MIX_FAN: [FanCard; 3] = [FanCard { x: -0.125, y: 0.013, deg: -12.0 }, FanCard { x: 0.0, y: 0.0, deg: 0.0 }, FanCard { x: 0.125, y: 0.013, deg: 12.0 }];
    pub const MIX_FAN_HOVER: [FanCard; 3] = [FanCard { x: -0.165, y: 0.023, deg: -16.0 }, FanCard { x: 0.0, y: -0.02, deg: 0.0 }, FanCard { x: 0.165, y: 0.023, deg: 16.0 }];
    pub const MIX_FAN_SINGLE: FanCard = FanCard { x: 0.0, y: 0.0, deg: 0.0 };
    pub const VIVID_BOTTOM_L: (f32, f32) = (0.56, 0.64);
    pub const VIVID_BOOST: f32 = 4.0;
    pub const VIVID_CHROMA: (f32, f32) = (0.05, 0.22);
    pub const VIVID_TOP_L: f32 = 0.55;
    pub const VIVID_TOP_C: f32 = 0.5;
    /// `--shadow-art` as (color, y offset, blur, spread).
    pub const SHADOW_ART: (u32, f32, f32, f32) = (0x000000b3, 20.0, 48.0, -20.0);
    /// The floating panel shadow as (color, y offset, blur, spread).
    pub const SHADOW_FLOAT: (u32, f32, f32, f32) = (0x000000b3, 18.0, 50.0, -14.0);
    /// `--shadow-menu`: the system menu's shadow, its blur the gaussian's deviation.
    pub const SHADOW_MENU: (u32, f32, f32, f32) = (0x0000003d, system_pt(10.0), system_pt(16.97), 0.0);

    /// One card of a fan.
    #[derive(Clone, Copy, Debug, PartialEq)]
    pub struct FanCard {
        pub x: f32,
        pub y: f32,
        pub deg: f32,
    }

    pub const DOCK_MIN_WINDOW: f32 = 1180.0;
    pub const SIDEBAR_MIN_WINDOW: f32 = 860.0;
    /// The narrow-window width, where the sidebar becomes a drawer.
    pub const NARROW_WINDOW: f32 = SIDEBAR_MIN_WINDOW;
    pub const DOCK_MIN_CONTENT: f32 = DOCK_MIN_WINDOW - SIDEBAR_W - DOCK_W;

    pub const FLOW_BASE_L: f32 = 0.60;
    pub const FLOW_BLOB_L: [f32; 4] = [0.68, 0.55, 0.64, 0.50];
    pub const FLOW_CHROMA: f32 = 0.21;
    pub const FLOW_HUE_STEPS: [f32; 4] = [0.0, -35.0, 30.0, 0.0];
    pub const FLOW_MUDDY: (f32, f32) = (70.0, 135.0);
    pub const FLOW_BLOB: (f32, f32) = (1.3, 0.9);
    pub const FLOW_STOPS: [(f32, f32); 5] = [(0.0, 0.8), (0.25, 0.6), (0.55, 0.36), (0.8, 0.14), (1.0, 0.0)];
    pub const FLOW_SHADE: f32 = 0.38;
    pub const FLOW_SHADE_REACH: f32 = 0.5;
    pub const PICK_PHOTO: f32 = 132.0;
    pub const PICK_GAP: f32 = 22.0;
    pub const PICK_CARD_PAD: f32 = 26.0;
    pub const PICK_HEAD_MIN: f32 = 360.0;
    pub const PICK_RING: f32 = 3.5;
    pub const PICK_RING_GAP: f32 = 3.0;
    pub const PICK_CHECK: f32 = 30.0;
    pub const PICK_CHECK_GLYPH: f32 = 13.5;
    pub const PICK_CHECK_INSET: f32 = 0.04;
    pub const PICK_PAGE: usize = 24;
    pub const PICK_SUGGEST: usize = 3;
    pub const PICK_OFFER_MAX: usize = 240;
    pub const ROUNDUP_BANNER_H: f32 = 230.0;
    pub const ROUNDUP_BANNER_PAD_X: f32 = 40.0;
    pub const ROUNDUP_BANNER_TITLE: f32 = display_text(54.0);
    pub const ROUNDUP_BANNER_TITLE_W: f32 = 600.0;
    pub const ROUNDUP_BANNER_YEAR: f32 = display_text(170.0);
    pub const ROUNDUP_BANNER_YEAR_PAD: f32 = 36.0;
    pub const ROUNDUP_BANNER_YEAR_GAP: f32 = 32.0;
    pub const ROUNDUP_BANNER_YEAR_MIN_W: f32 = 220.0;
    pub const ROUNDUP_BANNER_YEAR_FADE: f32 = 0.15;
    pub const ROUNDUP_BANNER_YEAR_ALPHA: f32 = 0.55;
    pub const ROUNDUP_BANNER_YEAR_DOT: f32 = 0.76;
    pub const ROUNDUP_BANNER_REGION: f32 = 1.0;
    pub const ROUNDUP_BANNER_SCAN_DEPTH: f32 = 0.72;
    pub const ROUNDUP_BANNER_QUIET: [f32; 4] = [0.0, 0.1, 0.6, 0.9];
    pub const ROUNDUP_BANNER_SCRIM: [(f32, f32); 3] = [(0.7, 0.0), (0.35, 0.45), (0.0, 0.75)];
    pub const ROUNDUP_BANNER_GAP: f32 = 8.0;
    pub const ROUNDUP_BANNER_BUTTON_GAP: f32 = 10.0;
    pub const ROUNDUP_BANNER_TITLE_MIN: f32 = 0.5;
    pub const ROUNDUP_SLIDE: (f32, f32) = (1400.0 / super::BASE_SCALE, 875.0 / super::BASE_SCALE);
    pub const ROUNDUP_MAX_W: f32 = 760.0 / super::BASE_SCALE;
    pub const ROUNDUP_ROW: f32 = 72.0;
    pub const ROUNDUP_NUMBER: f32 = display_text(190.0);
    pub const ROUNDUP_HERO: f32 = display_text(104.0);
    pub const ROUNDUP_NAME: f32 = display_text(120.0);
    pub const ROUNDUP_HEAD: f32 = display_text(64.0);
    pub const ROUNDUP_RANK: f32 = display_text(44.0);
    pub const ROUNDUP_RANK_LEAD: f32 = display_text(46.0);
    pub const ROUNDUP_STAT: f32 = display_text(46.0);
    pub const ROUNDUP_ROW_NAME: f32 = display_text(40.0);
    pub const ROUNDUP_LEAD_LINE: f32 = display_text(36.0);
    pub const ROUNDUP_SMALL_NAME: f32 = display_text(28.0);
    pub const ROUNDUP_GENRE_TITLE: f32 = display_text(84.0);
    pub const ROUNDUP_NUMBER_LABEL: f32 = display_text(48.0);
    pub const ROUNDUP_LEAD: f32 = display_text(30.0);
    pub const ROUNDUP_FACT: f32 = display_text(24.0);
    pub const ROUNDUP_MARK: f32 = 56.0 / super::BASE_SCALE;
    pub const ROUNDUP_GENRE_BARS: f32 = 1.6;
    pub const ROUNDUP_RULE: f32 = 0.3;
    pub const ROUNDUP_LABEL: f32 = text_style(11.0);
    pub const ROUNDUP_WIDE: f32 = 1100.0 / super::BASE_SCALE;
    pub const ROUNDUP_COLUMN: f32 = 540.0 / super::BASE_SCALE;
    pub const ROUNDUP_LIST_NAME: f32 = 440.0 / super::BASE_SCALE;
    pub const ROUNDUP_GAP: f32 = 70.0 / super::BASE_SCALE;
    pub const ROUNDUP_ART: f32 = 400.0 / super::BASE_SCALE;
    pub const ROUNDUP_FAN_ART: f32 = 300.0 / super::BASE_SCALE;
    pub const ROUNDUP_FACE_ART: f32 = 150.0 / super::BASE_SCALE;
    pub const ROUNDUP_PLAY_ART: f32 = 170.0 / super::BASE_SCALE;
    pub const ROUNDUP_DAY_ART: f32 = 120.0 / super::BASE_SCALE;
    pub const ROUNDUP_MONTH_ART: (f32, f32) = (232.0 / super::BASE_SCALE, 120.0 / super::BASE_SCALE);
    pub const ROUNDUP_BAR_H: f32 = 3.0 / super::BASE_SCALE;
    pub const ROUNDUP_BAR_GAP: f32 = 6.0;
    pub const ROUNDUP_BUTTON_H: f32 = 50.0;
    pub const ROUNDUP_BUTTON_PAD: f32 = 30.0;
    pub const ROUNDUP_BOTTOM: f32 = 34.0;
    pub const ROUNDUP_EVERY: f32 = 9.0;
    pub const ROUNDUP_RISE: f32 = 26.0 / super::BASE_SCALE;
    pub const ROUNDUP_REVEAL: f32 = 0.6;
    pub const ROUNDUP_REVEAL_REDUCED: f32 = 0.4;
    pub const ROUNDUP_ARRIVE_SCALE: f32 = 0.94;
    pub const ROUNDUP_ARRIVE_RISE: f32 = 18.0 / super::BASE_SCALE;
    pub const ROUNDUP_ARRIVE: f32 = 0.8;
    pub const ROUNDUP_TEASER_IN: f32 = 0.2;
    pub const ROUNDUP_TEASER_OUT: f32 = 1.9;
    pub const ROUNDUP_RESULT: f32 = 2.3;
    pub const ROUNDUP_STEP: f32 = 0.6;
    pub const ROUNDUP_RANK_FIRST: f32 = 1.0;
    pub const ROUNDUP_RANK_GAP: f32 = 0.55;
    pub const ROUNDUP_RANK_OPEN: f32 = 0.5;
    pub const ROUNDUP_RANK_LAND: f32 = 1.0;
    pub const ROUNDUP_COUNT: f32 = 1.2;
    pub const ROUNDUP_COUNT_LONG: f32 = 2.4;
    pub const ROUNDUP_MONTH_FIRST: f32 = 0.9;
    pub const ROUNDUP_MONTH_GAP: f32 = 0.28;
    pub const ROUNDUP_BUILD_END: f32 = 7.0;
    pub const ROUNDUP_BEAT: f32 = 0.35;
    pub const ROUNDUP_FADE: f32 = 0.45;
    pub const ROUNDUP_TRANSITION: f32 = 1.2;
    pub const ROUNDUP_TRANSITION_REDUCED: f32 = 0.35;
    pub const ROUNDUP_BUILD_AFTER: f32 = 0.85;
    pub const ROUNDUP_FLY_FLASH: f32 = 0.06;
    pub const ROUNDUP_FLY_GROW: f32 = 0.25;
    pub const ROUNDUP_COLOR_SHIFT: f32 = 1.5;
    pub const ROUNDUP_COLOR_K: usize = 5;
    pub const ROUNDUP_COLOR_SIDE: u32 = 40;
    pub const ROUNDUP_COLOR_CHROMA: (f32, f32) = (0.07, 0.2);
    pub const ROUNDUP_COLOR_BOOST: f32 = 1.4;
    pub const ROUNDUP_WARM_HUE: f32 = 62.0;
    pub const ROUNDUP_COLOR_L: [f32; 5] = [0.32, 0.42, 0.27, 0.38, 0.23];
    pub const ROUNDUP_RANK_L: f32 = 0.84;
    pub const ROUNDUP_ART_WAIT: f32 = 3.0;
    pub const ROUNDUP_HUES: [f32; 16] = [295.0, 245.0, 0.0, 160.0, 215.0, 215.0, 27.0, 300.0, 335.0, 27.0, 265.0, 160.0, 0.0, 160.0, 230.0, 245.0];
    pub const ROUNDUP_LANDED_HUE: f32 = 230.0;
    pub const ROUNDUP_FIELD_BASE: u32 = 0x121214;
    pub const ROUNDUP_RING: [(f32, f32, f32); 4] = [(0.86, 0.09, 0.0), (0.66, 0.17, 0.0), (0.58, 0.19, -30.0), (0.72, 0.15, 28.0)];
    pub const ROUNDUP_FIELD_DOWN: f32 = 4.0;
    pub const ROUNDUP_DOT_PITCH: f32 = 3.0;
    pub const ROUNDUP_SCAN_DEPTH: f32 = 0.36;
    pub const ROUNDUP_STARS: f32 = 1.3;
    pub const ROUNDUP_FIELD_STILL: f32 = 40.0;
    pub const ROUNDUP_SLIDE_EXPORT_SCALE: f32 = 2.0;
    pub const ROUNDUP_QUIET: [f32; 4] = [0.14, 0.2, 0.86, 0.82];
    pub const ROUNDUP_QUIET_TITLE: [f32; 4] = [0.14, 0.36, 0.86, 0.7];
    pub const ROUNDUP_INK_CHROMA: f32 = 0.14;
    pub const ROUNDUP_INK_FROM: f32 = 0.78;
    pub const ROUNDUP_INK_CONTRAST: f32 = 3.0;
    pub const ROUNDUP_UNDER_TEXT: f32 = 0.45;
    pub const ROUNDUP_BODY_INK: (f32, f32, f32) = (0.9, 0.035, 6.0);
    pub const ROUNDUP_DIM_INK: (f32, f32, f32) = (0.78, 0.05, 4.5);
    pub const ROUNDUP_PICTURE_CHROMA: f32 = 0.035;
    pub const ROUNDUP_PICTURE_HUE_GAP: f32 = 25.0;
    pub const ROUNDUP_LINE_GAP: f32 = 0.12;
    pub const ROUNDUP_GLOW: [(f32, f32); 2] = [(3.0, 0.8), (8.0, 0.35)];
    pub const ROUNDUP_GLOW_WARM: f32 = 1.0;
    pub const ROUNDUP_GLOW_FADE: f32 = 0.8;
    pub const ROUNDUP_SNIPPET_AT: f32 = 0.3;
    pub const ROUNDUP_SNIPPET_FADE: f32 = 0.8;
    pub const ROUNDUP_ISS_ORBIT: f32 = 92.7;
    pub const ROUNDUP_FACE_INK: u32 = 0x121217;
    pub const ROUNDUP_RUNNERS_UP: usize = 4;
    pub const ROUNDUP_LAPS_ART: f32 = 340.0 / super::BASE_SCALE;
    pub const ROUNDUP_LAPS_GLOBE: f32 = 0.56;
    pub const ROUNDUP_LAPS_STATION: f32 = 0.17;
    pub const ROUNDUP_LAPS_STATION_AT: (f32, f32) = (0.44, -0.28);
    pub const ROUNDUP_TITLE_ROOM: f32 = 160.0;
    pub const ROUNDUP_FIT_MIN: f32 = 0.3;
    pub const ROUNDUP_SONG_TURN: f32 = -3.0;
    pub const ROUNDUP_YEAR_TILE: f32 = display_text(64.0);
    pub const ROUNDUP_EXPORT_PX: (u32, u32) = (1080, 1920);
    pub const ROUNDUP_EXPORT_POINTS: (f32, f32) = (810.0, 1440.0);
    pub const ROUNDUP_EXPORT_MARK: f32 = 26.0;
    pub const ROUNDUP_EXPORT_EDGE: f32 = 56.0;
    pub const ROUNDUP_SUMMARY_BELOW: f32 = 120.0;
    pub const ROUNDUP_SUMMARY_GAP: f32 = 18.0;
    pub const ROUNDUP_SUMMARY_MIN: f32 = 0.2;
    pub const ROUNDUP_TOOL_LEAD: f32 = 4.0;
    pub const ROUNDUP_TOOL_GAP: f32 = 6.0;
    pub const ROUNDUP_TOOL_PAD: f32 = 12.0;
    pub const ROUNDUP_TOOL_GLYPH: f32 = 16.0;
    pub const ROUNDUP_TOOL_CARET: f32 = 9.0;
    pub const ROUNDUP_TOOL_POP_PAD: f32 = 14.0;
    pub const ROUNDUP_TOOL_POP_GAP: f32 = 10.0;
    pub const ROUNDUP_HEAD_GAP: f32 = 14.0;
    pub const ROUNDUP_BELOW_BARS: f32 = 24.0;
    pub const ROUNDUP_FACE_EDGE: f32 = 64.0;
    pub const ROUNDUP_FACE_HERO_TOP: f32 = 90.0;
    pub const ROUNDUP_FACE_HERO_H: f32 = 620.0;
    pub const ROUNDUP_FACE_ART_R: f32 = 26.0;
    pub const ROUNDUP_FACE_LABEL: f32 = 23.0;
    pub const ROUNDUP_FACE_ROW: f32 = 28.0;
    pub const ROUNDUP_FACE_STAT: f32 = 66.0;
    pub const ROUNDUP_FACE_FOOT: f32 = 26.0;
    pub const ROUNDUP_FACE_MARK: f32 = 30.0;
    pub const ROUNDUP_FACE_LIGHT: u32 = 0xf9f7fa;
    pub const ROUNDUP_FACE_DARK: u32 = 0x121214;
    pub const ROUNDUP_POSTER_PAPER: u32 = 0xeceae5;
    pub const ROUNDUP_POSTER_NIGHT: u32 = 0x151517;
    pub const ROUNDUP_POSTER_EDGE: f32 = 52.0;
    pub const ROUNDUP_POSTER_TITLE: f32 = 112.0;
    pub const ROUNDUP_POSTER_ROW: f32 = 30.0;
    pub const ROUNDUP_POSTER_SMALL: f32 = 23.0;
    pub const ROUNDUP_POSTER_MARK: f32 = 22.0;
    pub const ROUNDUP_POSTER_WIDTH: f32 = 75.0;
    pub const ROUNDUP_ART_SHADOW: (u32, f32, f32) = (0x00000059, 60.0, 16.0);
    pub const ROUNDUP_LIGHT_SHADOW: (u32, f32, f32) = (0x0000002e, 36.0, 10.0);
}

/// Animation lengths in seconds and the Reduce Motion switch. `progress` and `follow` finish at
/// once while motion is reduced, and GPUI's `with_animation` follows `App::reduce_motion`. Things
/// that show information over time, like progress bars, don't go through here.
pub mod motion {
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::time::Duration;

    /// Hover timing. Changes take `HOVER_IN` going on and `HOVER_OUT` going off, and a press
    /// `HOVER_PRESS`, all on the `HOVER_EASE` cubic-bezier curve.
    pub const HOVER_IN: f32 = 0.10;
    pub const HOVER_OUT: f32 = 0.24;
    pub const HOVER_PRESS: f32 = 0.10;
    pub const HOVER_EASE: [f32; 4] = [0.2, 0.7, 0.2, 1.0];
    /// `--ease`.
    pub const EASE: [f32; 4] = [0.2, 0.7, 0.2, 1.0];
    /// `--fast`, `--med`.
    pub const FAST: f32 = 0.18;
    pub const MED: f32 = 0.34;
    /// `--popularity-heat-sweep`, `--popularity-heat-sweep-step`: a light passes bar to bar once a period, rising over the first `HEAT_FLASH_PEAK` of it and gone by `HEAT_FLASH_END`.
    pub const POPULARITY_HEAT_SWEEP: f32 = 4.0;
    pub const POPULARITY_HEAT_SWEEP_STEP: f32 = 0.09;
    pub const HEAT_FLASH_PEAK: f32 = 0.05;
    pub const HEAT_FLASH_END: f32 = 0.12;
    /// `--toggle-fade`.
    pub const TOGGLE_FADE: f32 = 0.2;
    pub const MENU_HOLD: f32 = 0.4;
    /// a pointed row's submenu opens this long after the row lights.
    pub const SUBMENU_OPEN_DELAY: f32 = 0.2;
    /// the pointer heading into a submenu keeps its row lit at most this long from the heading's start, this long from
    /// the last new row it crossed, or resting on another row this long.
    pub const SUBMENU_AIM_CHECK: f32 = 0.5;
    pub const SUBMENU_AIM_GIVE_UP: f32 = 1.0;
    pub const SUBMENU_AIM_REST: f32 = 0.4;
    /// `--lyric-move`, `--lyric-ease`, `--lyric-stagger`.
    pub const LYRIC_MOVE: f32 = 0.62;
    pub const DUET_LIGHT_MOVE: f32 = 0.9;
    /// `--lyric-move-lead`: so the line is in place before it's sung.
    pub const LYRIC_MOVE_LEAD: f32 = LYRIC_MOVE;
    pub const LYRIC_FRAME: f32 = 1.0 / 60.0;
    pub const LYRIC_OVERLAP_MIN: f32 = LYRIC_MOVE;
    pub const LYRIC_EASE: [f32; 4] = [0.3, 1.18, 0.4, 1.0];
    /// `--lyric-bounce`.
    pub const LYRIC_BOUNCE: f32 = 0.35;
    pub const LYRIC_WORD_LIFT_TIME: f32 = 1.5;
    pub const LYRIC_WORD_LIFT_LEAD: f32 = 0.3;
    pub const LYRIC_WORD_LIFT_EASE: [f32; 4] = [0.25, 0.1, 0.25, 1.0];
    pub const LYRIC_WORD_FALL: f32 = 0.7;
    /// `--lyric-lift-bounce` (a share of the lift), `--lyric-lift-settle`.
    pub const LYRIC_LIFT_BOUNCE: f32 = 0.18;
    pub const LYRIC_LIFT_SETTLE: f32 = 0.32;
    /// `--lyric-wave-*`: the held last word's rolling letters; height a share of the type size, phase a share of a cycle per letter.
    pub const LYRIC_WAVE_HEIGHT: f32 = 0.024;
    pub const LYRIC_WAVE_PERIOD: f32 = 0.643;
    pub const LYRIC_WAVE_PHASE: f32 = 0.16;
    pub const LYRIC_WAVE_IN: f32 = 0.25;
    pub const LYRIC_WAVE_OUT: f32 = 0.45;
    pub const EASE_IN_OUT: [f32; 4] = [0.42, 0.0, 0.58, 1.0];
    pub const EASE_OUT: [f32; 4] = [0.0, 0.0, 0.58, 1.0];
    pub const SHELF_SCROLL: f32 = 0.3;
    pub const LYRIC_STAGGER: f32 = 0.03;
    pub const LYRIC_MOVE_SETTLE: f32 = 1.4;
    pub const LYRIC_MOVE_DELAY_MIN: f32 = 1.0 / 120.0;
    pub const LYRIC_STAGGER_LINES: usize = 8;
    /// `--cover-pause`.
    pub const COVER_PAUSE: f32 = 0.5;
    /// seconds per `PressPhase` step: `--press-in` going down, `--press-out` going up; `--press-swap`.
    pub const PRESS_IN: f32 = 0.09;
    pub const PRESS_OUT: f32 = 0.12;
    pub const PRESS_SWAP: f32 = 0.1;
    /// `--active-fill-grow`, `--active-fill-fade`.
    pub const ACTIVE_FILL_GROW: f32 = 0.25;
    pub const ACTIVE_FILL_FADE: f32 = 0.25;
    /// `--player-enter`.
    pub const PLAYER_ENTER: f32 = 0.38;
    /// `--marquee-speed` (tokens a second), `--marquee-pause` (seconds).
    pub const MARQUEE_SPEED: f32 = 30.0;
    pub const MARQUEE_PAUSE: f32 = 3.0;
    /// `--bar-scrub-delay`.
    pub const BAR_SCRUB_DELAY: f32 = 0.35;
    /// `--reveal-grace`.
    pub const REVEAL_GRACE: f32 = 0.3;
    /// Rows sliding apart and closing up during a drag.
    pub const DRAG_SLIDE: f32 = 0.17;
    pub const DRAG_READ_WAIT: f32 = 0.4;
    pub const TINT_FADE: f32 = 0.32;
    /// `--banner-arrive`: a banner answering after the page is drawn: the photo header fades out, the banner header
    /// fades in and the page below moves down to it, on `EASE_OUT`.
    pub const BANNER_ARRIVE: f32 = 0.32;
    /// Art fading in over its placeholder.
    pub const ART_FADE: f32 = 0.18;
    /// a motion video fading in over its picture.
    #[cfg_attr(not(feature = "video"), allow(dead_code))]
    pub const MOTION_REVEAL: f32 = 0.6;
    /// how far ahead of the picture on screen a new size of a motion video opens, in seconds.
    pub const MOTION_SWAP_LEAD: f32 = 0.4;
    /// art on screen is asked for at a new size once the size has held this long, in seconds.
    pub const APPLE_ART_SETTLE: f32 = 0.3;
    /// the side player's cover holds this long after the video's first picture, then the video dissolves in over it.
    pub const MOTION_HANDOFF_WAIT: f32 = 1.4;
    pub const MOTION_HANDOFF_FADE: f32 = 1.2;
    /// seconds motion art stays still after the system stops running hot.
    pub const HEAT_HOLD: f32 = 30.0;
    /// `--panel-slide`: the sidebar, side player and bar sliding in and out while the page resizes with them.
    pub const PANEL_SLIDE: f32 = 0.3;
    pub const PILL_SLIDE: f32 = 0.5;
    pub const PILL_EASE: [f32; 4] = LYRIC_EASE;
    pub const PILL_STRETCH: f32 = 1.14;
    pub const PILL_STRETCH_Y: f32 = 0.94;
    pub const PILL_STRETCH_PEAK: f32 = 0.2;
    pub const PILL_PRESS: f32 = 0.92;
    pub const PILL_LEAVE_SCALE: f32 = 0.8;
    pub const PILL_FADE: f32 = FAST;
    /// `--song-fade`: the player's artwork and title cross-fading on a song change.
    pub const SONG_FADE: f32 = 0.25;
    pub const VIEW_FADE: f32 = 0.26;
    /// `--switch-spring`, `--switch-bounce`: the system switch's knob and fill moving to the new state, and the lens
    /// shrinking back into the knob as it goes.
    pub const SWITCH_SPRING: f32 = 0.47;
    pub const SWITCH_BOUNCE: f32 = 0.29;
    /// `--switch-lens-in`: the knob turning into the lens when held, and back when let go where it is, on `EASE_IN_OUT`.
    pub const SWITCH_LENS_IN: f32 = 0.2;
    /// `--switch-stretch`, `--switch-stretch-bounce`: a held lens widens (and flattens as much) by this share per
    /// travel per second of its speed, following it on a loose spring of `SWITCH_SPRING`.
    pub const SWITCH_STRETCH: f32 = 0.0025;
    pub const SWITCH_STRETCH_BOUNCE: f32 = 0.7;
    pub const SWITCH_DIP: f32 = 0.96;
    pub const SWITCH_DIP_IN: f32 = 0.09;
    pub const SWITCH_DIP_BACK: f32 = 0.24;
    /// `--page-fade`, `--page-rise` (tokens): a new page fading in rising, or falling after Back.
    pub const PAGE_FADE: f32 = 0.15;
    pub const PAGE_RISE: f32 = 6.0;
    pub const SCROLL_RESTORE_WAIT: f32 = 2.0;
    pub const PAGE_SPINNER_DELAY: f32 = 0.3;
    /// `--land-fade`, `--land-stagger`: a page's sections fading in as their content arrives, one after another.
    pub const LAND_FADE: f32 = 0.24;
    pub const LAND_STAGGER: f32 = 0.04;
    /// sections after this many share the last one's delay.
    pub const LAND_STAGGER_MAX: usize = 4;
    /// `--like-pop`, `--like-pop-scale`: the heart growing and back as a song is liked, peaking at `LIKE_POP_PEAK` of the time.
    pub const LIKE_POP: f32 = 0.3;
    pub const LIKE_POP_SCALE: f32 = 1.28;
    pub const LIKE_POP_PEAK: f32 = 0.4;
    /// `--row-flash`: rows lit as songs are queued or added to a playlist, fading back.
    pub const ROW_FLASH: f32 = 0.35;
    /// An overlay scrollbar fading out once scrolling stops.
    pub const SCROLLBAR_FADE: f32 = 0.2;
    pub const SYNC_SWEEP: f32 = 1.4;
    pub const SYNC_SWEEP_SPAN: f32 = 0.3;
    pub const SYNC_SHOW_AFTER: f32 = 10.0;

    static REDUCED: AtomicBool = AtomicBool::new(false);

    pub fn reduced() -> bool {
        REDUCED.load(Ordering::Relaxed)
    }

    /// Sets reduced motion from the settings portal and redraws the windows when it changes.
    pub fn set_reduced(cx: &mut gpui::App, on: bool) {
        if REDUCED.swap(on, Ordering::Relaxed) != on {
            eprintln!("navia: reduce motion {}", if on { "on" } else { "off" });
        }
        cx.set_reduce_motion(on);
    }

    /// the lift left `elapsed` seconds after a line stopped being current, as a share of the full lift; None once at rest.
    pub fn lyric_fall(elapsed: f32) -> Option<f32> {
        if reduced() || elapsed >= LYRIC_WORD_FALL + LYRIC_LIFT_SETTLE {
            return None;
        }
        Some(if elapsed < LYRIC_WORD_FALL {
            1.0 - (1.0 + LYRIC_LIFT_BOUNCE) * cubic_bezier(EASE_OUT, elapsed / LYRIC_WORD_FALL)
        } else {
            -LYRIC_LIFT_BOUNCE * (1.0 - cubic_bezier(EASE_IN_OUT, (elapsed - LYRIC_WORD_FALL) / LYRIC_LIFT_SETTLE))
        })
    }

    /// 0 to 1 with no slope at either end, for `x` from 0 to 1.
    pub fn smoothstep(x: f32) -> f32 {
        let x = x.clamp(0.0, 1.0);
        x * x * (3.0 - 2.0 * x)
    }

    /// fast, then settling: the cubic ease-out, for `x` from 0 to 1.
    pub fn ease_out_cubic(x: f32) -> f32 {
        1.0 - (1.0 - x.clamp(0.0, 1.0)).powi(3)
    }

    /// how far letter `letter` of a held last word is raised, as a share of the type size, `t` seconds after the word
    /// started in a hold of `held` seconds; at rest at both ends.
    pub fn lyric_wave(letter: usize, t: f32, held: f32) -> f32 {
        if reduced() || t <= 0.0 || t >= held {
            return 0.0;
        }
        let envelope = smoothstep(t / LYRIC_WAVE_IN) * smoothstep((held - t) / LYRIC_WAVE_OUT);
        let cycle = t / LYRIC_WAVE_PERIOD - letter as f32 * LYRIC_WAVE_PHASE;
        LYRIC_WAVE_HEIGHT * envelope * (0.5 - 0.5 * (std::f32::consts::TAU * cycle).cos())
    }

    /// 0 to 1.
    pub fn progress(elapsed: f32, secs: f32) -> f32 {
        if reduced() || secs <= 0.0 { 1.0 } else { (elapsed / secs).clamp(0.0, 1.0) }
    }

    pub fn hover_ease(p: f32) -> f32 {
        cubic_bezier(HOVER_EASE, p)
    }

    /// A CSS `cubic-bezier(x1, y1, x2, y2)` timing function at `p`.
    pub fn cubic_bezier([x1, y1, x2, y2]: [f32; 4], p: f32) -> f32 {
        let p = p.clamp(0.0, 1.0);
        if p <= 0.0 || p >= 1.0 {
            return p;
        }
        let curve = |a: f32, b: f32, s: f32| 3.0 * a * s * (1.0 - s) * (1.0 - s) + 3.0 * b * s * s * (1.0 - s) + s * s * s;
        let slope = |a: f32, b: f32, s: f32| 3.0 * a * (1.0 - s) * (1.0 - s) + 6.0 * (b - a) * s * (1.0 - s) + 3.0 * (1.0 - b) * s * s;
        let mut s = p;
        for _ in 0..8 {
            let dx = slope(x1, x2, s);
            if dx.abs() < 1e-6 {
                break;
            }
            s = (s - (curve(x1, x2, s) - p) / dx).clamp(0.0, 1.0);
        }
        curve(y1, y2, s)
    }

    pub fn duration(secs: f32) -> Duration {
        Duration::from_secs_f32(secs)
    }

    /// Play and skip's hover scale. They don't grow while motion is reduced.
    pub fn hover_grow() -> f32 {
        if reduced() { 1.0 } else { super::size::HOVER_GROW }
    }
}

/// a player control's press: `Held` while down; let go, `Squash`, then `Over`, then `Rest`, one step after another.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum PressPhase {
    Rest,
    Held,
    Squash,
    Over,
}

impl PressPhase {
    pub fn scale(self) -> f32 {
        match self {
            PressPhase::Rest => 1.0,
            PressPhase::Held => size::PRESS_HOLD,
            PressPhase::Squash => size::PRESS_SQUASH,
            PressPhase::Over => size::PRESS_OVER,
        }
    }

    /// seconds and curve of the move into this phase.
    pub fn motion(self) -> (f32, [f32; 4]) {
        match self {
            PressPhase::Held | PressPhase::Squash => (motion::PRESS_IN, motion::EASE_OUT),
            PressPhase::Over | PressPhase::Rest => (motion::PRESS_OUT, motion::EASE_IN_OUT),
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub struct Theme {
    /// Interface size as a fraction, 1.0 at 100%.
    pub zoom: f32,
    pub accent: Srgb,
    pub on_accent: Srgb,
    pub accent_soft: Srgb,
    /// The window is translucent, so the page and sidebar let the blurred desktop through.
    pub translucent: bool,
    pub covered: bool,
    pub dim_chrome: bool,
    pub ink: Option<crate::page_tone::PageInk>,
    /// how much of a bright banner is under the top bar, 0 to 1: its glass goes dark with it.
    pub over_bright: f32,
}

const ON_ACCENT_DARK: u32 = 0x0b1220;

impl Theme {
    pub fn new(accent_rgb: u32, zoom: f32, translucent: bool) -> Self {
        let accent = Srgb::hex(accent_rgb);
        Self { zoom, accent, on_accent: Self::contrast_text(accent), accent_soft: accent.mix(Srgb::hex(0xffffff), 0.55), translucent, covered: false, dim_chrome: false, ink: None, over_bright: 0.0 }
    }

    /// White or the dark ink, whichever has more APCA contrast on the accent.
    fn contrast_text(accent: Srgb) -> Srgb {
        let (dark, white) = (Srgb::hex(ON_ACCENT_DARK), Srgb::hex(0xffffff));
        if apca_lc(white, accent).abs() > apca_lc(dark, accent).abs() { white } else { dark }
    }

    /// A token length on screen. Not rounded, since GPUI snaps to device pixels when painting and
    /// column positions shouldn't accumulate rounding.
    pub fn s(&self, token: f32) -> Pixels {
        px(token * BASE_SCALE * self.zoom)
    }

    /// pixels per token unit, for converting widths back to tokens.
    pub fn token_scale(&self) -> f32 {
        BASE_SCALE * self.zoom
    }

    /// Text size on screen. `TEXT_MD` is 14px at 100%.
    pub fn text(&self, token: f32) -> Pixels {
        self.s(token)
    }

    /// The page behind everything, letting the desktop through when translucent.
    pub fn bg(&self) -> Rgba {
        let bg = rgb(BG);
        if self.translucent { Rgba { a: BG_WINDOW_ALPHA, ..bg } } else { bg }
    }
    pub fn panel(&self) -> Rgba {
        rgb(PANEL)
    }
    pub fn panel_2(&self) -> Rgba {
        rgb(PANEL_2)
    }
    /// Text and icon colors, at 90%, 68% and 57% white.
    pub fn t1(&self) -> Rgba {
        rgba(0xffffffe6)
    }
    pub fn t2(&self) -> Rgba {
        self.ink.map_or(rgba(0xffffffad), |i| i.t2)
    }
    pub fn t3(&self) -> Rgba {
        self.ink.map_or(rgba(0xffffff91), |i| i.t3)
    }
    /// Pure white, for page and item titles and selected items.
    pub fn t_em(&self) -> Rgba {
        rgb(0xffffff)
    }
    /// Sidebar row ink, and section headings.
    pub fn t_nav(&self) -> Rgba {
        self.t_em()
    }
    /// `--t-nav-section`: the sidebar's headings and their chevrons.
    pub fn t_nav_section(&self) -> Rgba {
        self.t_em()
    }
    pub fn t_inactive(&self) -> Rgba {
        rgba(0xffffff5c)
    }
    pub fn t_inactive_glyph(&self) -> Rgba {
        rgba(0xffffff3d)
    }
    pub fn selected_inactive(&self) -> Rgba {
        self.row()
    }
    pub fn chrome_ink(&self, ink: impl Into<Hsla>) -> Hsla {
        if self.dim_chrome { self.t_inactive().into() } else { ink.into() }
    }
    pub fn chrome_glyph(&self, ink: impl Into<Hsla>) -> Hsla {
        if self.dim_chrome { self.t_inactive_glyph().into() } else { ink.into() }
    }
    pub fn chrome_selected(&self) -> Rgba {
        if self.dim_chrome { self.selected_inactive() } else { self.hover() }
    }
    /// `--cover-mark-ink`.
    pub fn cover_mark_ink(&self) -> Rgba {
        rgba(0xffffffbf)
    }
    /// the Essentials tile's band text, and the paper its band mixes the tint into.
    pub fn essentials_ink(&self) -> Rgba {
        rgb(0x111111)
    }
    pub fn essentials_paper(&self) -> Srgb {
        Srgb::hex(0xc9c9c9)
    }
    /// `--t-on-art`, `--knob`, `--on-danger`.
    pub fn t_on_art(&self) -> Hsla {
        gpui::white()
    }
    pub fn knob(&self) -> Hsla {
        gpui::white()
    }
    pub fn on_danger(&self) -> Hsla {
        gpui::white()
    }
    pub fn t_section(&self) -> Rgba {
        self.t3()
    }
    /// The bottom bar's title, ink and track. The bar is neutral, never the cover tint.
    pub fn bar_title(&self) -> Rgba {
        self.t1()
    }
    pub fn bar_ink(&self) -> Rgba {
        self.t2()
    }
    pub fn bar_track(&self) -> Rgba {
        rgba(0xffffff38)
    }
    /// The unplayed track in the dock and expanded player.
    pub fn player_track(&self) -> Rgba {
        rgba(0x00000033)
    }
    /// the system glass's fill over the player's cover tint, such as the Lyrics, Artwork and Queue switcher.
    pub fn switcher_glass(&self) -> Rgba {
        rgba(0xffffff1f)
    }
    pub fn row(&self) -> Rgba {
        self.ink.map_or(rgba(0xffffff12), |i| i.row)
    }
    pub fn hover(&self) -> Rgba {
        rgba(0xffffff1a)
    }
    /// controls' ink: the page ink's `t2` on a toned page, else `--t1`. hover still brightens to `hover_ink`.
    pub fn control_ink(&self) -> Rgba {
        self.ink.map_or(self.t1(), |i| i.t2)
    }
    /// What a small control's ink brightens to on hover. The tinted player uses `player_fg` instead.
    pub fn hover_ink(&self) -> Hsla {
        self.t1().into()
    }
    /// A hovered button's fill while pressed.
    pub fn press(&self) -> Rgba {
        rgba(0xffffff29)
    }
    /// A downloaded collection's filled mark, and a download ring as it fills.
    pub fn downloaded(&self) -> Hsla {
        self.accent_hsla()
    }
    /// The arrow on the filled download mark.
    pub fn downloaded_ink(&self) -> Hsla {
        self.on_accent.hsla(1.0)
    }
    /// The ring a download fills.
    pub fn download_track(&self) -> Rgba {
        rgba(0xffffff38)
    }
    /// A sync's bar, the accent over the download track.
    pub fn sync_fill(&self) -> Hsla {
        self.accent_hsla()
    }
    pub fn sync_track(&self) -> Rgba {
        self.download_track()
    }
    /// The ring and arrow of a waiting download, such as when metered, offline or queued.
    pub fn download_paused(&self) -> Rgba {
        self.t3()
    }
    pub fn line(&self) -> Rgba {
        self.ink.map_or(rgba(0xffffff14), |i| i.line)
    }
    /// `--active-fill`.
    pub fn active_fill(&self) -> Rgba {
        rgba(ACTIVE_FILL)
    }
    pub fn glass_on(&self) -> Rgba {
        rgba(0xffffff1f)
    }
    /// `--segmented-track`, `--segmented-divider`.
    pub fn segmented_track(&self) -> Rgba {
        rgba(0xffffff13)
    }
    pub fn segmented_divider(&self) -> Rgba {
        rgba(0xffffff40)
    }
    /// `--segmented-off`: a disabled control's selected segment, the system's gray.
    pub fn segmented_off(&self) -> Rgba {
        rgba(0xffffff12)
    }
    /// `--chip-on`, `--on-chip`.
    pub fn chip_on(&self) -> Rgba {
        rgb(0xffffff)
    }
    pub fn on_chip(&self) -> Rgba {
        rgb(0x111111)
    }
    /// A glass button's fill while hovered.
    pub fn glass_hover(&self) -> Rgba {
        rgba(0x5c5c6285)
    }
    /// A glass control's fill while pressed or open.
    pub fn glass_press(&self) -> Rgba {
        rgba(0x70707694)
    }
    /// The 1px divider between controls inside a glass pill.
    pub fn glass_divider(&self) -> Rgba {
        rgba(0xffffff38)
    }
    /// The surface of every floating panel, over the float blur. `float_fill` stands in without
    /// backdrop blur.
    pub fn float_glass(&self) -> Rgba {
        rgba(0x26262ad1)
    }
    pub fn float_fill(&self) -> Rgba {
        rgba(0x26262af5)
    }
    /// `--menu-glass`: menus and popovers, a smoky veil over the blur. with `MENU_SATURATION` it is the closest a
    /// flat veil comes to the Mac's menu material over dark and colored backdrops.
    pub fn menu_glass(&self) -> Rgba {
        rgba(0x323232b0)
    }
    /// `--menu-lit`, `--menu-lit-ink`: a menu's pointed or focused row, as the system's menus light it.
    pub fn menu_lit(&self) -> Hsla {
        self.accent_hsla()
    }
    pub fn menu_lit_ink(&self) -> Hsla {
        self.on_accent.hsla(1.0)
    }
    pub fn dialog_glass(&self) -> Rgba {
        rgba(0x26262ae0)
    }
    pub fn dialog_fill(&self) -> Rgba {
        rgb(DIALOG_FILL)
    }
    /// The scrim behind a dialog and the sidebar drawer.
    pub fn scrim(&self) -> Rgba {
        rgba(0x00000073)
    }
    /// `--countdown-fill`.
    pub fn countdown_fill(&self) -> Rgba {
        rgba(0x0000003d)
    }
    /// the line between countdown cells.
    pub fn countdown_divider(&self) -> Rgba {
        self.glass_divider()
    }
    pub fn row_selected(&self) -> Hsla {
        if self.covered { self.row_selected_muted().into() } else { self.accent.hsla(0.3) }
    }
    pub fn row_selected_muted(&self) -> Rgba {
        rgba(0xffffff29)
    }
    /// `--row-flash-fill`.
    pub fn row_flash_fill(&self) -> Hsla {
        self.accent.hsla(0.24)
    }
    /// `--drag-slot`, `--drag-slot-edge`, `--drag-card`, `--drag-card-edge`, `--drag-card-under`, `--drag-card-under-edge`.
    pub fn drag_slot(&self) -> Rgba {
        rgba(0xffffff0d)
    }
    pub fn drag_slot_edge(&self) -> Rgba {
        rgba(0xffffff12)
    }
    pub fn drag_card(&self) -> Rgba {
        rgb(PANEL_2)
    }
    pub fn drag_card_edge(&self) -> Rgba {
        rgba(0xffffff1f)
    }
    pub fn drag_card_under(&self) -> Rgba {
        rgb(0x34343a)
    }
    pub fn drag_card_under_edge(&self) -> Rgba {
        rgba(0xffffff14)
    }
    /// A drop target under dragged songs, filled with the accent at 24% and ringed in the accent.
    pub fn drop_target(&self) -> Hsla {
        self.accent.mix(crate::color::Srgb::hex(0xffffff), 0.5).hsla(0.16)
    }
    /// A queue row hovered or selected over the tinted player.
    pub fn on_art_hover(&self) -> Rgba {
        rgba(0xffffff1f)
    }
    pub fn on_art_selected(&self) -> Rgba {
        rgba(0xffffff38)
    }
    /// Where artwork hasn't arrived yet, over the player or the bar's glass.
    pub fn on_art_placeholder(&self) -> Rgba {
        rgba(0xffffff14)
    }
    /// the player switcher's selected segment.
    pub fn switcher_on(&self) -> Rgba {
        rgba(0xffffff33)
    }
    /// the drawer's solid color, or the docked sidebar's fill over the page and `sidebar_underlay` beneath it,
    /// so a plain page keeps the solid lift and a toned one shows through at `1 - SIDEBAR_FILL_ALPHA`.
    pub fn sidebar_material(&self, opaque: bool) -> Rgba {
        let lift = rgba(0xffffff14);
        let bg = rgb(BG);
        let lifted = |lift: f32| {
            let mix = |c: f32| c + (1.0 - c) * lift;
            Rgba { r: mix(bg.r), g: mix(bg.g), b: mix(bg.b), a: 1.0 }
        };
        if opaque {
            return lifted(lift.a);
        }
        let (alpha, target) = if self.translucent { (SIDEBAR_WINDOW_ALPHA, lifted(SIDEBAR_WINDOW_LIFT)) } else { (1.0, lifted(lift.a)) };
        let under = self.sidebar_underlay().a;
        let fill = |want: f32, back: f32| ((want * alpha - (1.0 - SIDEBAR_FILL_ALPHA) * under * back) / SIDEBAR_FILL_ALPHA).clamp(0.0, 1.0);
        Rgba { r: fill(target.r, bg.r), g: fill(target.g, bg.g), b: fill(target.b, bg.b), a: SIDEBAR_FILL_ALPHA }
    }
    /// the window's background beneath the page's tone, thinned in a translucent window so the sidebar keeps `SIDEBAR_WINDOW_ALPHA`.
    pub fn sidebar_underlay(&self) -> Rgba {
        let alpha = if self.translucent { SIDEBAR_WINDOW_ALPHA } else { 1.0 };
        Rgba { a: (alpha - SIDEBAR_FILL_ALPHA) / (1.0 - SIDEBAR_FILL_ALPHA), ..rgb(BG) }
    }
    /// how much black goes over a banner as light as `light` (0 to 1) under the sidebar, so it never shows lighter there
    /// than white does through the system's glass. 0 for a darker one.
    pub fn sidebar_banner_shade(&self, light: f32) -> f32 {
        let (fill, dark) = (self.sidebar_material(false), rgba(DARK_GLASS));
        let most = dark.g * dark.a + (1.0 - dark.a);
        let through = (1.0 - fill.a) * light;
        if fill.g * fill.a + through <= most { 0.0 } else { 1.0 - (most - fill.g * fill.a) / through }
    }
    pub fn sidebar_seam(&self) -> Rgba {
        rgba(0xffffff1f)
    }
    pub fn panel_gap(&self) -> Pixels {
        px(size::PANEL_GAP)
    }
    pub fn bar_inset(&self) -> Pixels {
        self.panel_gap()
    }
    /// `--glass` over `--bg`, nearly opaque so scrolled rows stay unreadable behind pills.
    pub fn glass_fill(&self) -> Rgba {
        self.ink.map_or(rgba(0x27272afa), |i| i.glass_fill)
    }
    /// how much the glass saturates what's under it.
    pub fn glass_saturation(&self) -> f32 {
        if self.ink.is_some() { size::PAGE_GLASS_SATURATION } else { size::GLASS_SATURATION }
    }
    /// `--glass`, for pills that frost what passes under them.
    pub fn glass(&self) -> Rgba {
        let glass = self.ink.map_or(Rgba { a: GLASS_ALPHA, ..rgb(0x3a3a3e) }, |i| i.glass);
        let (dark, k) = (rgba(DARK_GLASS), self.over_bright);
        let mix = |a: f32, b: f32| a + (b - a) * k;
        Rgba { r: mix(glass.r, dark.r), g: mix(glass.g, dark.g), b: mix(glass.b, dark.b), a: mix(glass.a, dark.a) }
    }
    /// The bar glass over the page, for renderers without backdrop blur.
    pub fn bar_fill(&self) -> Rgba {
        rgba(0x2f2f33fa)
    }
    /// `--bar-glass`, over the bar's backdrop blur.
    pub fn bar_glass(&self) -> Rgba {
        rgba(0x2e2e32b3)
    }
    pub fn accent_hsla(&self) -> Hsla {
        self.accent.hsla(1.0)
    }
    pub fn accent_soft_hsla(&self) -> Hsla {
        self.accent_soft.hsla(1.0)
    }
    /// `--link-ink`: a web address inside running text.
    pub fn link_ink(&self) -> Hsla {
        self.accent_soft_hsla()
    }
    /// `--popularity-on`, `--popularity-off` (`--t1` at 34%), `--popularity-heat-foot`, `--popularity-heat-top`; `--popularity-on-now`: the playing row's lit bars.
    pub fn popularity_on(&self) -> Hsla {
        self.t1().into()
    }
    pub fn popularity_off(&self) -> Hsla {
        let mut c: Hsla = self.t1().into();
        c.a *= 0.34;
        c
    }
    pub fn popularity_on_now(&self) -> Hsla {
        self.accent_soft_hsla()
    }
    pub fn popularity_heat_foot(&self) -> Hsla {
        self.t2().into()
    }
    pub fn popularity_heat_top(&self) -> Hsla {
        gpui::white()
    }
}

#[cfg(test)]
mod sidebar_tests {
    use super::*;
    use crate::color::Srgb;
    use crate::page_tone::contrast;

    fn over(top: Rgba, under: Srgb) -> Srgb {
        let mix = |a: f32, b: f32| a * top.a + b * (1.0 - top.a);
        Srgb { r: mix(top.r, under.r), g: mix(top.g, under.g), b: mix(top.b, under.b) }
    }

    #[test]
    fn docked_sidebar_matches_the_solid_one_over_a_plain_page() {
        let t = Theme::new(crate::color::DEFAULT_ACCENT, 1.0, false);
        let solid = t.sidebar_material(true);
        let docked = over(t.sidebar_material(false), over(t.sidebar_underlay(), Srgb::hex(BG)));
        for (a, b) in [(docked.r, solid.r), (docked.g, solid.g), (docked.b, solid.b)] {
            assert!((a - b).abs() < 0.5 / 255.0, "{a} vs {b}");
        }
    }

    #[test]
    fn labels_keep_contrast_over_a_bright_page() {
        let t = Theme::new(crate::color::DEFAULT_ACCENT, 1.0, false);
        let half_white = Srgb { r: 0.5, g: 0.5, b: 0.5 };
        assert!(contrast(Srgb { r: 1.0, g: 1.0, b: 1.0 }, over(t.sidebar_material(false), half_white)) >= 4.5);
    }

    #[test]
    fn a_white_banner_shows_no_lighter_than_through_the_systems_glass() {
        for translucent in [false, true] {
            let t = Theme::new(crate::color::DEFAULT_ACCENT, 1.0, translucent);
            let shown = |light: f32| {
                let left = light * (1.0 - t.sidebar_banner_shade(light));
                over(t.sidebar_material(false), Srgb { r: left, g: left, b: left })
            };
            assert!((shown(1.0).g - 0.5).abs() < 0.02, "{:?}", shown(1.0));
            assert!(contrast(Srgb { r: 1.0, g: 1.0, b: 1.0 }, shown(1.0)) >= 3.8);
            assert_eq!(t.sidebar_banner_shade(0.5), 0.0, "a darker banner stays as it is");
        }
    }

    #[test]
    fn translucent_labels_keep_contrast_over_a_white_desktop() {
        let t = Theme::new(crate::color::DEFAULT_ACCENT, 1.0, true);
        let (under, fill) = (t.sidebar_underlay(), t.sidebar_material(false));
        assert!((fill.a + (1.0 - fill.a) * under.a - SIDEBAR_WINDOW_ALPHA).abs() < 1e-4);
        let lit = |c: f32, u: f32| fill.a * c + (1.0 - fill.a) * under.a * u + (1.0 - SIDEBAR_WINDOW_ALPHA);
        let shown = Srgb { r: lit(fill.r, under.r), g: lit(fill.g, under.g), b: lit(fill.b, under.b) };
        assert!(contrast(Srgb { r: 1.0, g: 1.0, b: 1.0 }, shown) >= 4.5);
    }
}
