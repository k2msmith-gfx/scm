//! **Files changed on disk while they are open.** Every file a buffer visits
//! is watched (`editorpane::set_buffer_path` adds it, and the last buffer
//! to let it go removes it): a thread stats each once a second, and when
//! one's size or time has moved it queues the path and wakes the host
//! (`crate::wake`). The host's wake runs `*wake-hooks*`, where the shell
//! takes the queue (`%watch-take`) and decides — a buffer with no unsaved
//! edits is reloaded, one with edits is left alone and told of.
//!
//! Polled rather than notified (FSEvents, inotify): a second's lag is no
//! cost for this, it needs no dependency, and it sees a file replaced by a
//! rename — what most editors and formatters do on save — as plainly as one
//! written in place.

use std::sync::{Mutex, Once};
use std::time::{Duration, SystemTime};

/// A file as it last was: its size and modification time, or None when it
/// could not be read (not there yet, or gone).
type Stamp = Option<(u64, SystemTime)>;

static WATCHED: Mutex<Vec<(String, Stamp)>> = Mutex::new(Vec::new());
static CHANGED: Mutex<Vec<String>> = Mutex::new(Vec::new());
static THREAD: Once = Once::new();

const EVERY: Duration = Duration::from_secs(1);

fn stamp(path: &str) -> Stamp {
    let md = std::fs::metadata(path).ok()?;
    Some((md.len(), md.modified().ok()?))
}

/// Watch PATH from how it is now. Again for a path already watched starts
/// it over from now.
pub fn watch(path: &str) {
    let now = stamp(path);
    {
        let mut w = WATCHED.lock().unwrap();
        match w.iter_mut().find(|(p, _)| p == path) {
            Some(entry) => entry.1 = now,
            None => w.push((path.to_string(), now)),
        }
    }
    THREAD.call_once(|| {
        let _ = std::thread::Builder::new().name("edit-watch".into()).spawn(|| loop {
            std::thread::sleep(EVERY);
            if scan() {
                crate::wake::wake();
            }
        });
    });
}

/// Stop watching PATH, and forget a change to it not yet taken.
pub fn unwatch(path: &str) {
    WATCHED.lock().unwrap().retain(|(p, _)| p != path);
    CHANGED.lock().unwrap().retain(|p| p != path);
}

/// Stat every watched file once; queue those that moved. True when any did.
pub(crate) fn scan() -> bool {
    let paths: Vec<(String, Stamp)> = WATCHED.lock().unwrap().clone();
    let moved: Vec<(String, Stamp)> = paths
        .into_iter()
        .filter_map(|(p, was)| {
            let now = stamp(&p);
            (now != was).then_some((p, now))
        })
        .collect();
    if moved.is_empty() {
        return false;
    }
    let mut w = WATCHED.lock().unwrap();
    let mut changed = CHANGED.lock().unwrap();
    for (p, now) in moved {
        // Unwatched while it was being looked at: not ours to report.
        if let Some(entry) = w.iter_mut().find(|(q, _)| *q == p) {
            entry.1 = now;
            if !changed.contains(&p) {
                changed.push(p);
            }
        }
    }
    true
}

/// The watched files that changed since they were last taken and that
/// `mine` claims, oldest first; the rest stay queued. (The panes are the UI
/// thread's, so a host claims what its own buffers visit — and in the test
/// runner, where every test thread is a host, none takes another's.)
pub fn take(mine: impl Fn(&str) -> bool) -> Vec<String> {
    let mut changed = CHANGED.lock().unwrap();
    let (taken, rest) = std::mem::take(&mut *changed).into_iter().partition(|p| mine(p));
    *changed = rest;
    taken
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_watched_file_that_changes_is_queued_once() {
        let dir = std::env::temp_dir().join(format!("edit-watch-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("a.txt");
        std::fs::write(&file, "one\n").unwrap();
        let path = file.to_string_lossy().to_string();
        watch(&path);
        // (The watch thread may scan between these too: it queues, never takes.)
        scan();
        assert!(!take(|_| true).contains(&path), "unchanged is not a change");
        std::fs::write(&file, "one\ntwo\n").unwrap();
        scan();
        assert!(take(|_| true).contains(&path));
        assert!(!take(|_| true).contains(&path), "taken once");
        unwatch(&path);
        std::fs::write(&file, "three\n").unwrap();
        scan();
        assert!(!take(|_| true).contains(&path), "unwatched is not reported");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
