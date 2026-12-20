//! the equalizer model lives in `navia_core::audio::eq_model`. this keeps where it's saved and how its numbers read.

pub use navia_core::audio::eq_model::*;

use crate::i18n::tr;

fn path() -> Option<std::path::PathBuf> {
    crate::persist::config_dir().map(|d| d.join("equalizer.json"))
}

/// the settings in `equalizer.json` in the config folder.
pub trait Stored {
    fn load() -> Self;
    fn save(&self);
}

impl Stored for EqState {
    fn load() -> Self {
        path().and_then(|p| std::fs::read_to_string(p).ok()).map(|text| EqState::from_json_text(&text)).unwrap_or_default()
    }

    fn save(&self) {
        let Some(path) = path() else { return };
        if let Some(dir) = path.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        let _ = std::fs::write(path, serde_json::to_vec_pretty(&self.to_json()).unwrap_or_default());
    }
}

/// `0`, or a signed value with one decimal and a real minus sign.
pub fn format_db(g: f32) -> String {
    if g == 0.0 {
        "0".to_string()
    } else {
        format!("{}{}", if g > 0.0 { '+' } else { '\u{2212}' }, crate::i18n::fmt_dec(g.abs() as f64, 1))
    }
}

pub fn format_freq(f: f32) -> String {
    if f < 1000.0 {
        return format!("{} Hz", crate::i18n::fmt_int(f.round() as i64));
    }
    let text = format!("{:.*}", if f < 10000.0 { 2 } else { 1 }, f / 1000.0);
    format!("{} kHz", crate::i18n::decimal_text(text.trim_end_matches('0').trim_end_matches('.')))
}

/// an AutoEQ file read, with the reason in words when it can't be.
pub fn read_autoeq(name: &str, text: &str) -> Result<Headphone, String> {
    parse_autoeq(name, text).map_err(|e| match e {
        AutoEqError::Preamp => tr("The preamp line isn't a number.").to_string(),
        AutoEqError::NoFilters => tr("No filters were found. Pick an AutoEQ ParametricEQ.txt file.").to_string(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats() {
        assert_eq!(format_db(0.0), "0");
        assert_eq!(format_db(1.5), "+1.5");
        assert_eq!(format_db(-3.0), "\u{2212}3.0");
        assert_eq!(format_freq(100.0), "100 Hz");
        assert_eq!(format_freq(1500.0), "1.5 kHz");
        assert_eq!(format_freq(12000.0), "12 kHz");
    }
}
