
use std::sync::{Arc, OnceLock};

pub const MAIN_WINDOW: &str = "main";
pub const MINI_PLAYER: &str = "mini-player";

pub fn window_icon() -> Option<Arc<image::RgbaImage>> {
    static ICON: OnceLock<Option<Arc<image::RgbaImage>>> = OnceLock::new();
    ICON.get_or_init(|| image::load_from_memory(include_bytes!("../assets/app-icon-128.png")).ok().map(|i| Arc::new(i.to_rgba8()))).clone()
}

#[cfg(target_os = "linux")]
fn session_file() -> Option<std::path::PathBuf> {
    crate::persist::config_dir().map(|d| d.join("window-session"))
}

pub fn start_session() {
    #[cfg(target_os = "linux")]
    {
        let saved = session_file().and_then(|f| std::fs::read_to_string(f).ok()).map(|s| s.trim().to_string()).filter(|s| !s.is_empty());
        gpui_linux::wayland_desktop::set_session_id(saved);
    }
}

pub fn keep_session(cx: &mut gpui::App) {
    #[cfg(target_os = "linux")]
    cx.spawn(async move |cx| {
        const STEP: std::time::Duration = std::time::Duration::from_millis(500);
        // the answer comes with the first window's first configure, give up on compositors that never send one.
        for _ in 0..20 {
            cx.background_executor().timer(STEP).await;
            let Some(id) = gpui_linux::wayland_desktop::session_id() else { continue };
            let Some(file) = session_file() else { return };
            if std::fs::read_to_string(&file).ok().as_deref().map(str::trim) != Some(id.as_str()) {
                if let Some(dir) = file.parent() {
                    let _ = std::fs::create_dir_all(dir);
                }
                let _ = std::fs::write(&file, &id);
            }
            return;
        }
    })
    .detach();
    #[cfg(not(target_os = "linux"))]
    let _ = cx;
}

pub fn take_over_activation(token: Option<String>) {
    #[cfg(target_os = "linux")]
    if let Some(token) = token {
        gpui_linux::wayland_desktop::set_activation_token(token);
    }
    #[cfg(not(target_os = "linux"))]
    let _ = token;
}
