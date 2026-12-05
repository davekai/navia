//! The version and updates. Windows updates through Velopack from the feed set at build time with
//! `NAVIA_UPDATE_FEED`; without one, a check reports that updates aren't set up. Linux packages
//! update Navia, so a check there only looks for a newer GitHub release and links to it.

use crate::i18n::{tr, trf};

/// The version shown in Settings. A test build shows "0.1.0+543 (f6e8534)", the installer
/// version and commit. A release shows "0.1.0". See build.rs and tools/version.sh.
pub fn version_label() -> String {
    let version = env!("CARGO_PKG_VERSION");
    match (env!("NAVIA_COMMIT"), env!("NAVIA_BUILD")) {
        ("", _) => version.to_string(),
        (commit, "") => format!("{version} ({commit})"),
        (commit, build) => format!("{version}+{build} ({commit})"),
    }
}

/// The update feed this build was made with, if any.
pub fn feed() -> Option<&'static str> {
    option_env!("NAVIA_UPDATE_FEED").filter(|feed| !feed.is_empty())
}

#[derive(Clone, Debug, PartialEq)]
pub enum UpdateStatus {
    Idle,
    Checking,
    UpToDate,
    /// A newer GitHub release, opened in the browser.
    Available { version: String, url: String },
    Ready { version: String },
    NotConfigured,
    /// Not installed by the installer, such as a folder copy or a development build.
    NotInstalled,
    Failed(String),
}

impl UpdateStatus {
    /// The line under "Version", if the status has one.
    pub fn note(&self) -> Option<String> {
        match self {
            UpdateStatus::Idle => None,
            UpdateStatus::Checking => Some(tr("Checking…").to_string()),
            UpdateStatus::UpToDate => Some(tr("Navia is up to date").to_string()),
            UpdateStatus::Available { version, .. } => Some(trf("Navia {version} is available", &[("version", version)])),
            UpdateStatus::Ready { .. } => Some(tr("A new version is ready.").to_string()),
            UpdateStatus::NotConfigured => Some(tr("Updates aren't set up for this build").to_string()),
            UpdateStatus::NotInstalled => Some(tr("Only an installed Navia can update itself.").to_string()),
            UpdateStatus::Failed(error) => Some(error.clone()),
        }
    }

    pub fn newer(&self) -> Option<&str> {
        match self {
            UpdateStatus::Available { version, .. } | UpdateStatus::Ready { version } => Some(version),
            _ => None,
        }
    }

    pub fn release_page(&self) -> Option<String> {
        match self {
            UpdateStatus::Available { url, .. } => Some(url.clone()),
            UpdateStatus::Ready { version } => Some(navia_core::updates::release_page(version)),
            _ => None,
        }
    }
}

#[derive(Default)]
pub struct UpdateNotice {
    pub later: Option<String>,
    pub open: bool,
    pub asked: bool,
}

pub fn check_and_download() -> UpdateStatus {
    if cfg!(target_os = "windows") {
        let Some(feed) = feed() else { return UpdateStatus::NotConfigured };
        return imp::check_and_download(feed);
    }
    match feed() {
        Some(feed) if imp::updates_itself() => imp::check_and_download(feed),
        _ => release_check(),
    }
}

fn release_check() -> UpdateStatus {
    use navia_core::updates::{ReleaseCheck, check_latest_release};
    match check_latest_release(env!("CARGO_PKG_VERSION")) {
        Ok(ReleaseCheck::UpToDate) => UpdateStatus::UpToDate,
        Ok(ReleaseCheck::Available { version, url, .. }) => UpdateStatus::Available { version, url },
        Err(error) => {
            eprintln!("navia: update check failed: {error}");
            UpdateStatus::Failed(tr("Couldn't check for updates").to_string())
        }
    }
}

pub fn start_updater() -> Result<bool, String> {
    let Some(feed) = feed() else { return Ok(false) };
    imp::start_updater(feed).map(|()| true)
}

#[cfg(any(target_os = "windows", target_os = "linux"))]
mod imp {
    use super::UpdateStatus;
    use velopack::{UpdateCheck, UpdateManager, sources::HttpSource};

    fn manager(feed: &str) -> Result<UpdateManager, velopack::Error> {
        UpdateManager::new(HttpSource::new(feed), None, locator())
    }

    pub fn check_and_download(feed: &str) -> UpdateStatus {
        let manager = match manager(feed) {
            Ok(manager) => manager,
            Err(velopack::Error::NotInstalled(_)) => return UpdateStatus::NotInstalled,
            Err(error) => return UpdateStatus::Failed(error.to_string()),
        };
        match manager.check_for_updates() {
            Ok(UpdateCheck::UpdateAvailable(update)) => match manager.download_updates(&update, None) {
                Ok(()) => UpdateStatus::Ready { version: update.TargetFullRelease.Version.clone() },
                Err(error) => UpdateStatus::Failed(error.to_string()),
            },
            Ok(_) => UpdateStatus::UpToDate,
            Err(error) => UpdateStatus::Failed(error.to_string()),
        }
    }

    pub fn start_updater(feed: &str) -> Result<(), String> {
        let manager = manager(feed).map_err(|error| error.to_string())?;
        let Some(pending) = manager.get_update_pending_restart() else {
            return Err(crate::i18n::tr("No downloaded update was found.").to_string());
        };
        manager.wait_exit_then_apply_updates(&pending, false, true, Vec::<String>::new()).map_err(|error| error.to_string())
    }

    #[cfg(target_os = "windows")]
    pub fn locator() -> Option<velopack::locator::VelopackLocatorConfig> {
        None
    }

    #[cfg(target_os = "linux")]
    pub fn locator() -> Option<velopack::locator::VelopackLocatorConfig> {
        use velopack::locator::{LocationContext, VelopackLocatorConfig, auto_locate_app_manifest};
        static LOCATOR: std::sync::OnceLock<Option<VelopackLocatorConfig>> = std::sync::OnceLock::new();
        LOCATOR
            .get_or_init(|| {
                std::env::var_os("APPIMAGE")?;
                let found = auto_locate_app_manifest(LocationContext::FromCurrentExe).ok()?;
                let appimage = found.get_appimage_path();
                if !writable(appimage.parent()?) {
                    return None;
                }
                let bin = found.get_current_bin_dir();
                Some(VelopackLocatorConfig {
                    RootAppDir: appimage,
                    UpdateExePath: found.get_update_path(),
                    PackagesDir: directories::ProjectDirs::from("", "", "navia")?.cache_dir().join("updates"),
                    ManifestPath: bin.join("sq.version"),
                    CurrentBinaryDir: bin,
                    IsPortable: true,
                })
            })
            .clone()
    }

    #[cfg(target_os = "linux")]
    fn writable(dir: &std::path::Path) -> bool {
        use std::os::unix::ffi::OsStrExt;
        let Ok(path) = std::ffi::CString::new(dir.as_os_str().as_bytes()) else { return false };
        // SAFETY: a valid C string, access only reads it.
        unsafe { libc::access(path.as_ptr(), libc::W_OK) == 0 }
    }

    #[cfg(target_os = "linux")]
    pub fn updates_itself() -> bool {
        locator().is_some()
    }

    #[cfg(target_os = "windows")]
    pub fn updates_itself() -> bool {
        true
    }

    pub fn run_hooks() {
        let mut app = velopack::VelopackApp::build()
            .set_auto_apply_on_startup(false);
        #[cfg(target_os = "windows")]
        {
            app = app.on_before_uninstall_fast_callback(|_| {
                let _ = crate::autostart::set(crate::autostart::OpenAtLogin::Off);
            });
        }
        #[cfg(target_os = "linux")]
        {
            let Some(locator) = locator() else { return };
            app = app.set_locator(locator);
        }
        app.run();
    }
}

#[cfg(not(any(target_os = "windows", target_os = "linux")))]
mod imp {
    use super::UpdateStatus;

    pub fn check_and_download(_feed: &str) -> UpdateStatus {
        UpdateStatus::NotConfigured
    }

    pub fn start_updater(_feed: &str) -> Result<(), String> {
        Ok(())
    }

    pub fn updates_itself() -> bool {
        false
    }

    pub fn run_hooks() {}
}

pub fn run_installer_hooks() {
    if cfg!(target_os = "windows") || feed().is_some() {
        imp::run_hooks();
    }
}

impl crate::shell::Shell {
    /// Checks at launch and then every `UPDATE_CHECK_INTERVAL` while the setting is on.
    pub fn start_update_checks(&mut self, cx: &mut gpui::Context<Self>) {
        use navia_core::updates::{UPDATE_CHECK_INTERVAL, automatic_check_allowed};
        if cfg!(target_os = "windows") {
            if feed().is_none() {
                return;
            }
            if self.prefs.check_updates {
                self.check_for_updates(cx);
            }
        } else if automatic_check_allowed(self.sample_mode || crate::core_library::read_only_run()) {
            self.automatic_update_check(cx);
        } else {
            return;
        }
        cx.spawn(async move |this, cx| loop {
            cx.background_executor().timer(UPDATE_CHECK_INTERVAL).await;
            if this.update(cx, |this, cx| this.automatic_update_check(cx)).is_err() {
                return;
            }
        })
        .detach();
    }

    /// Skipped while a downloaded update waits for a restart.
    fn automatic_update_check(&mut self, cx: &mut gpui::Context<Self>) {
        if self.prefs.check_updates && !matches!(self.update_status, UpdateStatus::Checking | UpdateStatus::Ready { .. }) {
            self.run_update_check(true, cx);
        }
    }

    /// The Settings button. Checks off the UI thread, opens a newer release's page, or restarts
    /// into a downloaded version.
    pub fn check_for_updates(&mut self, cx: &mut gpui::Context<Self>) {
        match &self.update_status {
            UpdateStatus::Checking => return,
            UpdateStatus::Available { .. } | UpdateStatus::Ready { .. } => {
                self.run_update_action(cx);
                return;
            }
            _ => {}
        }
        if cfg!(target_os = "windows") && feed().is_none() {
            self.update_status = UpdateStatus::NotConfigured;
            cx.notify();
            return;
        }
        self.run_update_check(false, cx);
    }

    /// An automatic check stays quiet unless it finds a newer version than the one shown.
    fn run_update_check(&mut self, automatic: bool, cx: &mut gpui::Context<Self>) {
        if !automatic {
            self.update_status = UpdateStatus::Checking;
            cx.notify();
        }
        let task = cx.background_executor().spawn(async { check_and_download() });
        cx.spawn(async move |this, cx| {
            let status = task.await;
            let _ = this.update(cx, |this, cx| {
                let found = status.newer().is_some();
                if !automatic || (found && this.update_status != status && this.update_status != UpdateStatus::Checking) {
                    this.update_status = status;
                }
                if !automatic && this.update_notice.asked {
                    this.update_notice.asked = false;
                    this.answer_menu_check(cx);
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub fn run_update_action(&mut self, cx: &mut gpui::Context<Self>) {
        self.update_notice.open = false;
        match &self.update_status {
            UpdateStatus::Available { url, .. } => cx.open_url(url),
            UpdateStatus::Ready { .. } => match start_updater() {
                Ok(true) => cx.quit(),
                Ok(false) => {}
                Err(error) => self.update_status = UpdateStatus::Failed(error),
            },
            _ => {}
        }
        cx.notify();
    }

    pub fn check_for_updates_from_menu(&mut self, cx: &mut gpui::Context<Self>) {
        if self.update_status.newer().is_some() {
            self.open_update_notice(cx);
            return;
        }
        self.update_notice.asked = true;
        self.check_for_updates(cx);
        if !matches!(self.update_status, UpdateStatus::Checking) {
            self.update_notice.asked = false;
            self.answer_menu_check(cx);
        }
    }

    fn answer_menu_check(&mut self, cx: &mut gpui::Context<Self>) {
        if self.update_status.newer().is_some() {
            self.open_update_notice(cx);
        } else if let Some(note) = self.update_status.note() {
            self.show_toast(note, cx);
        }
    }

    pub fn open_update_notice(&mut self, cx: &mut gpui::Context<Self>) {
        if self.update_status.newer().is_none() {
            return;
        }
        self.expanded = false;
        self.menu = None;
        self.update_notice.later = None;
        self.update_notice.open = true;
        cx.notify();
    }

    pub fn close_update_notice(&mut self, cx: &mut gpui::Context<Self>) -> bool {
        let open = std::mem::take(&mut self.update_notice.open);
        if open {
            cx.notify();
        }
        open
    }

    pub fn put_off_update(&mut self, cx: &mut gpui::Context<Self>) {
        self.update_notice.later = self.update_status.newer().map(str::to_string);
        self.update_notice.open = false;
        cx.notify();
    }

    pub fn update_pill_shown(&self) -> bool {
        self.update_status.newer().is_some_and(|version| self.update_notice.later.as_deref() != Some(version))
    }

    pub fn open_release_page(&mut self, cx: &mut gpui::Context<Self>) {
        if let Some(url) = self.update_status.release_page() {
            cx.open_url(&url);
        }
    }

    pub fn set_check_updates(&mut self, on: bool, cx: &mut gpui::Context<Self>) {
        self.prefs.check_updates = on;
        self.prefs.save();
        cx.notify();
    }
}
