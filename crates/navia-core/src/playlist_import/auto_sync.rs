//! the pieces every sync shares: one sync of a playlist at a time, whatever started it, and a
//! settle so a burst of edits or pushes syncs once. what starts syncs is in [`super::live`].

use std::collections::HashMap;
use std::future::Future;
use std::sync::{Arc, LazyLock, Mutex};
use std::time::Duration;

use crate::library::Library;

/// how long after the last edit the changes are sent.
pub const EDIT_SETTLE: Duration = Duration::from_secs(4);

#[derive(Default)]
struct State {
    /// bumped by each edit, a wait that sees a newer one leaves the sync to it.
    edits: HashMap<String, u64>,
    locks: HashMap<String, Arc<tokio::sync::Mutex<()>>>,
}

static STATE: LazyLock<Mutex<State>> = LazyLock::new(Default::default);

/// whether the playlist syncs both ways.
pub fn two_way(db: &Library, playlist_id: &str) -> bool {
    super::two_way::pair_state(db, playlist_id).is_some_and(|p| p.two_way)
}

/// runs `work` once no other sync of this playlist is running.
pub(crate) async fn exclusive<T>(playlist_id: &str, work: impl Future<Output = T>) -> T {
    let lock = STATE.lock().unwrap().locks.entry(playlist_id.to_string()).or_default().clone();
    let _held = lock.lock().await;
    work.await
}

/// an edit in Navia: waits [`EDIT_SETTLE`], then says whether this edit is still the latest, so
/// only the last of a burst syncs.
pub async fn settle_after_edit(playlist_id: &str) -> bool {
    settle(playlist_id, EDIT_SETTLE).await
}

/// waits `wait`, then says whether no later call for `key` came meanwhile.
pub(crate) async fn settle(key: &str, wait: Duration) -> bool {
    let mine = {
        let mut s = STATE.lock().unwrap();
        let n = s.edits.entry(key.to_string()).or_default();
        *n += 1;
        *n
    };
    tokio::time::sleep(wait).await;
    STATE.lock().unwrap().edits.get(key) == Some(&mine)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn only_the_last_edit_of_a_burst_syncs() {
        let id = "auto-burst";
        let (a, b) = tokio::join!(settle(id, Duration::from_millis(40)), async {
            tokio::time::sleep(Duration::from_millis(10)).await;
            settle(id, Duration::from_millis(40)).await
        });
        assert!(!a);
        assert!(b);
    }

    #[tokio::test]
    async fn syncs_of_one_playlist_never_overlap() {
        let id = "auto-lock";
        let running = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let run = |r: Arc<std::sync::atomic::AtomicUsize>| async move {
            exclusive(id, async {
                assert_eq!(r.fetch_add(1, std::sync::atomic::Ordering::SeqCst), 0);
                tokio::time::sleep(Duration::from_millis(10)).await;
                r.fetch_sub(1, std::sync::atomic::Ordering::SeqCst);
            })
            .await
        };
        tokio::join!(run(running.clone()), run(running.clone()));
    }
}
