//! older settings files, brought up to this version one step at a time. settings added since are just absent, and stay
//! as they are here.

use serde_json::{Map, Value};

/// turns a file of version `n` into `n + 1`.
pub type Step = fn(&mut Map<String, Value>);

/// the step at `n - 1` takes version `n` up. never edit one once released. every released version keeps a sample file
/// in `tests/fixtures/settings`, read by a test.
pub const STEPS: &[Step] = &[];

/// a file from a newer version is left as it is: what this one knows of it still applies.
pub fn upgrade(file: &mut Map<String, Value>, version: u64, steps: &[Step]) {
    for step in steps.iter().skip(usize::try_from(version.saturating_sub(1)).unwrap_or(usize::MAX)) {
        step(file);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn renamed(file: &mut Map<String, Value>) {
        let settings = file.get_mut("settings").and_then(Value::as_object_mut).unwrap();
        if let Some(v) = settings.remove("player.old_name") {
            settings.insert("player.position".into(), v);
        }
    }

    fn doubled(file: &mut Map<String, Value>) {
        let settings = file.get_mut("settings").and_then(Value::as_object_mut).unwrap();
        if let Some(n) = settings.get("playback.crossfade_seconds").and_then(Value::as_i64) {
            settings.insert("playback.crossfade_seconds".into(), json!(n * 2));
        }
    }

    #[test]
    fn a_file_goes_through_the_steps_after_its_version_only() {
        let file = || json!({"settings": {"player.old_name": "bar", "playback.crossfade_seconds": 3}}).as_object().unwrap().clone();
        let mut first = file();
        upgrade(&mut first, 1, &[renamed, doubled]);
        assert_eq!(Value::Object(first), json!({"settings": {"player.position": "bar", "playback.crossfade_seconds": 6}}));
        let mut second = file();
        upgrade(&mut second, 2, &[renamed, doubled]);
        assert_eq!(second["settings"]["player.old_name"], "bar");
        assert_eq!(second["settings"]["playback.crossfade_seconds"], 6);
        for current in [3, 99] {
            let mut newer = file();
            upgrade(&mut newer, current, &[renamed, doubled]);
            assert_eq!(newer, file());
        }
    }
}
