//! what an account keeps about its playlists: each list's sort, the sidebar's order and its pins. anything for a
//! playlist this library doesn't have is dropped.

use std::collections::{BTreeMap, HashSet};

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use serde_json::{Value, json};

/// Liked Songs' place among the sorted lists, beside the playlist ids.
const LIKED: &str = "liked";
/// the Mac's names for two columns whose plain names mean a sort menu's order there.
const MAC_COLUMNS: [(&str, &str); 2] = [("dateAdded", "added"), ("playCount", "plays")];
const SORTS: [&str; 8] = ["title", "time", "artist", "album", "genre", "added", "plays", LIKED];

/// `title:asc` as both apps may have saved it, with the file's column names.
fn sort_key(text: &str) -> Option<String> {
    let (column, direction) = text.split_once(':')?;
    let column = MAC_COLUMNS.iter().find(|(mac, _)| *mac == column).map_or(column, |(_, file)| file);
    (SORTS.contains(&column) && matches!(direction, "asc" | "desc")).then(|| format!("{column}:{direction}"))
}

fn mac_sort_key(text: &str) -> String {
    let (column, direction) = text.split_once(':').unwrap_or((text, "asc"));
    let column = MAC_COLUMNS.iter().find(|(_, file)| *file == column).map_or(column, |(mac, _)| mac);
    format!("{column}:{direction}")
}

fn ids(v: Option<&Value>) -> Vec<String> {
    v.and_then(Value::as_array).map(|list| list.iter().filter_map(|v| Some(v.as_str()?.to_string())).collect()).unwrap_or_default()
}

/// the Mac stores the pins as data, handed over as `{"$data": base64}`.
fn read_data(v: &Value) -> Value {
    match v.get(super::DATA).and_then(Value::as_str) {
        Some(text) => STANDARD.decode(text).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default(),
        None => v.clone(),
    }
}

fn as_data(v: &Value) -> Value {
    json!({ super::DATA: STANDARD.encode(v.to_string()) })
}

/// one entry as the file holds it, whatever app stored it.
pub fn clean(key: &str, stored: &Value) -> Option<Value> {
    match key {
        "list_sorts" => {
            let sorts: BTreeMap<String, String> = stored.as_object()?.iter().filter_map(|(id, v)| Some((id.clone(), sort_key(v.as_str()?)?))).collect();
            Some(json!(sorts))
        }
        "sidebar_order" => stored.is_array().then(|| json!(ids(Some(stored)))),
        "sidebar_pins" => {
            let pins = read_data(stored);
            pins.is_object().then(|| json!({ "pinned": ids(pins.get("pinned")), "unpinned": ids(pins.get("unpinned")) }))
        }
        _ => None,
    }
}

/// `file` without what isn't in `playlists`.
pub fn known(key: &str, file: &Value, playlists: &HashSet<String>) -> Option<Value> {
    let clean = clean(key, file)?;
    let keep = |list: Vec<String>| list.into_iter().filter(|id| playlists.contains(id)).collect::<Vec<_>>();
    Some(match key {
        "list_sorts" => Value::Object(clean.as_object()?.iter().filter(|(id, _)| *id == LIKED || playlists.contains(*id)).map(|(id, v)| (id.clone(), v.clone())).collect()),
        "sidebar_order" => json!(keep(ids(Some(&clean)))),
        _ => json!({ "pinned": keep(ids(clean.get("pinned"))), "unpinned": keep(ids(clean.get("unpinned"))) }),
    })
}

/// the entry of an account that never arranged, pinned or sorted anything.
pub fn none(key: &str) -> Option<Value> {
    match key {
        "list_sorts" => Some(json!({})),
        "sidebar_order" => Some(json!([])),
        "sidebar_pins" => Some(json!({ "pinned": [], "unpinned": [] })),
        _ => None,
    }
}

pub fn playlist_ids(items: &Value) -> impl Iterator<Item = &str> {
    fn list(v: Option<&Value>) -> impl Iterator<Item = &str> {
        v.and_then(Value::as_array).into_iter().flatten().filter_map(Value::as_str)
    }
    let pins = items.get("sidebar_pins");
    let sorted = items.get("list_sorts").and_then(Value::as_object).into_iter().flat_map(|m| m.keys().map(String::as_str)).filter(|id| *id != LIKED);
    sorted.chain(list(items.get("sidebar_order"))).chain(list(pins.and_then(|p| p.get("pinned")))).chain(list(pins.and_then(|p| p.get("unpinned"))))
}

/// the file's entry in this app's form. a playlist it doesn't name keeps the place and the pin a new one gets.
pub fn stored(key: &str, file: &Value, mac: bool) -> Option<Value> {
    let file = clean(key, file)?;
    Some(match key {
        "list_sorts" if mac => Value::Object(file.as_object()?.iter().map(|(id, v)| (id.clone(), mac_sort_key(v.as_str().unwrap_or_default()).into())).collect()),
        "sidebar_pins" if mac => as_data(&file),
        _ => file,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn library(ids: &[&str]) -> HashSet<String> {
        ids.iter().map(|id| id.to_string()).collect()
    }

    #[test]
    fn sorts_move_between_the_apps_names_for_a_column() {
        let mac = json!({"p1": "dateAdded:asc", "p2": "playCount:desc", "liked": "liked:asc", "p3": "shoe:asc", "p4": 4});
        let file = clean("list_sorts", &mac).unwrap();
        assert_eq!(file, json!({"p1": "added:asc", "p2": "plays:desc", "liked": "liked:asc"}));
        assert_eq!(stored("list_sorts", &file, true), Some(json!({"p1": "dateAdded:asc", "p2": "playCount:desc", "liked": "liked:asc"})));
        assert_eq!(stored("list_sorts", &file, false), Some(file));
    }

    #[test]
    fn what_this_library_lacks_is_dropped() {
        let here = library(&["p1"]);
        assert_eq!(known("list_sorts", &json!({"p1": "title:asc", "gone": "title:asc", "liked": "time:asc"}), &here), Some(json!({"p1": "title:asc", "liked": "time:asc"})));
        assert_eq!(known("sidebar_order", &json!(["gone", "p1", 3]), &here), Some(json!(["p1"])));
        assert_eq!(known("sidebar_pins", &json!({"pinned": ["p1", "gone"], "unpinned": ["gone"]}), &here), Some(json!({"pinned": ["p1"], "unpinned": []})));
        assert_eq!(known("sidebar_order", &json!("p1"), &here), None);
    }

    #[test]
    fn the_files_arrangement_is_taken_as_it_is_and_none_is_one_too() {
        for mac in [true, false] {
            assert_eq!(stored("sidebar_order", &json!(["b", "a"]), mac), Some(json!(["b", "a"])));
            for key in ["list_sorts", "sidebar_order", "sidebar_pins"] {
                let empty = stored(key, &none(key).unwrap(), mac).unwrap();
                assert_eq!(clean(key, &empty), none(key), "{key}");
            }
        }
        let pins = stored("sidebar_pins", &json!({"pinned": ["c"], "unpinned": ["a"]}), true).unwrap();
        assert!(pins.get(super::super::DATA).is_some(), "the Mac keeps them as data");
        assert_eq!(clean("sidebar_pins", &pins), Some(json!({"pinned": ["c"], "unpinned": ["a"]})));
    }
}
