//! Settings > Backup through `navia_core::settings_transfer`. the app hands over its defaults as JSON text, with data
//! as `{"$data": base64}`, and gets back what to write.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use navia_core::dates::now_ms;
use navia_core::settings_transfer::{self as transfer, App, Platform, ReadError, SettingsFile};
use serde_json::Value;

use crate::{NaviaCore, NaviaError};

#[derive(Debug, thiserror::Error, uniffi::Error)]
pub enum SettingsFileProblem {
    #[error("that file couldn't be read")]
    Unreadable,
    #[error("this isn't a Navia settings file")]
    NotSettings,
    #[error("this settings file is damaged")]
    Damaged,
}

impl From<ReadError> for SettingsFileProblem {
    fn from(e: ReadError) -> Self {
        match e {
            ReadError::Unreadable => SettingsFileProblem::Unreadable,
            ReadError::NotSettings => SettingsFileProblem::NotSettings,
            ReadError::Damaged => SettingsFileProblem::Damaged,
        }
    }
}

/// a settings file that was read, for the confirmation and the import.
#[derive(uniffi::Object)]
pub struct NaviaSettingsFile {
    file: SettingsFile,
}

#[uniffi::export]
impl NaviaSettingsFile {
    /// saved by a newer Navia, so some of it may be left out.
    pub fn newer(&self) -> bool {
        self.file.newer
    }
}

/// what an import left for the app to say.
#[derive(uniffi::Record, Clone, Debug, PartialEq)]
pub struct SettingsImported {
    pub complete: bool,
    /// two-way playlists or Liked Songs came in, which need their account connected.
    pub two_way: bool,
}

#[uniffi::export]
pub fn read_settings_file(path: String) -> Result<Arc<NaviaSettingsFile>, SettingsFileProblem> {
    Ok(Arc::new(NaviaSettingsFile { file: SettingsFile::read(Path::new(&path))? }))
}

/// the name offered for a new file, with today's date.
#[uniffi::export]
pub fn settings_file_name() -> String {
    transfer::file_name(now_ms())
}

/// where the app keeps its own files: the folder that holds every account's.
pub(crate) fn settings_folder(data_dir: Option<&str>) -> Option<PathBuf> {
    match data_dir {
        Some(dir) => Some(PathBuf::from(dir)),
        None => directories::ProjectDirs::from("", "", "Navia").map(|d| d.data_dir().to_path_buf()),
    }
}

/// whether an import waits for this start.
#[uniffi::export]
pub fn settings_import_waiting(data_dir: Option<String>) -> bool {
    settings_folder(data_dir.as_deref()).is_some_and(|folder| transfer::import_waiting(&folder))
}

/// at start, before any setting is read: what a waiting import writes to the defaults, as JSON text by key. a `null`
/// removes the key. `None` without one.
#[uniffi::export]
pub fn staged_settings(data_dir: Option<String>, store: String) -> Option<HashMap<String, String>> {
    let folder = settings_folder(data_dir.as_deref())?;
    let store = serde_json::from_str(&store).unwrap_or_default();
    let writes = transfer::staged_settings(&folder, Platform::Mac, &store)?;
    Some(writes.into_iter().map(|(name, value)| (name, value.to_string())).collect())
}

/// the defaults hold them now. the account's library takes the rest as it opens.
#[uniffi::export]
pub fn staged_settings_done(data_dir: Option<String>) -> Result<(), NaviaError> {
    if let Some(folder) = settings_folder(data_dir.as_deref()) {
        transfer::staged_settings_done(&folder)?;
    }
    Ok(())
}

/// defaults keys nobody decided on yet: neither in the settings file nor named as left out of it.
#[uniffi::export]
pub fn unclassified_settings(names: Vec<String>) -> Vec<String> {
    transfer::registry::unclassified_mac(names.iter().map(String::as_str))
}

impl NaviaCore {
    fn learn_account_id(&self) {
        if !self.test_run {
            self.rt.block_on(navia_core::accounts::learn(&self.client, &self.db));
        }
    }

    fn with_app<T>(&self, store: &str, version: &str, run: impl FnOnce(&App) -> navia_core::Result<T>) -> Result<T, NaviaError> {
        let folder = self.settings_folder.as_deref().ok_or_else(|| NaviaError::Failed { message: "no per-user data directory".into() })?;
        let store: Value = serde_json::from_str(store).map_err(|e| NaviaError::Failed { message: format!("settings: {e}") })?;
        Ok(run(&App { platform: Platform::Mac, version, package: "", store: &store, folder, account: &self.account_key, server: self.client.base_url(), username: self.client.credentials().username() })?)
    }
}

#[uniffi::export]
impl NaviaCore {
    /// false until the library and its playlists were read once: an import drops what belongs to songs not here.
    pub fn can_import_settings(&self) -> bool {
        transfer::can_import(&self.db)
    }

    /// call off the main thread: it may log in once, for the account's id.
    pub fn export_settings(&self, path: String, store: String, version: String) -> Result<(), NaviaError> {
        self.learn_account_id();
        self.with_app(&store, &version, |app| transfer::export_to(Path::new(&path), &self.db, app, now_ms()))
    }

    /// whether the file is this account's own. any other brings its settings only. call off the main thread, as
    /// [`Self::export_settings`].
    pub fn owns_settings_file(&self, file: Arc<NaviaSettingsFile>) -> bool {
        self.learn_account_id();
        file.file.is_of(self.client.credentials().username(), &self.db).unwrap_or(false)
    }

    /// backs up the settings here and keeps the file for the next start.
    pub fn stage_settings_import(&self, file: Arc<NaviaSettingsFile>, store: String, version: String) -> Result<(), NaviaError> {
        self.with_app(&store, &version, |app| transfer::stage(&file.file, &self.db, app, now_ms()))
    }

    /// the import this library finished as it opened, once.
    pub fn take_imported_settings(&self) -> Option<SettingsImported> {
        self.imported.lock().unwrap().take().map(|done| SettingsImported { complete: done.complete, two_way: done.two_way })
    }
}
