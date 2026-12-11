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
//!
//! **The file tree's marks** ride the same thread. The tree tells it the
//! files it lists (`tree_show`); one that moves from how the editor last
//! had it — when a buffer last visited, saved or reloaded it (`tree_seen`),
//! else when the tree first listed it — is STALE, and the tree draws it in the
//! theme's warning ink until it is opened (Kevin, 2026-12-10).

use std::collections::{HashMap, HashSet};
use std::sync::{LazyLock, Mutex, Once};
use std::thread::ThreadId;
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
    tree_seen(path);
    start();
}

fn start() {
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
    // The tree first: a file a buffer visits that moves between the two
    // looks is then reloaded and seen, never left marked.
    let tree = tree_scan();
    scan_watched() || tree
}

fn scan_watched() -> bool {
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

/// The tree's side: the files each host's tree lists (by its UI thread,
/// as `take` is claimed — every test thread is a host), how each was when
/// the editor last had it, and those that have moved since.
#[derive(Default)]
struct Tree {
    shown: HashMap<ThreadId, Vec<String>>,
    base: HashMap<String, Stamp>,
    stale: HashSet<String>,
}

static TREE: LazyLock<Mutex<Tree>> = LazyLock::new(Mutex::default);

thread_local! {
    /// When this host's tree first listed anything: a file it has never
    /// had that is newer changed while the editor was running.
    static START: SystemTime = SystemTime::now();
}

/// The files the calling host's tree lists now, in place of those it
/// listed. One listed before keeps how it was then, and one listed for the
/// first time is stale when it changed after the tree began — so a change
/// made while its folder was closed shows when the folder opens.
pub fn tree_show(paths: Vec<String>) {
    let began = START.with(|s| *s);
    {
        let mut t = TREE.lock().unwrap();
        for p in &paths {
            if !t.base.contains_key(p) {
                let now = stamp(p);
                if now.is_some_and(|(_, at)| at > began) {
                    t.stale.insert(p.clone());
                }
                t.base.insert(p.clone(), now);
            }
        }
        t.shown.insert(std::thread::current().id(), paths);
    }
    start();
}

/// PATH as the editor has it now: loaded, saved or reloaded. Not stale.
pub fn tree_seen(path: &str) {
    let real = std::fs::canonicalize(path).ok().map(|p| p.to_string_lossy().into_owned());
    let mut t = TREE.lock().unwrap();
    for p in std::iter::once(path).chain(real.as_deref()) {
        t.stale.remove(p);
        t.base.insert(p.to_string(), stamp(p));
    }
}

/// The files the calling host's tree lists that are stale, sorted.
pub fn tree_stale() -> Vec<String> {
    let t = TREE.lock().unwrap();
    let mut v: Vec<String> = match t.shown.get(&std::thread::current().id()) {
        Some(shown) => shown.iter().filter(|p| t.stale.contains(*p)).cloned().collect(),
        None => Vec::new(),
    };
    v.sort();
    v.dedup();
    v
}

/// Stat every listed file not already stale; mark those that moved. True
/// when any did.
fn tree_scan() -> bool {
    let look: Vec<(String, Stamp)> = {
        let t = TREE.lock().unwrap();
        let listed: HashSet<&String> = t.shown.values().flatten().filter(|p| !t.stale.contains(*p)).collect();
        listed.into_iter().map(|p| (p.clone(), t.base.get(p).cloned().flatten())).collect()
    };
    let moved: Vec<String> = look.into_iter().filter(|(p, was)| stamp(p) != *was).map(|(p, _)| p).collect();
    if moved.is_empty() {
        return false;
    }
    let mut t = TREE.lock().unwrap();
    let mut any = false;
    for p in moved {
        // Seen while it was being looked at: the base moved with it.
        if t.base.get(&p).cloned().flatten() != stamp(&p) {
            any |= t.stale.insert(p);
        }
    }
    any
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

    #[test]
    fn a_listed_file_that_changes_is_stale_until_seen() {
        let dir = std::env::temp_dir().join(format!("edit-tree-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("a.txt");
        std::fs::write(&file, "one\n").unwrap();
        let path = std::fs::canonicalize(&file).unwrap().to_string_lossy().into_owned();
        // As the editor has it (written after the tree began, it would be
        // stale at once).
        tree_seen(&path);
        tree_show(vec![path.clone()]);
        scan();
        assert!(tree_stale().is_empty(), "unchanged is not stale");
        std::fs::write(&file, "one\ntwo\n").unwrap();
        scan();
        assert_eq!(tree_stale(), vec![path.clone()]);
        // Listed again (a folder closed and opened): still stale.
        tree_show(vec![]);
        assert!(tree_stale().is_empty(), "only what the tree lists");
        tree_show(vec![path.clone()]);
        assert_eq!(tree_stale(), vec![path.clone()]);
        tree_seen(&path);
        assert!(tree_stale().is_empty(), "seen");
        scan();
        assert!(tree_stale().is_empty(), "and stays seen");
        tree_show(vec![]);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
