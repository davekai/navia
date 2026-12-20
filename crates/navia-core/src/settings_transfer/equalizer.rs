//! the equalizer and the chosen output. device ids differ between computers, so outputs are matched by name.

use serde_json::{Map, Value, json};

use super::registry::Platform;
use crate::audio::eq_model::{CustomPreset, EqMode, EqProfile, EqState, OUTPUT_DEFAULT, WaitingOutput, headphone_from, headphone_json, preset_from, preset_json, waiting_from, waiting_json};

pub fn export(eq: &EqState, platform: Platform) -> Value {
    let mut outputs: Vec<WaitingOutput> = eq
        .profiles
        .iter()
        .map(|(id, profile)| WaitingOutput { id: id.clone(), name: eq.output_names.get(id).cloned().unwrap_or_default(), platform: platform.id().into(), profile: profile.clone() })
        .collect();
    outputs.sort_by(|a, b| (a.id != OUTPUT_DEFAULT, &a.name, &a.id).cmp(&(b.id != OUTPUT_DEFAULT, &b.name, &b.id)));
    outputs.extend(eq.waiting.iter().cloned());
    json!({
        "enabled": eq.enabled,
        "outputs": outputs.iter().map(waiting_json).collect::<Vec<_>>(),
        CUSTOM: eq.custom.iter().map(preset_json).collect::<Vec<_>>(),
        HEADPHONES: eq.headphones.iter().map(headphone_json).collect::<Vec<_>>(),
    })
}

const CUSTOM: &str = "custom";
const HEADPHONES: &str = "headphones";
/// another person's presets, which join the ones here.
const ADDED: &str = "added";

/// another person's section: their presets are added, and the headphones they loaded stay theirs.
pub fn as_anothers(section: &mut Map<String, Value>) {
    section.remove(HEADPHONES);
    if let Some(custom) = section.remove(CUSTOM) {
        section.insert(ADDED.into(), custom);
    }
}

/// this computer's output an exported one is: the same id, else the same name.
fn here(eq: &EqState, id: &str, name: &str) -> Option<String> {
    if id == OUTPUT_DEFAULT || eq.output_names.contains_key(id) {
        return Some(id.to_string());
    }
    let mut same: Vec<&String> = eq.output_names.iter().filter(|(_, n)| !name.is_empty() && *n == name).map(|(id, _)| id).collect();
    same.sort();
    same.first().map(|id| id.to_string())
}

/// the file's presets in place of the ones here, and its profiles. one whose output isn't here waits for it, and an output
/// the file doesn't know keeps its own.
pub fn import(eq: &mut EqState, file: &Value) {
    if let Some(on) = file.get("enabled").and_then(Value::as_bool) {
        eq.enabled = on;
    }
    let list = |key: &str| file.get(key).and_then(Value::as_array);
    let renamed = add_presets(eq, list(ADDED).into_iter().flatten().filter_map(preset_from));
    if list("outputs").is_some() {
        eq.waiting.clear();
    }
    for mut output in list("outputs").into_iter().flatten().filter_map(waiting_from) {
        new_filter_ids(&mut eq.next_id, &mut output.profile);
        if list(ADDED).is_some() {
            fit_to_here(eq, &renamed, &mut output.profile);
        }
        match here(eq, &output.id, &output.name) {
            Some(id) => {
                eq.profiles.insert(id, output.profile);
            }
            None => eq.waiting.push(output),
        }
    }
    if let Some(custom) = list(CUSTOM) {
        eq.custom = custom.iter().filter_map(preset_from).collect();
    }
    if let Some(headphones) = list(HEADPHONES) {
        eq.headphones = headphones.iter().filter_map(headphone_from).collect();
    }
}

/// a preset that got another name here.
struct Renamed {
    mode: EqMode,
    from: String,
    to: String,
}

fn same_curve(a: &CustomPreset, b: &CustomPreset) -> bool {
    let filters = |p: &CustomPreset| p.filters.iter().flatten().map(|f| (f.freq, f.gain, f.q)).collect::<Vec<_>>();
    a.gains == b.gains && filters(a) == filters(b)
}

/// adds presets without touching one here. the same curve under the same name is here already, and another curve gets the
/// next free name.
fn add_presets(eq: &mut EqState, theirs: impl Iterator<Item = CustomPreset>) -> Vec<Renamed> {
    let mut renamed = Vec::new();
    for mut preset in theirs {
        let from = preset.name.clone();
        let (stem, mut number) = match from.rsplit_once(' ').map(|(stem, n)| (stem, n.parse::<u32>())) {
            Some((stem, Ok(n))) if !stem.is_empty() => (stem, n),
            _ => (from.as_str(), 1),
        };
        let here = loop {
            match eq.custom.iter().find(|p| p.mode == preset.mode && p.name == preset.name) {
                Some(p) if same_curve(p, &preset) => break true,
                Some(_) => {
                    number = number.saturating_add(1);
                    preset.name = format!("{stem} {number}");
                }
                None => break false,
            }
        };
        if preset.name != from {
            renamed.push(Renamed { mode: preset.mode, from: from.clone(), to: preset.name.clone() });
        }
        if !here {
            eq.custom.push(preset);
        }
    }
    renamed
}

/// another person's profile names the presets as they are called here, and no headphone that isn't.
fn fit_to_here(eq: &EqState, renamed: &[Renamed], profile: &mut EqProfile) {
    for (mode, name) in [(EqMode::Graphic, &mut profile.preset), (EqMode::Parametric, &mut profile.parametric_preset)] {
        if let Some(r) = renamed.iter().find(|r| r.mode == mode && r.from == *name) {
            *name = r.to.clone();
        }
    }
    if !eq.headphones.iter().any(|h| h.name == profile.headphone) {
        profile.headphone.clear();
    }
}

/// filter ids count up on each computer, so imported ones could match another filter's here.
fn new_filter_ids(next: &mut u64, profile: &mut EqProfile) {
    for filter in &mut profile.filters {
        *next += 1;
        filter.id = *next;
    }
}

/// the chosen output, `null` for the system default.
pub fn export_output(eq: &EqState, chosen: Option<&str>, platform: Platform) -> Value {
    match chosen.filter(|id| !id.is_empty()) {
        Some(id) => json!({ "id": id, "name": eq.output_names.get(id).cloned().unwrap_or_default(), "platform": platform.id() }),
        None => Value::Null,
    }
}

/// the id here of the output the file chose, `Null` for the system default. `None` when that output isn't here, and the
/// choice stays as it is.
pub fn import_output(eq: &EqState, file: &Value) -> Option<Value> {
    if file.is_null() {
        return Some(Value::Null);
    }
    let name = file.get("name").and_then(Value::as_str).unwrap_or_default();
    here(eq, file.get("id")?.as_str()?, name).map(Value::from)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::audio::effects::{CompressorPreset, ReverbPreset};
    use crate::audio::eq_model::{Correction, EqFilter, Headphone};

    fn preamp(eq: &EqState, id: &str) -> Option<f32> {
        eq.profiles.get(id).map(|p| p.preamp)
    }

    fn with(outputs: &[(&str, &str, f32)]) -> EqState {
        let mut eq = EqState { enabled: true, ..Default::default() };
        for (id, name, preamp) in outputs {
            eq.output = id.to_string();
            eq.profile().preamp = *preamp;
            if !name.is_empty() {
                eq.output_names.insert(id.to_string(), name.to_string());
            }
        }
        eq
    }

    #[test]
    fn outputs_match_by_id_then_name_and_the_rest_wait_for_theirs() {
        let mut from = with(&[("default", "", -1.0), ("airplay:kitchen", "Kitchen", -2.0), ("alsa:usb", "USB Audio", -3.0), ("alsa:dock", "Dock", -4.0)]);
        from.output = "alsa:usb".into();
        let p = from.profile();
        (p.compressor, p.compressor_preset) = (true, CompressorPreset::Night);
        (p.reverb, p.reverb_preset, p.reverb_mix) = (true, ReverbPreset::Hall, 40.0);
        let file = export(&from, Platform::Linux);

        let mut to = with(&[("coreaudio:9", "USB Audio", 5.0), ("coreaudio:1", "Speakers", 6.0)]);
        to.output_names.insert("airplay:kitchen".into(), "Kitchen".into());
        import(&mut to, &file);
        assert_eq!((preamp(&to, "default"), preamp(&to, "airplay:kitchen"), preamp(&to, "coreaudio:9")), (Some(-1.0), Some(-2.0), Some(-3.0)));
        assert_eq!(preamp(&to, "coreaudio:1"), Some(6.0), "an output only here keeps its profile");
        let usb = &to.profiles["coreaudio:9"];
        assert!(usb.compressor && usb.compressor_preset == CompressorPreset::Night && usb.reverb && usb.reverb_preset == ReverbPreset::Hall && usb.reverb_mix == 40.0);
        assert_eq!(to.waiting.iter().map(|w| (w.id.as_str(), w.platform.as_str())).collect::<Vec<_>>(), [("alsa:dock", "linux")]);

        // kept through a save and another export, then taken by the output of that name.
        let mut to = EqState::from_json(&to.to_json());
        let again = export(&to, Platform::Mac);
        assert!(again["outputs"].as_array().unwrap().iter().any(|o| o["id"] == "alsa:dock" && o["platform"] == "linux"));
        assert!(to.note_outputs(&[("coreaudio:22".into(), "Dock".into())]));
        assert_eq!(preamp(&to, "coreaudio:22"), Some(-4.0));
        assert!(to.waiting.is_empty() && !to.note_outputs(&[("coreaudio:22".into(), "Dock".into())]));
    }

    #[test]
    fn presets_are_the_files_and_one_without_any_leaves_them() {
        let preset = |name: &str, gain: f32| CustomPreset { name: name.into(), mode: EqMode::Graphic, gains: Some([gain; 10]), filters: None };
        let from = EqState { custom: vec![preset("Car", 3.0), preset("Desk", 1.0)], ..Default::default() };
        let mut to = EqState { custom: vec![preset("Car", -3.0), preset("Bed", 2.0)], ..Default::default() };
        import(&mut to, &export(&from, Platform::Mac));
        let mut now: Vec<(String, f32)> = to.custom.iter().map(|p| (p.name.clone(), p.gains.unwrap()[0])).collect();
        now.sort_by(|a, b| a.0.cmp(&b.0));
        assert_eq!(now, [("Car".to_string(), 3.0), ("Desk".to_string(), 1.0)]);
        import(&mut to, &json!({"enabled": true}));
        assert_eq!(to.custom.len(), 2);
        import(&mut to, &export(&EqState::default(), Platform::Mac));
        assert!(to.custom.is_empty());
    }

    #[test]
    fn another_persons_presets_join_the_ones_here_and_replace_none() {
        let graphic = |name: &str, gain: f32| CustomPreset { name: name.into(), mode: EqMode::Graphic, gains: Some([gain; 10]), filters: None };
        let parametric = |name: &str, id: u64, gain: f32| CustomPreset { name: name.into(), mode: EqMode::Parametric, gains: None, filters: Some(vec![EqFilter { id, freq: 100.0, gain, q: 1.0 }]) };
        let headphone = |name: &str| Headphone { name: name.into(), group: "Mine".into(), correction: Correction::Bands([1.0; 10]) };
        let mut from = with(&[("default", "", 0.0)]);
        from.custom = vec![graphic("Bass", 5.0), graphic("Car", 3.0), graphic("Desk", 1.0), graphic("Den 4", 7.0), parametric("Bass", 1, 2.0), parametric("Car", 2, 4.0)];
        from.headphones = vec![headphone("Theirs"), headphone("Both")];
        let p = from.profile();
        (p.preset, p.parametric_preset, p.headphone) = ("Bass".into(), "Car".into(), "Theirs".into());
        let mut file = export(&from, Platform::Mac);
        as_anothers(file.as_object_mut().unwrap());

        let mine = vec![graphic("Bass", -1.0), graphic("Car", 3.0), graphic("Bass 2", 9.0), graphic("Den 4", 2.0), parametric("Car", 8, 4.0)];
        let mut to = EqState { custom: mine.clone(), headphones: vec![headphone("Both")], ..Default::default() };
        import(&mut to, &file);
        assert_eq!(to.custom[..mine.len()], mine, "the ones here stay as they are");
        assert_eq!(to.custom[mine.len()..], [graphic("Bass 3", 5.0), graphic("Desk", 1.0), graphic("Den 5", 7.0), parametric("Bass", 1, 2.0)]);
        let p = &to.profiles["default"];
        assert_eq!((p.preset.as_str(), p.parametric_preset.as_str(), p.headphone.as_str()), ("Bass 3", "Car", ""), "the profile names the preset by its name here");
        assert_eq!(to.headphones, [headphone("Both")]);

        let before = to.clone();
        import(&mut to, &file);
        assert_eq!(to.custom, before.custom, "the same file again adds nothing");
    }

    #[test]
    fn the_chosen_output_is_found_by_name_or_left_alone() {
        let from = with(&[("alsa:usb", "USB Audio", 0.0)]);
        let file = export_output(&from, Some("alsa:usb"), Platform::Linux);
        let to = with(&[("coreaudio:9", "USB Audio", 0.0)]);
        assert_eq!(import_output(&to, &file), Some(json!("coreaudio:9")));
        assert_eq!(import_output(&EqState::default(), &file), None);
        assert_eq!(import_output(&to, &export_output(&from, None, Platform::Linux)), Some(Value::Null));
        assert_eq!(import_output(&to, &json!(7)), None);
    }
}
