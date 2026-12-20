//! what each setting may be, and how an app's stored form becomes the file's.

use serde_json::{Map, Value, json};

use crate::global_keys::{Combo, GlobalAction};
use crate::lanyard::parse_friend_id;
use crate::quality::Quality;
use crate::reporting::PlayThreshold;

/// the longest text kept from a file: an address, or a display's name.
const TEXT_MAX: usize = 512;
const FRIENDS_MAX: usize = 1000;

#[derive(Clone, Copy, Debug)]
pub enum Kind {
    Switch,
    /// `null` leaves it to the desktop.
    SwitchOrAuto,
    Whole(i64, i64),
    Number(f64, f64),
    Choice(&'static [&'static str]),
    /// any of these, in this order.
    Names(&'static [&'static str]),
    Color,
    /// empty, or an http or https address.
    Address,
    /// `off`, or a layer's kind and language.
    LyricLayer,
    /// `automatic`, `all`, `main`, or one display by id and name.
    IslandDisplay,
    Friends,
    /// recorded keys by action id, in the platform's own key codes.
    Shortcuts,
    Quality,
    Threshold,
}

impl Kind {
    /// the value as the file holds it, or `None` when it isn't one this setting can have.
    pub fn clean(&self, v: &Value) -> Option<Value> {
        match self {
            Kind::Switch => v.is_boolean().then(|| v.clone()),
            Kind::SwitchOrAuto => (v.is_boolean() || v.is_null()).then(|| v.clone()),
            Kind::Whole(min, max) => whole(v).filter(|n| (min..=max).contains(&n)).map(Value::from),
            Kind::Number(min, max) => v.as_f64().filter(|n| (*min..=*max).contains(n)).map(Value::from),
            Kind::Choice(of) => v.as_str().filter(|s| of.contains(s)).map(Value::from),
            Kind::Names(of) => v.as_array().map(|list| of.iter().filter(|n| list.iter().any(|v| v.as_str() == Some(**n))).copied().collect()),
            Kind::Color => color(v.as_str()?),
            Kind::Address => address(v.as_str()?).map(Value::from),
            Kind::LyricLayer => v.as_str().filter(|s| lyric_layer(s)).map(Value::from),
            Kind::IslandDisplay => v.as_str().filter(|s| island_display(s)).map(Value::from),
            Kind::Friends => v.as_array().map(|list| list.iter().filter_map(friend).take(FRIENDS_MAX).collect()),
            Kind::Shortcuts => v.as_object().map(|map| Value::Object(map.iter().filter(|(id, combo)| GlobalAction::from_id(id).is_some() && combo.as_str().and_then(Combo::parse).is_some()).map(|(k, v)| (k.clone(), v.clone())).collect())),
            Kind::Quality => quality(v),
            Kind::Threshold => threshold(v).map(|t| json!({ "percent": t.percent, "or_four_minutes": t.cap_at_four_minutes })),
        }
    }
}

/// a whole number, also one an app stored as `100.0`.
fn whole(v: &Value) -> Option<i64> {
    v.as_i64().or_else(|| v.as_f64().filter(|n| n.fract() == 0.0 && n.abs() < 1e15).map(|n| n as i64))
}

fn color(text: &str) -> Option<Value> {
    let hex = text.trim().trim_start_matches('#');
    (hex.len() == 6 && hex.bytes().all(|b| b.is_ascii_hexdigit())).then(|| Value::from(format!("#{}", hex.to_ascii_lowercase())))
}

/// an address with any login in it taken out, since the file holds no secrets.
pub fn address(text: &str) -> Option<String> {
    let text = text.trim();
    if text.is_empty() {
        return Some(String::new());
    }
    if text.len() > TEXT_MAX {
        return None;
    }
    let mut url = url::Url::parse(text).ok().filter(|u| matches!(u.scheme(), "http" | "https") && u.has_host())?;
    if url.username().is_empty() && url.password().is_none() && url.query().is_none() && url.fragment().is_none() {
        return Some(text.to_string());
    }
    let _ = url.set_username("");
    let _ = url.set_password(None);
    url.set_query(None);
    url.set_fragment(None);
    Some(url.as_str().trim_end_matches('/').to_string())
}

fn lyric_layer(text: &str) -> bool {
    if text == "off" {
        return true;
    }
    let (kind, lang) = text.split_once(':').unwrap_or((text, ""));
    matches!(kind, "translation" | "pronunciation") && lang.len() <= 35 && lang.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

fn island_display(text: &str) -> bool {
    matches!(text, "automatic" | "all" | "main") || text.len() <= TEXT_MAX && text.strip_prefix("one:").and_then(|t| t.split_once('|')).is_some_and(|(id, _)| !id.is_empty())
}

fn friend(v: &Value) -> Option<Value> {
    let id = parse_friend_id(v.get("id")?.as_str()?)?;
    let name = v.get("name").and_then(Value::as_str).map(|n| n.chars().take(TEXT_MAX).collect::<String>()).filter(|n| !n.trim().is_empty());
    Some(match name {
        Some(name) => json!({ "id": id, "name": name }),
        None => json!({ "id": id }),
    })
}

/// one this build can play, at a bitrate it offers.
fn quality(v: &Value) -> Option<Value> {
    let quality = match serde_json::from_value::<Quality>(v.clone()).ok()? {
        Quality::Original => Quality::Original,
        Quality::Transcode { codec, kbps } => Quality::new(codec.id(), kbps).ok()?,
    };
    serde_json::to_value(quality).ok()
}

fn threshold(v: &Value) -> Option<PlayThreshold> {
    PlayThreshold::new(v.get("percent")?.as_u64()?.try_into().ok()?, v.get("or_four_minutes")?.as_bool()?)
}

/// how a store writes a value the file writes differently.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Codec {
    Same,
    /// the desktop app's language: `null` for the system's.
    NullIsSystem,
    /// the Mac's output policy: `follow` or `device`.
    FollowsSong,
    /// `meta` rows are text.
    Text,
    Flag,
    JsonText,
    Threshold,
}

impl Codec {
    pub fn read(self, stored: &Value) -> Option<Value> {
        let text = || stored.as_str();
        Some(match self {
            Codec::Same | Codec::Text => stored.clone(),
            Codec::NullIsSystem => if stored.is_null() { Value::from("system") } else { stored.clone() },
            Codec::FollowsSong => Value::from(text()? != "device"),
            Codec::Flag => match text()? {
                "1" => Value::Bool(true),
                "0" => Value::Bool(false),
                _ => return None,
            },
            Codec::JsonText => serde_json::from_str(text()?).ok()?,
            Codec::Threshold => {
                let t = PlayThreshold::from_stored(text()?)?;
                json!({ "percent": t.percent, "or_four_minutes": t.cap_at_four_minutes })
            }
        })
    }

    /// `value` has been through [`Kind::clean`].
    pub fn write(self, value: &Value) -> Value {
        match self {
            Codec::Same | Codec::Text => value.clone(),
            Codec::NullIsSystem => if value == "system" { Value::Null } else { value.clone() },
            Codec::FollowsSong => Value::from(if value == &Value::Bool(false) { "device" } else { "follow" }),
            Codec::Flag => Value::from(if value == &Value::Bool(true) { "1" } else { "0" }),
            Codec::JsonText => Value::from(value.to_string()),
            Codec::Threshold => Value::from(threshold(value).unwrap_or_default().to_stored()),
        }
    }
}

/// the stored value under a Mac defaults key, or a path in the desktop app's settings file.
pub fn stored<'a>(store: &'a Value, name: &str) -> Option<&'a Value> {
    if let Some(v) = store.get(name) {
        return Some(v);
    }
    name.contains('/').then(|| name.split('/').try_fold(store, |at, part| at.get(part))).flatten()
}

/// writes `value` at a path, making the objects on the way.
pub fn put(store: &mut Value, path: &str, value: Value) {
    let mut at = store;
    let mut parts = path.split('/').peekable();
    while let Some(part) = parts.next() {
        if !at.is_object() {
            *at = Value::Object(Map::new());
        }
        let map = at.as_object_mut().expect("made an object");
        if parts.peek().is_none() {
            map.insert(part.to_string(), value);
            return;
        }
        at = map.entry(part.to_string()).or_insert_with(|| Value::Object(Map::new()));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_value_outside_its_kind_is_dropped() {
        let zoom = Kind::Whole(70, 130);
        assert_eq!(zoom.clean(&json!(100.0)), Some(json!(100)));
        for bad in [json!(69), json!(131), json!(100.5), json!("100"), json!(true), Value::Null] {
            assert_eq!(zoom.clean(&bad), None, "{bad}");
        }
        assert_eq!(Kind::Color.clean(&json!("#5A93F5")), Some(json!("#5a93f5")));
        assert_eq!(Kind::Color.clean(&json!("blue")), None);
        assert_eq!(Kind::Names(&["artist", "album", "genre"]).clean(&json!(["genre", "artist", "shoe size", 4])), Some(json!(["artist", "genre"])));
        assert_eq!(Kind::Friends.clean(&json!([{"id": "123456789012345678", "name": "Sam", "token": "x"}, {"id": "no"}, 3])), Some(json!([{"id": "123456789012345678", "name": "Sam"}])));
        assert_eq!(Kind::Shortcuts.clean(&json!({"playPause": "ctrl+alt+49", "launchMissiles": "ctrl+1", "next": "nope"})), Some(json!({"playPause": "ctrl+alt+49"})));
        assert_eq!(Kind::Quality.clean(&json!({"format": "transcode", "codec": "mp3", "kbps": 193})), None);
        assert_eq!(Kind::Threshold.clean(&json!({"percent": 61, "or_four_minutes": true})), None);
        assert!(Kind::LyricLayer.clean(&json!("translation:pt-BR")).is_some() && Kind::LyricLayer.clean(&json!("karaoke:en")).is_none());
        assert!(Kind::IslandDisplay.clean(&json!("one:4F|Studio Display")).is_some() && Kind::IslandDisplay.clean(&json!("one:")).is_none());
    }

    #[test]
    fn addresses_lose_a_login() {
        assert_eq!(address(" https://music.example.org/nav ").as_deref(), Some("https://music.example.org/nav"));
        assert_eq!(address("https://sam:secret@music.example.org/nav?token=secret#x").as_deref(), Some("https://music.example.org/nav"));
        assert_eq!(address("").as_deref(), Some(""));
        assert_eq!(address("file:///etc/passwd"), None);
        assert_eq!(address("music.example.org"), None);
    }

    #[test]
    fn paths_are_made_as_needed() {
        let mut store = json!({"zoom": 100, "accounts": {"a": {"autoplay": true}}});
        put(&mut store, "accounts/b/autoplay", json!(false));
        put(&mut store, "zoom", json!(90));
        assert_eq!(store, json!({"zoom": 90, "accounts": {"a": {"autoplay": true}, "b": {"autoplay": false}}}));
        assert_eq!(stored(&store, "accounts/b/autoplay"), Some(&json!(false)));
        assert_eq!(stored(&store, "accounts/c/autoplay"), None);
    }
}
