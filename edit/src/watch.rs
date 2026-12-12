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
//!
//! **And its folders** (Kevin, 2026-12-12). The tree tells it the folders
//! it lists too (`tree_show_dirs`), open and closed. An OPEN folder's own
//! stamp moves when an entry is made, removed or renamed in it: the host is
//! told to list the tree again (`tree_relist`), so a new file shows without
//! a refresh. A CLOSED one is stamped by what is under it — the newest time
//! and the count of entries, from a walk of at most [`DEEP`] of them — and
//! when that moves the folder is marked changed INSIDE until it is opened.
//! A file or folder the tree lists for the first time that was CREATED
//! since the tree began is NEW (`tree_new`), until a buffer has the file or
//! the folder is opened.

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
    let dirs = dirs_scan();
    scan_watched() || tree || dirs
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
    /// Per host, the folders listed: (path, open?).
    dirs: HashMap<ThreadId, Vec<(String, bool)>>,
    /// A listed folder's stamp: its own while open, what is under it while
    /// closed (`deep_stamp`), keyed by both.
    dir_base: HashMap<(String, bool), Stamp>,
    /// Hosts with an open folder whose entries changed: list again.
    relist: HashSet<ThreadId>,
    /// Closed folders with something changed under them.
    inside: HashSet<String>,
    /// Files and folders made since the tree began, not yet opened.
    new: HashSet<String>,
    /// Every path any tree has listed: only a path first listed can be new.
    ever: HashSet<String>,
}

/// How many entries under a closed folder its stamp looks at, nearest
/// first: a folder with more is watched only that far down.
pub const DEEP: usize = 2000;

/// What is under DIR: its entries' count and the newest modification time
/// among them and DIR itself, over at most [`DEEP`] entries, breadth first,
/// dotfiles skipped.
fn deep_stamp(dir: &str) -> Stamp {
    let mut newest = std::fs::metadata(dir).ok()?.modified().ok()?;
    let mut count = 0u64;
    let mut queue = std::collections::VecDeque::from([std::path::PathBuf::from(dir)]);
    while let Some(d) = queue.pop_front() {
        let Ok(rd) = std::fs::read_dir(&d) else { continue };
        let mut entries: Vec<_> = rd.flatten().filter(|e| !e.file_name().to_string_lossy().starts_with('.')).collect();
        entries.sort_by_key(|e| e.file_name());
        for e in entries {
            if count as usize >= DEEP {
                return Some((count, newest));
            }
            count += 1;
            let Ok(md) = std::fs::symlink_metadata(e.path()) else { continue };
            if let Ok(t) = md.modified() {
                newest = newest.max(t);
            }
            if md.is_dir() {
                queue.push_back(e.path());
            }
        }
    }
    Some((count, newest))
}

fn dir_stamp(path: &str, open: bool) -> Stamp {
    if open { stamp(path) } else { deep_stamp(path) }
}

/// Was PATH made after `began`? By its creation time, where the system
/// keeps one; never, where it does not.
fn made_since(path: &str, began: SystemTime) -> bool {
    std::fs::metadata(path).and_then(|m| m.created()).is_ok_and(|at| at > began)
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
                if !t.ever.contains(p) && made_since(p, began) {
                    t.new.insert(p.clone());
                } else if now.is_some_and(|(_, at)| at > began) {
                    t.stale.insert(p.clone());
                }
                t.base.insert(p.clone(), now);
            }
            t.ever.insert(p.clone());
        }
        t.shown.insert(std::thread::current().id(), paths);
    }
    start();
}

/// PATH as the editor has it now: loaded, saved or reloaded. Not stale,
/// nor new.
pub fn tree_seen(path: &str) {
    let real = std::fs::canonicalize(path).ok().map(|p| p.to_string_lossy().into_owned());
    let mut t = TREE.lock().unwrap();
    for p in std::iter::once(path).chain(real.as_deref()) {
        t.stale.remove(p);
        t.new.remove(p);
        t.ever.insert(p.to_string());
        t.base.insert(p.to_string(), stamp(p));
    }
}

/// The folders the calling host's tree lists now, OPEN and CLOSED, in
/// place of those it listed. A folder listed as it was keeps its stamp; one
/// that opened or closed is stamped afresh, and opening one takes its
/// marks (changed inside, new). A closed folder never listed before is
/// changed inside when something under it is newer than the tree.
pub fn tree_show_dirs(open: Vec<String>, closed: Vec<String>) {
    let began = START.with(|s| *s);
    let me = std::thread::current().id();
    let listed: Vec<(String, bool)> = open.into_iter().map(|p| (p, true)).chain(closed.into_iter().map(|p| (p, false))).collect();
    {
        let mut t = TREE.lock().unwrap();
        let before: HashSet<(String, bool)> = t.dirs.get(&me).map(|v| v.iter().cloned().collect()).unwrap_or_default();
        for (p, is_open) in &listed {
            let key = (p.clone(), *is_open);
            let first = !t.ever.contains(p);
            if first && made_since(p, began) {
                t.new.insert(p.clone());
            }
            if *is_open {
                t.inside.remove(p);
                t.new.remove(p);
            }
            if !before.contains(&key) || !t.dir_base.contains_key(&key) {
                let now = dir_stamp(p, *is_open);
                if first && !*is_open && now.is_some_and(|(_, at)| at > began) && !t.new.contains(p) {
                    t.inside.insert(p.clone());
                }
                t.dir_base.insert(key, now);
            }
            t.ever.insert(p.clone());
        }
        t.dirs.insert(me, listed);
    }
    start();
}

/// Has an open folder of the calling host's tree changed its entries since
/// the last ask? Asked once: the answer clears.
pub fn tree_relist() -> bool {
    TREE.lock().unwrap().relist.remove(&std::thread::current().id())
}

/// The listed files and folders of the calling host's tree that are new,
/// sorted.
pub fn tree_new() -> Vec<String> {
    let t = TREE.lock().unwrap();
    let me = std::thread::current().id();
    let mut v: Vec<String> = t.new.iter().filter(|p| listed_by(&t, me, p)).cloned().collect();
    v.sort();
    v
}

/// The closed folders of the calling host's tree with something changed
/// under them, sorted.
pub fn tree_inside() -> Vec<String> {
    let t = TREE.lock().unwrap();
    let me = std::thread::current().id();
    let mut v: Vec<String> = t.inside.iter().filter(|p| listed_by(&t, me, p)).cloned().collect();
    v.sort();
    v
}

fn listed_by(t: &Tree, me: ThreadId, p: &str) -> bool {
    t.shown.get(&me).is_some_and(|v| v.iter().any(|q| q == p)) || t.dirs.get(&me).is_some_and(|v| v.iter().any(|(q, _)| q == p))
}

/// Stamp every listed folder; an open one that moved asks its hosts to
/// list again, a closed one is marked changed inside. True when any did.
fn dirs_scan() -> bool {
    let look: Vec<((String, bool), Stamp)> = {
        let t = TREE.lock().unwrap();
        let listed: HashSet<&(String, bool)> = t.dirs.values().flatten().collect();
        listed
            .into_iter()
            .filter(|(p, open)| *open || !t.inside.contains(p))
            .map(|k| (k.clone(), t.dir_base.get(k).cloned().flatten()))
            .collect()
    };
    let moved: Vec<((String, bool), Stamp)> = look
        .into_iter()
        .filter_map(|(k, was)| {
            let now = dir_stamp(&k.0, k.1);
            (now != was).then_some((k, now))
        })
        .collect();
    if moved.is_empty() {
        return false;
    }
    let mut t = TREE.lock().unwrap();
    let mut any = false;
    for (key, now) in moved {
        t.dir_base.insert(key.clone(), now);
        let (p, open) = key;
        if open {
            let hosts: Vec<ThreadId> =
                t.dirs.iter().filter(|(_, v)| v.iter().any(|(q, o)| *q == p && *o)).map(|(h, _)| *h).collect();
            for h in hosts {
                any |= t.relist.insert(h);
            }
        } else {
            any |= t.inside.insert(p);
        }
    }
    any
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
