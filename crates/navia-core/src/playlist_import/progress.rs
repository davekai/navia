//! how far a running sync of Liked Songs or a playlist has come, for the apps to show while it runs.

use std::sync::Mutex;

use super::Progress;

static RUNNING: Mutex<Vec<(String, Count)>> = Mutex::new(Vec::new());

/// songs matched of the songs to match. `of` is 0 until the source has been read.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Count {
    pub done: usize,
    pub of: usize,
}

/// a sync under way for `key` (a playlist id, or [`super::liked_sync::LOCK`]), until dropped.
pub struct Running {
    key: String,
}

impl Running {
    /// a second sync of the same key while one runs leaves it to the first.
    pub fn start(key: &str) -> Option<Running> {
        let mut all = RUNNING.lock().unwrap();
        if all.iter().any(|(k, _)| k == key) {
            return None;
        }
        all.push((key.to_string(), Count::default()));
        Some(Running { key: key.to_string() })
    }

    pub fn key(&self) -> &str {
        &self.key
    }

    pub fn heard(&self, p: &Progress) {
        if let Progress::Settled { done, of } = *p {
            set(&self.key, Count { done, of });
        }
    }
}

/// Never over the total, and never back for the same total, since a second matching pass reports songs again.
pub(crate) fn set(key: &str, count: Count) {
    if let Some((_, c)) = RUNNING.lock().unwrap().iter_mut().find(|(k, _)| k == key) {
        let done = if count.of == c.of { count.done.max(c.done) } else { count.done };
        *c = Count { done: done.min(count.of), of: count.of };
    }
}

impl Drop for Running {
    fn drop(&mut self) {
        RUNNING.lock().unwrap().retain(|(k, _)| *k != self.key);
    }
}

pub fn of(key: &str) -> Option<Count> {
    RUNNING.lock().unwrap().iter().find(|(k, _)| k == key).map(|(_, c)| *c)
}

/// a sync heard by a `Running` too, when there is one.
pub(crate) fn heard_by<'a>(running: Option<&'a Running>, mut on: impl FnMut(Progress) + 'a) -> impl FnMut(Progress) + 'a {
    move |p| {
        if let Some(r) = running {
            r.heard(&p);
        }
        on(p)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_sync_shows_until_it_ends() {
        let key = "progress-test";
        let running = Running::start(key).unwrap();
        assert_eq!(of(key), Some(Count::default()));
        assert!(Running::start(key).is_none());
        running.heard(&Progress::Settled { done: 3, of: 9 });
        assert_eq!(of(key), Some(Count { done: 3, of: 9 }));
        running.heard(&Progress::Settled { done: 2, of: 9 });
        assert_eq!(of(key), Some(Count { done: 3, of: 9 }));
        running.heard(&Progress::Settled { done: 12, of: 9 });
        assert_eq!(of(key), Some(Count { done: 9, of: 9 }));
        drop(running);
        assert_eq!(of(key), None);
    }
}
