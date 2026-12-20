//! Returns memory to the system: freed heap pages, and decoded images while the window
//! can't be seen.

use std::sync::Arc;

use gpui::{Context, RenderImage, Window};

use crate::shell::Shell;

/// Hands freed heap memory back to the system, off the UI thread. `NAVIA_NO_MEM_TUNING=1` skips it.
/// Uses `malloc_trim` on Linux and `HeapCompact` on Windows, where `trim_working_set` also
/// empties the working set that Task Manager reports.
pub fn return_free_memory(trim_working_set: bool) {
    if std::env::var_os("NAVIA_NO_MEM_TUNING").is_some() {
        return;
    }
    let _ = std::thread::Builder::new().name("navia-trim".into()).spawn(move || imp::trim(trim_working_set));
}

#[cfg(all(target_os = "linux", target_env = "gnu"))]
mod imp {
    unsafe extern "C" {
        fn malloc_trim(pad: usize) -> i32;
        fn madvise(addr: *mut std::ffi::c_void, len: usize, advice: i32) -> i32;
    }
    const MADV_PAGEOUT: i32 = 21;

    pub fn trim(working_set: bool) {
        unsafe { malloc_trim(0) };
        if working_set {
            let paged = page_out();
            if std::env::var_os("NAVIA_MEMORY_LOG").is_some() {
                eprintln!("navia: hidden, asked to page out {} MB", paged / (1024 * 1024));
            }
        }
    }

    fn page_out() -> usize {
        let Ok(maps) = std::fs::read_to_string("/proc/self/maps") else { return 0 };
        maps.lines().filter_map(private_anonymous).map(|(start, end)| {
            let len = end - start;
            if unsafe { madvise(start as *mut std::ffi::c_void, len, MADV_PAGEOUT) } == 0 { len } else { 0 }
        }).sum()
    }

    pub(super) fn private_anonymous(line: &str) -> Option<(usize, usize)> {
        let mut fields = line.split_whitespace();
        let (range, perms) = (fields.next()?, fields.next()?);
        let inode = fields.nth(2)?;
        let path = fields.next().unwrap_or("");
        let perms = perms.as_bytes();
        let private = perms.get(3) == Some(&b'p');
        let used = perms.first() == Some(&b'r') || perms.get(1) == Some(&b'w');
        let anonymous = inode == "0" && (path.is_empty() || path == "[heap]" || path.starts_with("[anon:"));
        if !(private && used && anonymous) {
            return None;
        }
        let (start, end) = range.split_once('-')?;
        Some((usize::from_str_radix(start, 16).ok()?, usize::from_str_radix(end, 16).ok()?))
    }
}

#[cfg(target_os = "windows")]
mod imp {
    use windows_sys::Win32::System::Memory::{GetProcessHeap, HeapCompact};
    use windows_sys::Win32::System::ProcessStatus::K32EmptyWorkingSet;
    use windows_sys::Win32::System::Threading::GetCurrentProcess;

    pub fn trim(working_set: bool) {
        unsafe {
            HeapCompact(GetProcessHeap(), 0);
            if working_set {
                K32EmptyWorkingSet(GetCurrentProcess());
            }
        }
    }
}

#[cfg(not(any(all(target_os = "linux", target_env = "gnu"), target_os = "windows")))]
mod imp {
    pub fn trim(_working_set: bool) {}
}

impl Shell {
    /// Drops every decoded image that's rebuilt on demand once the window is minimized, hidden or
    /// closed to the tray, and returns the memory. Playback and library state are untouched.
    /// Each cache drops its record of requests too. Otherwise an image released while its request
    /// stays on record would never be drawn again.
    pub fn release_hidden_memory(&mut self, window: Option<&mut Window>, cx: &mut Context<Self>) {
        let images = self.take_images(cx);
        self.motion.release(self.frame, cx);
        self.song_filters.release();
        self.album_filters.release();
        if let Some(library) = self.library.clone() {
            cx.background_executor().spawn(async move { library.release_hidden() }).detach();
        }
        let bytes: usize = images.iter().map(|image| image_bytes(image)).sum();
        if let Some(window) = window {
            for image in images {
                let _ = window.drop_image(image);
            }
            window.release_render_targets();
        } else {
            drop(images);
        }
        if std::env::var_os("NAVIA_MEMORY_LOG").is_some() || cfg!(target_os = "windows") {
            eprintln!("navia: hidden, released {} MB of images", bytes / (1024 * 1024));
        }
        return_free_memory(true);
        cx.notify();
    }

    /// hands images over to be freed. the atlas keeps one until it's told, so each has to come here when it's replaced.
    pub fn retire_images(&mut self, images: impl IntoIterator<Item = Arc<RenderImage>>) {
        let frame = self.frame;
        self.retired_images.extend(images.into_iter().map(|image| (frame, image)));
    }

    /// frees the retired images that a frame still on screen can't use.
    pub fn drop_retired_images(&mut self, window: &mut Window) {
        let frame = self.frame;
        self.retired_images.retain(|(retired, image)| {
            let kept = retired + 2 >= frame;
            if !kept {
                let _ = window.drop_image(image.clone());
            }
            kept
        });
    }

    /// every decoded image, taken out of where it was kept. each is asked for again when it's next drawn.
    pub fn take_images(&mut self, cx: &mut Context<Self>) -> Vec<Arc<RenderImage>> {
        let mut images: Vec<Arc<RenderImage>> = self.thumbs.release_images();
        images.extend(self.hero_bakes.release());
        if let Some((_, bake)) = self.dock_bake.take() {
            images.push(bake.background.clone());
            images.push(bake.art_stack.clone());
        }
        self.dock_requested = None;
        if let Some((_, _, _, image)) = self.expanded_bg.take() {
            images.push(image);
        }
        images.extend(self.expanded_bg_before.take().map(|(_, image)| image));
        self.expanded_requested = None;
        images.extend(self.release_lyrics());
        if let Some(glow) = self.bar_glow.clone() {
            images.extend(glow.update(cx, |glow, _| glow.release()));
        }
        images.extend(self.release_moving_covers(cx));
        images.extend(self.duet_light.release());
        images.extend(self.retired_images.drain(..).map(|(_, image)| image));
        images
    }
}

#[cfg(all(test, target_os = "linux", target_env = "gnu"))]
mod tests {
    use super::imp::private_anonymous;

    #[test]
    fn only_private_anonymous_memory_is_paged_out() {
        assert_eq!(private_anonymous("55d0c0000000-55d0c0021000 rw-p 00000000 00:00 0                          [heap]"), Some((0x55d0c0000000, 0x55d0c0021000)));
        assert_eq!(private_anonymous("7f0000000000-7f0000100000 rw-p 00000000 00:00 0 "), Some((0x7f0000000000, 0x7f0000100000)));
        assert_eq!(private_anonymous("7ffc0000-7ffd0000 rw-p 00000000 00:00 0                          [stack]"), None);
        assert_eq!(private_anonymous("7ffd1000-7ffd3000 r--p 00000000 00:00 0                          [vvar]"), None);
        assert_eq!(private_anonymous("7f1000000000-7f1000200000 rw-s 00000000 00:05 1234                /dev/nvidia0"), None);
        assert_eq!(private_anonymous("7f2000000000-7f2000200000 rw-p 00000000 00:05 1234                /dev/dri/renderD128"), None);
        assert_eq!(private_anonymous("7f3000000000-7f3000200000 rw-s 00000000 00:01 77                  /memfd:wayland-shm (deleted)"), None);
        assert_eq!(private_anonymous("7f4000000000-7f4000200000 r-xp 00000000 103:02 999               /usr/lib/libc.so.6"), None);
        assert_eq!(private_anonymous("7f5000000000-7f5000001000 ---p 00000000 00:00 0 "), None);
    }
}

pub fn image_bytes(image: &RenderImage) -> usize {
    (0..image.frame_count()).map(|frame| image.as_bytes(frame).map_or(0, <[u8]>::len)).sum()
}
