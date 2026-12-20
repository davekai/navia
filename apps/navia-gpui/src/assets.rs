//! Bundled icons and fonts, embedded so a packaged build has no files to find.

use std::borrow::Cow;

use anyhow::Result;
use gpui::{App, AssetSource, SharedString};

pub struct Assets;

macro_rules! icons {
    ($($name:literal),* $(,)?) => {
        const ICONS: &[(&str, &[u8])] = &[$(($name, include_bytes!(concat!("../assets/icons/", $name, ".svg")))),*];
    };
}

icons!(
    "sidebar-simple-regular", "magnifying-glass-regular", "house-regular", "house-fill", "squares-four-regular", "broadcast-regular",
    "music-note-regular", "music-note-fill", "microphone-stage-regular",
    "stack-regular", "guitar-regular", "playlist-regular", "gear-regular", "caret-down-bold", "caret-up-fill", "caret-down-fill", "caret-right-bold", "caret-left-bold",
    "arrows-down-up-regular", "funnel-simple-regular", "funnel-simple-fill", "list-bullets-regular", "list-bullets-fill", "rows-regular", "rows-fill",
    "flame-regular", "flame-fill", "star-four-regular", "star-four-fill", "arrow-down-regular", "heart-regular", "heart-fill", "dots-three-bold", "list-bold",
    "play-fill", "play-regular", "pause-lines-regular", "laptop-regular", "rewind-fill", "fast-forward-fill", "pause-fill", "repeat-bold", "shuffle-bold", "broom-bold", "headphones-regular", "repeat-regular", "shuffle-regular",
    "speaker-high-fill", "speaker-low-fill", "speaker-none-fill", "speaker-slash-fill", "x-regular", "minus-regular", "square-regular",
    "nv-win-close", "nv-win-min-line", "nv-win-max-square", "nv-win-restore-squares", "nv-win-min-chevron", "nv-win-max-chevron", "nv-win-restore-diamond",
    "nv-scroll-left", "nv-scroll-right", "nv-lyrics", "nv-expand", "nv-collapse", "nv-bar", "nv-dock", "nv-airplay", "nv-video", "nv-video-fill",
    "nv-mini-player", "app-window-regular", "arrows-in-simple-bold", "arrows-out-simple-bold",
    "queue-regular", "quotes-regular", "plus-regular", "plus-fill", "caret-up-down-bold", "arrow-down-fill", "arrow-bend-up-right-regular", "list-plus-regular", "disc-regular", "radio-regular", "grid-four-regular", "grid-four-fill", "user-plus-regular", "pencil-simple-regular", "export-regular", "lightning-fill", "sparkle-regular", "globe-hemisphere-west-regular", "image-regular", "upload-regular", "users-regular", "link-simple-regular", "eye-slash-regular", "cloud-slash-regular", "cloud-slash-fill", "stop-regular", "stop-fill", "arrow-up-right-regular", "waveform-regular", "music-notes-regular", "music-notes-fill", "clock-regular", "user-fill", "copy-regular", "circle-half-regular", "user-circle-regular", "check-bold", "info-regular", "music-note-bold", "arrow-square-down-regular", "trash-regular", "arrow-counter-clockwise-regular", "warning-fill", "lock-regular",
    "navidrome-logo", "eye-regular", "lock-key-open-fill", "check-circle-fill", "warning-circle-fill", "circle-notch-regular", "hard-drives-regular", "sign-out-regular", "lightning-regular",
    "device-mobile-speaker-regular", "x-bold", "minus-circle-regular", "arrows-clockwise-bold", "arrows-clockwise-regular",
    "nv-brand-mark", "nv-brand-word", "paper-plane-tilt-regular", "key-regular", "plus-bold", "lightbulb-fill", "copy-simple-regular",
    "push-pin-regular", "push-pin-slash-regular", "x-circle-fill", "columns-regular", "wave-sine-bold", "arrow-down-bold",
    "moon-regular", "sparkle-fill", "translate-regular", "arrows-left-right-bold", "arrows-left-right-regular", "arrow-square-in-regular", "spotify_mark", "deezer_mark", "thumbs-down-regular",
);

/// Width over height of `nv-brand-word.svg`, from its viewBox. A test checks they agree.
pub const BRAND_WORD_ASPECT: f32 = 2.967;

impl AssetSource for Assets {
    fn load(&self, path: &str) -> Result<Option<Cow<'static, [u8]>>> {
        let name = path.trim_end_matches(".svg");
        Ok(ICONS.iter().find(|(n, _)| *n == name).map(|(_, bytes)| Cow::Borrowed(*bytes)))
    }

    fn list(&self, path: &str) -> Result<Vec<SharedString>> {
        Ok(ICONS.iter().filter(|(n, _)| n.starts_with(path)).map(|(n, _)| SharedString::from(*n)).collect())
    }
}

pub const FONT_FAMILY: &str = "Inter";
pub const DISPLAY_FAMILY: &str = "Navia Display";
pub const DISPLAY_FONT: &[u8] = include_bytes!("../assets/fonts/NaviaDisplay.ttf");

/// The system's monospace family as fontconfig names it, since GPUI has no generic family.
/// Falls back to a common one when fontconfig is unavailable.
pub fn font_mono() -> SharedString {
    static MONO: std::sync::OnceLock<SharedString> = std::sync::OnceLock::new();
    MONO.get_or_init(|| {
        let asked = std::process::Command::new("fc-match").args(["-f", "%{family[0]}", "monospace"]).output().ok().map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string()).filter(|s| !s.is_empty());
        SharedString::from(asked.unwrap_or_else(|| if cfg!(target_os = "macos") { "Menlo".into() } else { "DejaVu Sans Mono".into() }))
    })
    .clone()
}

fn bundled_fonts() -> Vec<Cow<'static, [u8]>> {
    [
        include_bytes!("../assets/fonts/Inter-Regular.ttf").as_slice(),
        include_bytes!("../assets/fonts/Inter-Medium.ttf").as_slice(),
        include_bytes!("../assets/fonts/Inter-SemiBold.ttf").as_slice(),
        include_bytes!("../assets/fonts/Inter-Bold.ttf").as_slice(),
        include_bytes!("../assets/fonts/Inter-ExtraBold.otf").as_slice(),
        DISPLAY_FONT,
    ]
    .into_iter()
    .map(Cow::Borrowed)
    .collect()
}

pub fn register_fonts(cx: &mut App) {
    if let Err(e) = cx.text_system().add_fonts(bundled_fonts()) {
        eprintln!("navia: bundled fonts failed to load: {e}");
    }
}

pub fn icon(name: &str) -> SharedString {
    SharedString::from(name.to_string())
}

#[cfg(test)]
mod tests {
    #[test]
    fn brand_word_aspect_matches_its_art() {
        let svg = std::str::from_utf8(include_bytes!("../assets/icons/nv-brand-word.svg")).unwrap();
        let start = svg.find("viewBox=\"").unwrap() + 9;
        let v: Vec<f32> = svg[start..start + svg[start..].find('"').unwrap()].split(' ').map(|s| s.parse().unwrap()).collect();
        assert!((v[2] / v[3] - super::BRAND_WORD_ASPECT).abs() < 0.01, "BRAND_WORD_ASPECT should be {}", v[2] / v[3]);
    }

    fn wrapped_rows(text: &str, size: f32, width: f32) -> (gpui::WrappedLine, Vec<String>) {
        use gpui::{font, px, TextRun, TextSystem, WindowTextSystem};
        let system = std::sync::Arc::new(TextSystem::new(gpui_platform::current_platform(true).text_system()));
        system.add_fonts(super::bundled_fonts()).unwrap();
        let shaper = WindowTextSystem::new(system);
        let run = TextRun { len: text.len(), font: font(super::FONT_FAMILY), ..Default::default() };
        let line = shaper.shape_text(text.to_string().into(), px(size), &[run], Some(px(width)), None).unwrap().into_iter().next().unwrap();
        let mut starts: Vec<usize> = line.wrap_boundaries.iter().map(|b| line.unwrapped_layout.runs[b.run_ix].glyphs[b.glyph_ix].index).collect();
        starts.insert(0, 0);
        starts.push(text.len());
        let rows = starts.windows(2).map(|w| text[w[0]..w[1]].to_string()).collect();
        (line, rows)
    }

    #[test]
    fn wrapped_rows_never_start_with_a_space() {
        let (line, _) = wrapped_rows("Fleetwood", 20., 1000.);
        let fits = f32::from(line.unwrapped_layout.width) + 0.5;
        for text in ["Fleetwood Mac", "Fleetwood   Mac"] {
            let (line, rows) = wrapped_rows(text, 20., fits);
            assert_eq!(rows.len(), 2, "{text:?} wraps once: {rows:?}");
            assert!(rows[0].starts_with("Fleetwood") && rows[1] == "Mac", "{text:?} wrapped as {rows:?}");
            let height = gpui::px(24.);
            let start = text.find('M').unwrap();
            assert_eq!(line.closest_index_for_position(gpui::point(gpui::px(0.), height * 1.5), height), Ok(start));
            assert_eq!(line.position_for_index(start + 1, height).map(|p| p.y), Some(height));
            assert_eq!(line.position_for_index(start - 1, height).map(|p| p.y), Some(gpui::px(0.)));
        }
    }
}
