//! settings as a file: saved from one app, loaded into any other, whatever the platform.
//!
//! each app hands over what it stores as JSON and gets back what to write. the mapping, checks and defaults are all in
//! [`registry`]. an import is staged and applied at the next start, before the app loads its settings, so a running app
//! never writes over it: [`stage`], then [`staged_settings`] and [`staged_settings_done`] at the next start, then
//! [`finish`] once the account's library is open.

mod equalizer;
mod file;
mod items;
mod links;
mod memory;
pub mod migrate;
mod pending;
pub mod registry;
mod values;

use std::path::Path;

use serde_json::{Map, Value, json};

pub use file::{ReadError, SettingsFile};
pub(crate) use memory::join_history;
pub use pending::{Finished, finish, import_waiting, stage, staged_settings, staged_settings_done};
pub use registry::Platform;
pub use values::put;

use crate::Result;
use crate::audio::eq_model::EqState;
use crate::library::Library;
use registry::{EQUALIZER, ITEMS, OUTPUT, SETTINGS, Setting, Slot};

/// how an app hands over stored bytes: `{"$data": base64}`.
pub const DATA: &str = "$data";
/// the chosen output's key in the file, matched by name like the equalizer's outputs.
const OUTPUT_KEY: &str = "playback.output_device";

/// the app saving or loading a file, and the account signed in to it.
#[derive(Clone, Copy)]
pub struct App<'a> {
    pub platform: Platform,
    pub version: &'a str,
    /// how it was installed, for information only.
    pub package: &'a str,
    /// its stored settings: the Mac's defaults, or the desktop app's settings file with the equalizer's text and the
    /// login item added under the registry's names.
    pub store: &'a Value,
    /// where it keeps its own files.
    pub folder: &'a Path,
    /// the key its data here goes by, from [`crate::accounts::data_key`].
    pub account: &'a str,
    pub server: &'a str,
    pub username: &'a str,
}

/// `Navia Settings 2026-12-13.json`, with the local date.
pub fn file_name(now_ms: i64) -> String {
    let now = now_ms / 1000;
    format!("Navia Settings {}.json", crate::smart_editor::preview::iso_from_unix(now + crate::dates::utc_offset(now)))
}

/// the settings of `app` and of the account signed in to it. only what the registry names is read, so nothing else an
/// app stores can end up in the file.
pub fn export(db: &Library, app: &App, now_ms: i64) -> Result<SettingsFile> {
    let key = app.account;
    let eq = EqState::from_json_text(stored_text(app.store, EQUALIZER).unwrap_or_default());
    let mut file = SettingsFile::new(
        json!({ "version": app.version, "platform": app.platform.id(), "package": app.package }),
        crate::library::iso8601_ms(now_ms.max(0) as u64),
    );
    let mut settings = app_settings(app, key, false);
    let output = if app.platform == Platform::Mac { OUTPUT.0 } else { OUTPUT.1 };
    settings.insert(OUTPUT_KEY.into(), equalizer::export_output(&eq, stored_text(app.store, output), app.platform));
    file.root.insert("settings".into(), settings.into());
    file.root.insert("equalizer".into(), equalizer::export(&eq, app.platform));

    let mut account_settings = app_settings(app, key, true);
    for s in SETTINGS {
        let Some(slot) = &s.meta else { continue };
        let stored = db.meta(slot.name)?.map(Value::from);
        account_settings.extend(value_of(s, slot, stored.as_ref()).map(|v| (s.key.to_string(), v)));
    }
    let items: Map<String, Value> = ITEMS
        .iter()
        .filter_map(|(name, mac, desktop)| {
            let slot = if app.platform == Platform::Mac { mac } else { desktop };
            let stored = values::stored(app.store, &slot.name.replace("{account}", key)).and_then(|v| items::clean(name, v));
            Some((name.to_string(), stored.or_else(|| items::none(name))?))
        })
        .collect();
    let account = json!({
        "id": db.meta(crate::accounts::META_ID)?,
        "server": values::address(app.server).unwrap_or_default(),
        "username": app.username,
        "settings": account_settings,
        "items": items,
        "links": links::export(db)?,
        "autoplay": memory::export(db)?,
    });
    file.root.insert("account".into(), account);
    pending::add_carried(app, key, &mut file);
    Ok(file)
}

/// [`export`] to a path the user picked.
pub fn export_to(path: &Path, db: &Library, app: &App, now_ms: i64) -> Result<()> {
    Ok(crate::private_file::write(path, export(db, app, now_ms)?.text().as_bytes())?)
}

/// an import drops what belongs to songs and playlists this library doesn't have, so it waits for the first full sync.
pub fn can_import(db: &Library) -> bool {
    db.fully_synced()
}

fn stored_text<'a>(store: &'a Value, name: &str) -> Option<&'a str> {
    values::stored(store, name)?.as_str()
}

/// what the app itself stores, app-wide or for the account.
fn app_settings(app: &App, account_key: &str, account: bool) -> Map<String, Value> {
    SETTINGS
        .iter()
        .filter(|s| s.account == account)
        .filter_map(|s| {
            let slot = s.slot(app.platform)?;
            let stored = values::stored(app.store, &slot.name.replace("{account}", account_key));
            Some((s.key.to_string(), value_of(s, slot, stored)?))
        })
        .collect()
}

/// a stored value as the file holds it. one nobody changed is written as its default, so the file says what the app did, and
/// a choice nobody made yet as `null`.
fn value_of(setting: &Setting, slot: &Slot, stored: Option<&Value>) -> Option<Value> {
    match stored {
        Some(v) => setting.kind.clean(&slot.codec.read(v)?),
        None => Some(setting.default().unwrap_or_default()),
    }
}

#[cfg(test)]
mod tests;
