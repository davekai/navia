//! a modest priority for the thread that feeds the sound server, asked of rtkit or, in a
//! sandbox, the Realtime portal. a nice level, not realtime, so it can't starve the desktop.

use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

/// PipeWire's default nice level for its own threads.
pub const FEED_NICE: i32 = -11;

/// the request runs on its own thread, so the stream never waits for it.
const REQUEST_TIMEOUT: Duration = Duration::from_secs(2);

static LOGGED_RAISED: AtomicBool = AtomicBool::new(false);
static LOGGED_REFUSED: AtomicBool = AtomicBool::new(false);

/// asks for [`FEED_NICE`] on the calling thread and returns at once. a refusal leaves it as it was.
pub fn raise_current_thread() {
    let pid = u64::from(std::process::id());
    let tid = unsafe { libc::gettid() } as u64;
    let _ = std::thread::Builder::new().name("navia-priority".into()).spawn(move || match request(pid, tid) {
        Ok(via) => {
            if !LOGGED_RAISED.swap(true, Ordering::AcqRel) {
                tracing::info!(target: crate::audio::HEALTH_LOG, "audio: output thread at nice {FEED_NICE} through {via}");
            }
        }
        Err(e) => {
            if !LOGGED_REFUSED.swap(true, Ordering::AcqRel) {
                tracing::info!(target: crate::audio::HEALTH_LOG, "audio: output thread stays at normal priority ({e})");
            }
        }
    });
}

fn request(pid: u64, tid: u64) -> zbus::Result<&'static str> {
    use zbus::blocking::connection::Builder;
    let args = &(pid, tid, FEED_NICE);
    // inside Flatpak rtkit can't map the sandbox's thread ids, the portal does.
    if std::path::Path::new("/.flatpak-info").exists() {
        let bus = Builder::session()?.method_timeout(REQUEST_TIMEOUT).build()?;
        bus.call_method(Some("org.freedesktop.portal.Desktop"), "/org/freedesktop/portal/desktop", Some("org.freedesktop.portal.Realtime"), "MakeThreadHighPriorityWithPID", args)?;
        Ok("the Realtime portal")
    } else {
        let bus = Builder::system()?.method_timeout(REQUEST_TIMEOUT).build()?;
        bus.call_method(Some("org.freedesktop.RealtimeKit1"), "/org/freedesktop/RealtimeKit1", Some("org.freedesktop.RealtimeKit1"), "MakeThreadHighPriorityWithPID", args)?;
        Ok("rtkit")
    }
}
