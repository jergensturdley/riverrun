// Shared state plus the background thread that reacts to folder changes.
//
// FSEvents wakes the thread; between events it sleeps. A file is handed to the rules once
// it has stopped changing and nobody has it open for writing. Work that fails for a
// temporary reason stays queued, and the queue survives a restart (state.json).

use crate::engine::{self, shellexpand, Job, Outcome, RunResult};
use crate::model::*;
use eframe::egui;
use notify::{EventKind, RecommendedWatcher, RecursiveMode, Watcher as _};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::hash::{Hash, Hasher};
use std::os::unix::fs::MetadataExt;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock};
use std::time::{Duration, Instant};

/// Re-check that folders and drives are still there.
const HEARTBEAT: Duration = Duration::from_secs(60);
/// Full re-scan: finds files that now match "older than", and anything FSEvents dropped.
const SWEEP: Duration = Duration::from_secs(3600);
/// Files handled between saves.
const CHUNK: usize = 25;

/// Lock that shrugs off poisoning: one panic must not take every other thread down.
pub trait LockExt<T> {
    fn lk(&self) -> MutexGuard<'_, T>;
}
impl<T> LockExt<T> for Mutex<T> {
    fn lk(&self) -> MutexGuard<'_, T> {
        self.lock().unwrap_or_else(|e| e.into_inner())
    }
}

pub enum Msg {
    Fs(String, notify::Result<notify::Event>),
    /// folders, rules or settings changed
    Reconcile,
    /// save state, then answer
    Quit(Sender<()>),
}

/// What background jobs hand back to the window.
pub enum UiMsg {
    Toast { text: String, bad: bool },
    Preview { results: Vec<RunResult>, scanned: usize },
}

pub struct Core {
    pub store: Mutex<Store>,
    pub status: Mutex<String>,
    /// path hash -> mtime of every file already dealt with
    seen: Mutex<HashMap<u64, i64>>,
    /// held while rules touch files, so runs and undo never overlap
    pub run_lock: Mutex<()>,
    /// folder id -> why it can't be watched right now
    pub problems: Mutex<BTreeMap<String, String>>,
    pub inbox: Mutex<Vec<UiMsg>>,
    pub ctx: OnceLock<egui::Context>,
    pub show_window: AtomicBool,
    /// a manual run is in progress
    pub busy: AtomicBool,
    /// files queued for another try (drive away, disk full)
    pub waiting: AtomicUsize,
    /// automatic rules that failed for good since the user last looked at the history
    pub failures: AtomicUsize,
    quitting: AtomicBool,
    /// false when store.json exists but couldn't be read: never overwrite it then
    pub writable: bool,
    saved: Mutex<u64>,
    tx: Sender<Msg>,
}

impl Core {
    pub fn new(store: Store, status: String, writable: bool) -> (Arc<Core>, Receiver<Msg>) {
        let (tx, rx) = std::sync::mpsc::channel();
        let core = Core {
            store: Mutex::new(store),
            status: Mutex::new(status),
            seen: Default::default(),
            run_lock: Mutex::new(()),
            problems: Default::default(),
            inbox: Default::default(),
            ctx: OnceLock::new(),
            show_window: AtomicBool::new(false),
            busy: AtomicBool::new(false),
            waiting: AtomicUsize::new(0),
            failures: AtomicUsize::new(0),
            quitting: AtomicBool::new(false),
            writable,
            saved: Mutex::new(0),
            tx,
        };
        (Arc::new(core), rx)
    }

    pub fn send(&self, msg: Msg) {
        let _ = self.tx.send(msg);
    }

    pub fn repaint(&self) {
        if let Some(ctx) = self.ctx.get() {
            ctx.request_repaint();
        }
    }

    pub fn ask_for_window(&self) {
        self.show_window.store(true, Ordering::SeqCst);
        self.repaint();
    }

    pub fn toast(&self, text: impl Into<String>, bad: bool) {
        self.inbox.lk().push(UiMsg::Toast { text: text.into(), bad });
        self.repaint();
    }

    /// Record the current store as matching what is already on disk, so launch doesn't rewrite it.
    pub fn mark_saved(&self, store: &Store) {
        if let Ok(json) = serde_json::to_string_pretty(store) {
            *self.saved.lk() = hash_of(&json);
        }
    }

    /// Write the store if it changed since the last save. Ok(true) when it was written.
    pub fn save(&self) -> Result<bool, String> {
        if !self.writable {
            return Ok(false);
        }
        // held across the write so two savers can't interleave
        let mut saved = self.saved.lk();
        let json = serde_json::to_string_pretty(&*self.store.lk()).map_err(|e| e.to_string())?;
        let hash = hash_of(&json);
        if *saved == hash {
            return Ok(false);
        }
        write_atomic(&crate::store_path(), json.as_bytes()).map_err(|e| e.to_string())?;
        *saved = hash;
        Ok(true)
    }

    fn is_seen(&self, path: &Path, mtime: i64) -> bool {
        self.seen.lk().get(&hash_of(path)) == Some(&mtime)
    }

    /// Record the file's current state as handled, so it isn't news until it changes.
    pub fn mark_seen(&self, path: &Path) {
        if let Ok(m) = std::fs::symlink_metadata(path) {
            if m.is_dir() {
                for f in engine::walk(path, u32::MAX) {
                    self.mark_seen(&f);
                }
            } else {
                self.seen.lk().insert(hash_of(path), engine::mtime_ns(&m));
            }
        }
    }

    /// Finish what is in flight and persist everything, waiting at most ten seconds.
    pub fn shutdown(&self) {
        self.quitting.store(true, Ordering::SeqCst);
        let _ = self.save();
        let (tx, rx) = std::sync::mpsc::channel();
        self.send(Msg::Quit(tx));
        let _ = rx.recv_timeout(Duration::from_secs(10));
    }
}

fn hash_of<T: Hash + ?Sized>(v: &T) -> u64 {
    let mut h = std::collections::hash_map::DefaultHasher::new(); // fixed keys: stable on disk
    v.hash(&mut h);
    h.finish()
}

/// Replace a file so a crash leaves either the old contents or the new, never half of one.
pub fn write_atomic(path: &Path, data: &[u8]) -> std::io::Result<()> {
    use std::io::Write;
    let dir = path.parent().filter(|p| !p.as_os_str().is_empty()).unwrap_or(Path::new("."));
    std::fs::create_dir_all(dir)?;
    let tmp = dir.join(format!(".riverrun-{}-{}.tmp", std::process::id(), new_id()));
    let res = (|| {
        let mut f = std::fs::OpenOptions::new().write(true).create_new(true).open(&tmp)?;
        f.write_all(data)?;
        f.sync_all()?;
        std::fs::rename(&tmp, path)
    })();
    if res.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    res
}

fn now_ns() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos() as i64)
        .unwrap_or(0)
}

// ---------- running rules ----------

/// Turn results into history, mark their files as handled, save, and say what happened.
/// `quiet` holds files whose failure is already in the history (they are being retried).
fn record(core: &Core, results: &[RunResult], batch: &str, quiet: &HashSet<String>) -> Tally {
    let mut tally = Tally::default();
    let mut store = core.store.lk();
    for r in results {
        if !r.retry {
            core.mark_seen(Path::new(&r.path));
            for p in r.final_path.iter().chain(&r.copies) {
                core.mark_seen(Path::new(p));
            }
        }
        let message = match &r.outcome {
            Outcome::Skipped(m) if m == engine::ALREADY => continue,
            Outcome::Failed(m) => {
                tally.failed += 1;
                tally.lost += usize::from(!r.retry);
                tally.last_error = format!("{}: {}", r.rule_name, m);
                if r.retry && quiet.contains(&r.path) {
                    continue;
                }
                Some(m.clone())
            }
            Outcome::Skipped(m) => {
                tally.skipped += 1;
                Some(m.clone())
            }
            _ => {
                tally.applied += 1;
                r.action_summary.first().cloned()
            }
        };
        store.history.push(HistoryEntry {
            id: new_id(),
            batch_id: batch.to_string(),
            rule_id: Some(r.rule_id.clone()),
            rule_name: r.rule_name.clone(),
            action_kind: r.action_summary.first().cloned().unwrap_or_default(),
            original_path: r.path.clone(),
            result_path: r.final_path.clone().unwrap_or_default(),
            undo: r.undo.clone(),
            reversible: r.undo.is_some(),
            status: r.outcome.status().into(),
            message,
            created_at: now_secs(),
        });
    }
    store.prune_history(now_secs());
    drop(store);
    if let Err(e) = core.save() {
        core.toast(format!("Could not save: {}", e), true);
    }
    tally
}

#[derive(Default, Clone)]
struct Tally {
    applied: usize,
    skipped: usize,
    failed: usize,
    /// failed, and nothing will try again
    lost: usize,
    last_error: String,
}

impl Tally {
    fn add(&mut self, t: Tally) {
        self.applied += t.applied;
        self.skipped += t.skipped;
        self.failed += t.failed;
        self.lost += t.lost;
        if !t.last_error.is_empty() {
            self.last_error = t.last_error;
        }
    }

    fn text(&self) -> String {
        if self.applied + self.skipped + self.failed == 0 {
            return "No files needed work".into();
        }
        let mut s = format!("{} applied", self.applied);
        if self.skipped > 0 {
            s += &format!(" \u{00b7} {} skipped", self.skipped);
        }
        if self.failed > 0 {
            s += &format!(" \u{00b7} {} failed ({})", self.failed, self.last_error);
        }
        s
    }
}

/// Run jobs without letting a panic in one rule end the watcher.
fn run_guarded(rules: &[Rule], root: &Path, jobs: Vec<Job>, dry: bool, manual: bool) -> Vec<RunResult> {
    let paths: Vec<PathBuf> = jobs.iter().map(|j| j.path.clone()).collect();
    catch_unwind(AssertUnwindSafe(|| engine::run_jobs(rules, root, jobs, dry, manual)))
        .unwrap_or_else(|_| {
            paths
                .iter()
                .map(|p| RunResult {
                    path: p.to_string_lossy().into(),
                    rule_id: rules.first().map(|r| r.id.clone()).unwrap_or_default(),
                    rule_name: "Riverrun".into(),
                    condition_preview: vec![],
                    action_summary: vec![],
                    outcome: Outcome::Failed("internal error while running rules".into()),
                    undo: None,
                    final_path: None,
                    copies: vec![],
                    retry: false,
                    done: vec![],
                })
                .collect()
        })
}

/// Run (or dry-run) folders on demand, on a thread of its own. `only` limits it to one folder.
pub fn run_now(core: &Arc<Core>, only: Option<String>, dry: bool) {
    if core.busy.swap(true, Ordering::SeqCst) {
        core.toast("A run is already in progress", false);
        return;
    }
    let core = core.clone();
    std::thread::spawn(move || {
        let outcome = catch_unwind(AssertUnwindSafe(|| run_folders(&core, only, dry)));
        core.busy.store(false, Ordering::SeqCst);
        if outcome.is_err() {
            core.toast("The run stopped on an internal error", true);
        }
        core.repaint();
    });
}

fn run_folders(core: &Core, only: Option<String>, dry: bool) {
    let folders: Vec<(PathBuf, Vec<Rule>)> = {
        let store = core.store.lk();
        store
            .folders_sorted()
            .into_iter()
            .filter(|f| only.as_ref().map_or(f.enabled, |id| *id == f.id))
            .map(|f| {
                let rules = store.rules_for(&f.id).into_iter().cloned().collect();
                (PathBuf::from(shellexpand(&f.path)), rules)
            })
            .collect()
    };
    let batch = new_id();
    let (mut tally, mut scanned, mut preview) = (Tally::default(), 0, vec![]);
    for (root, rules) in &folders {
        if let Err(e) = std::fs::read_dir(root) {
            core.toast(folder_problem(root, &e), true);
            continue;
        }
        let depth = rules.iter().filter(|r| r.enabled).map(|r| r.max_depth()).max();
        let Some(depth) = depth else { continue };
        let files = engine::walk(root, depth);
        scanned += files.len();
        for chunk in files.chunks(CHUNK) {
            if core.quitting.load(Ordering::SeqCst) {
                return;
            }
            let _running = (!dry).then(|| core.run_lock.lk());
            let jobs = chunk.iter().map(|p| Job { path: p.clone(), done: vec![] }).collect();
            let results = run_guarded(rules, root, jobs, dry, true);
            if dry {
                preview.extend(results);
            } else if !results.is_empty() {
                tally.add(record(core, &results, &batch, &HashSet::new()));
            }
        }
    }
    let text = if dry {
        let n = preview.len();
        core.inbox.lk().push(UiMsg::Preview { results: preview, scanned });
        format!("Dry run: {} match{} in {} files, nothing changed", n, if n == 1 { "" } else { "es" }, scanned)
    } else {
        core.send(Msg::Reconcile); // persists the watcher's marks
        format!("Run finished: {}", tally.text())
    };
    *core.status.lk() = text.clone();
    core.toast(text, tally.failed > 0);
}

/// Undo one history entry in the background: the file may have to travel back from
/// another drive.
pub fn undo(core: &Arc<Core>, entry_id: String) {
    let core = core.clone();
    std::thread::spawn(move || {
        let _running = core.run_lock.lk();
        let entry = core.store.lk().history.iter().find(|h| h.id == entry_id).cloned();
        let Some(mut entry) = entry else { return };
        match engine::undo_entry(&mut entry) {
            Ok(msg) => {
                // leave the restored file alone, or the rule would undo the undo
                core.mark_seen(Path::new(&entry.original_path));
                if let Some(h) = core.store.lk().history.iter_mut().find(|h| h.id == entry_id) {
                    h.status = entry.status;
                }
                let _ = core.save();
                core.send(Msg::Reconcile);
                core.toast(msg, false);
            }
            Err(e) => core.toast(format!("Can't undo: {}", e), true),
        }
    });
}

// ---------- the watcher ----------

/// What has to survive a restart.
#[derive(Serialize, Deserialize, Default)]
#[serde(default)]
struct State {
    /// folder id -> everything that arrived before this (ns since epoch) has been looked at
    marks: BTreeMap<String, i64>,
    pending: Vec<SavedJob>,
    /// folder id -> (rule, file) pairs an "older than" rule already handled
    aged: BTreeMap<String, BTreeSet<u64>>,
}

#[derive(Serialize, Deserialize, Default)]
#[serde(default)]
struct SavedJob {
    folder: String,
    path: PathBuf,
    done: Vec<String>,
}

struct Pending {
    done: Vec<String>,
    /// queued on purpose although the file itself isn't new
    force: bool,
    size: u64,
    mtime: i64,
    still_since: Instant,
    not_before: Instant,
    tries: u32,
    /// its failure is in the history already
    reported: bool,
}

struct Root {
    path: PathBuf,
    /// the same with symlinks resolved; events can arrive under either
    real: PathBuf,
    id: (u64, u64),
    /// no live events here (network share, or FSEvents refused): scan on every heartbeat
    poll: bool,
    _events: Option<RecommendedWatcher>,
}

struct Watcher {
    core: Arc<Core>,
    roots: HashMap<String, Root>,
    /// folders whose existing files have been accounted for
    known: HashSet<String>,
    pending: BTreeMap<(String, PathBuf), Pending>,
    state: State,
    /// files were handled since state.json was written
    dirty: bool,
    drives: BTreeSet<std::ffi::OsString>,
    next_check: Instant,
    next_sweep: Instant,
}

fn state_path() -> PathBuf {
    crate::store_path().with_file_name("state.json")
}

pub fn start(core: Arc<Core>, rx: Receiver<Msg>) {
    let spawned = std::thread::Builder::new()
        .name("watcher".into())
        .spawn(move || Watcher::new(core).run(rx));
    if let Err(e) = spawned {
        eprintln!("watcher thread: {}", e);
        std::process::exit(1); // launchd starts us again
    }
}

impl Watcher {
    fn new(core: Arc<Core>) -> Self {
        let state: State = std::fs::read(state_path())
            .ok()
            .and_then(|b| serde_json::from_slice(&b).ok())
            .unwrap_or_default();
        let now = Instant::now();
        let mut w = Watcher {
            core,
            roots: HashMap::new(),
            known: HashSet::new(),
            pending: BTreeMap::new(),
            state,
            dirty: false,
            drives: BTreeSet::new(),
            next_check: now,
            next_sweep: now + HEARTBEAT, // soon after launch, then hourly
        };
        for job in std::mem::take(&mut w.state.pending) {
            w.enqueue(&job.folder, job.path, job.done, true);
        }
        w
    }

    fn run(mut self, rx: Receiver<Msg>) {
        let mut wake = Instant::now();
        loop {
            let mut msgs = vec![];
            match rx.recv_timeout(wake.saturating_duration_since(Instant::now())) {
                Ok(m) => {
                    msgs.push(m);
                    msgs.extend(rx.try_iter());
                }
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => return,
            }
            let step = catch_unwind(AssertUnwindSafe(|| self.step(msgs)));
            wake = match step {
                Ok(Some(next)) => next,
                Ok(None) => return,
                Err(_) => {
                    *self.core.status.lk() = "The watcher hit an internal error and carried on".into();
                    Instant::now() + Duration::from_secs(5)
                }
            };
        }
    }

    /// Handle what came in, do what is due, and return when to look again (None = quit).
    fn step(&mut self, msgs: Vec<Msg>) -> Option<Instant> {
        let mut quit = None;
        let mut rescan = BTreeSet::new();
        for m in msgs {
            match m {
                Msg::Reconcile => {
                    self.next_check = Instant::now();
                    self.dirty = true; // a manual run or undo may have handled files
                }
                Msg::Quit(ack) => quit = Some(ack),
                Msg::Fs(folder, Ok(ev)) if ev.need_rescan() => {
                    rescan.insert(folder);
                }
                Msg::Fs(folder, Ok(ev)) => self.on_event(&folder, ev),
                Msg::Fs(folder, Err(_)) => {
                    rescan.insert(folder);
                    self.next_check = Instant::now();
                }
            }
        }
        if let Some(ack) = quit {
            // pick up files whose event hasn't reached us yet
            for folder in self.roots.keys().cloned().collect::<Vec<_>>() {
                self.scan(&folder);
            }
            self.dirty = true;
            self.save_state();
            let _ = ack.send(());
            return None;
        }
        for folder in rescan {
            self.scan(&folder);
        }
        if Instant::now() >= self.next_check {
            self.check_folders();
            self.next_check = Instant::now() + HEARTBEAT;
        }
        if Instant::now() >= self.next_sweep {
            self.sweep();
            self.next_sweep = Instant::now() + SWEEP;
        }
        self.end_timed_pause();
        let due = self.process_due();
        let waiting = self.pending.values().filter(|p| p.reported).count();
        if self.core.waiting.swap(waiting, Ordering::SeqCst) != waiting {
            self.core.repaint();
        }
        self.save_state();
        Some(due.min(self.next_check).min(self.next_sweep))
    }

    /// The heartbeat brings us here at least once a minute.
    fn end_timed_pause(&self) {
        {
            let s = &mut self.core.store.lk().settings;
            if !s.watching_paused || s.paused_until == 0 || now_secs() < s.paused_until {
                return;
            }
            s.resume();
        }
        if let Err(e) = self.core.save() {
            self.core.toast(format!("Could not save: {}", e), true);
        }
        self.core.repaint();
    }

    /// Queue a file if it is new or changed. `force` skips that test.
    fn enqueue(&mut self, folder: &str, path: PathBuf, done: Vec<String>, force: bool) {
        let Ok(m) = std::fs::symlink_metadata(&path) else {
            if force {
                // its drive may just be away; process_due drops it once we can tell
                self.insert(folder, path, done, force, 0, 0);
            }
            return;
        };
        let mtime = engine::mtime_ns(&m);
        if force || !self.core.is_seen(&path, mtime) {
            self.insert(folder, path, done, force, m.len(), mtime);
        }
    }

    fn insert(&mut self, folder: &str, path: PathBuf, done: Vec<String>, force: bool, size: u64, mtime: i64) {
        let now = Instant::now();
        self.pending.entry((folder.to_string(), path)).or_insert(Pending {
            done,
            force,
            size,
            mtime,
            still_since: now,
            not_before: now,
            tries: 0,
            reported: false,
        });
    }

    fn on_event(&mut self, folder: &str, ev: notify::Event) {
        if matches!(ev.kind, EventKind::Remove(_) | EventKind::Access(_)) {
            return;
        }
        let Some(root) = self.roots.get(folder) else { return };
        let (base, real) = (root.path.clone(), root.real.clone());
        for p in ev.paths {
            let Ok(rel) = p.strip_prefix(&base).or_else(|_| p.strip_prefix(&real)) else {
                self.scan(folder); // can't place it: look at everything rather than miss a file
                continue;
            };
            if rel.as_os_str().is_empty() {
                continue;
            }
            let path = base.join(rel);
            if !engine::in_scope(&base, &path) {
                continue;
            }
            let Ok(kind) = std::fs::symlink_metadata(&path).map(|m| m.file_type()) else {
                continue;
            };
            if !kind.is_dir() {
                if !kind.is_symlink() || !path.is_dir() {
                    self.enqueue(folder, path, vec![], false);
                }
            } else if matches!(
                ev.kind,
                EventKind::Create(_) | EventKind::Modify(notify::event::ModifyKind::Name(_)) | EventKind::Any
            ) {
                // a folder moved in arrives as one event, without its contents
                for f in engine::walk_from(&base, &path) {
                    self.enqueue(folder, f, vec![], false);
                }
            }
        }
    }

    /// Compare a folder with what we know. The first time, files from before the saved mark
    /// (or all of them, for a folder we never watched) only count as known.
    fn scan(&mut self, folder: &str) {
        let Some(root) = self.roots.get(folder).map(|r| r.path.clone()) else { return };
        let first = self.known.insert(folder.to_string());
        self.dirty |= first;
        let mark = self.state.marks.get(folder).copied();
        for f in engine::walk(&root, u32::MAX) {
            let Ok(m) = std::fs::symlink_metadata(&f) else { continue };
            let old = first && mark.is_none_or(|mark| engine::arrived_ns(&f, &m) <= mark);
            if old {
                self.core.seen.lk().insert(hash_of(f.as_path()), engine::mtime_ns(&m));
            } else {
                self.enqueue(folder, f, vec![], false);
            }
        }
    }

    /// Start, stop and repair folder watches so they mirror the settings and what is mounted.
    fn check_folders(&mut self) {
        let folders: Vec<Folder> = self.core.store.lk().folders.clone();
        let exists = |id: &str| folders.iter().any(|f| f.id == id);
        self.state.marks.retain(|id, _| exists(id));
        self.state.aged.retain(|id, _| exists(id));
        self.known.retain(|id| exists(id));
        self.pending.retain(|(id, _), _| exists(id));
        self.roots.retain(|id, _| folders.iter().any(|f| f.enabled && f.id == *id));

        let mut problems = BTreeMap::new();
        for f in folders.iter().filter(|f| f.enabled) {
            let path = PathBuf::from(shellexpand(&f.path));
            let open = std::fs::read_dir(&path).and_then(|_| std::fs::metadata(&path));
            let id = match open {
                Ok(m) => (m.dev(), m.ino()),
                Err(e) => {
                    // forget the watch, not the contents: when the drive is back, only
                    // what is new on it counts as new
                    self.roots.remove(&f.id);
                    problems.insert(f.id.clone(), folder_problem(&path, &e));
                    continue;
                }
            };
            match self.roots.get(&f.id) {
                Some(r) if r.path == path && r.id == id => {
                    if r.poll {
                        self.scan(&f.id);
                    }
                }
                _ => {
                    let events = self.watch(&f.id, &path);
                    if let Err(e) = &events {
                        eprintln!("no live events for {}: {}", path.display(), e);
                    }
                    let root = Root {
                        real: path.canonicalize().unwrap_or_else(|_| path.clone()),
                        poll: events.is_err() || !engine::is_local_volume(&path),
                        path,
                        id,
                        _events: events.ok(),
                    };
                    self.roots.insert(f.id.clone(), root);
                    self.scan(&f.id); // after the watch is live, so nothing falls in between
                }
            }
        }
        let changed = {
            let mut known = self.core.problems.lk();
            let changed = *known != problems;
            if changed {
                let news: Vec<String> = problems
                    .iter()
                    .filter(|(k, v)| known.get(*k) != Some(*v))
                    .map(|(_, v)| v.clone())
                    .collect();
                *known = problems;
                drop(known);
                if !news.is_empty() && self.core.store.lk().settings.notifications {
                    notify_user("Riverrun can't watch a folder", &news.join("\n"));
                }
            }
            changed
        };
        if changed {
            self.core.repaint();
        }
        // a drive came or went: anything waiting for one deserves another look now
        let drives = std::fs::read_dir("/Volumes")
            .map(|d| d.flatten().map(|e| e.file_name()).collect())
            .unwrap_or_default();
        if drives != self.drives {
            self.drives = drives;
            for p in self.pending.values_mut() {
                p.not_before = Instant::now();
            }
        }
    }

    fn watch(&self, folder: &str, path: &Path) -> notify::Result<RecommendedWatcher> {
        let (core, id) = (Arc::downgrade(&self.core), folder.to_string());
        let mut w = RecommendedWatcher::new(
            move |ev| {
                if let Some(core) = core.upgrade() {
                    core.send(Msg::Fs(id.clone(), ev));
                }
            },
            notify::Config::default().with_fsevent_latency(Duration::from_millis(300)),
        )?;
        w.watch(path, RecursiveMode::Recursive)?;
        Ok(w)
    }

    /// Hourly: files become "older than 30 days" without any event telling us.
    fn sweep(&mut self) {
        let ids: Vec<String> = self.roots.keys().cloned().collect();
        for folder in ids {
            self.scan(&folder);
            let root = self.roots[&folder].path.clone();
            let rules: Vec<Rule> = self.core.store.lk().rules_for(&folder).into_iter().cloned().collect();
            let aging: Vec<&Rule> = rules.iter().filter(|r| r.enabled && r.auto_run && r.matches_by_age()).collect();
            if aging.is_empty() || self.core.store.lk().settings.watching_paused {
                continue;
            }
            // every other rule ignores these: they aren't new files
            let others: Vec<String> = rules.iter().filter(|r| !r.matches_by_age()).map(|r| r.id.clone()).collect();
            let cx = engine::Ctx { now: engine::now_epoch() };
            let handled = self.state.aged.remove(&folder).unwrap_or_default();
            let mut still = BTreeSet::new(); // drops entries of files that are gone
            for f in engine::walk(&root, u32::MAX) {
                let mut done = others.clone();
                let mut due = false;
                for r in &aging {
                    let key = aged_key(&r.id, &f);
                    if handled.contains(&key) {
                        still.insert(key);
                        done.push(r.id.clone());
                    } else if engine::in_depth(r, &root, &f) && engine::rule_matches(r, &f, &cx).0 {
                        due = true;
                    }
                }
                if due {
                    self.enqueue(&folder, f, done, true);
                }
            }
            self.state.aged.insert(folder, still);
            self.dirty = true;
        }
    }

    /// Run the rules on every file that has settled. Returns when the next one is due.
    fn process_due(&mut self) -> Instant {
        let far = Instant::now() + HEARTBEAT;
        let (settle, paused, notify) = {
            let s = &self.core.store.lk().settings;
            let settle = if s.settle_interval_secs.is_finite() { s.settle_interval_secs } else { 1.0 };
            (Duration::from_secs_f64(settle.clamp(0.2, 60.0)), s.watching_paused, s.notifications)
        };
        if paused || self.pending.is_empty() {
            return far;
        }
        let mut next = far;
        let mut ready: BTreeMap<String, Vec<PathBuf>> = BTreeMap::new();
        let now = Instant::now();
        let (roots, core) = (&self.roots, self.core.clone());
        self.pending.retain(|(folder, path), p| {
            // folder off or its drive away: keep the file for later
            if !roots.contains_key(folder) {
                return true;
            }
            let Ok(m) = std::fs::symlink_metadata(path) else {
                return false;
            };
            let mtime = engine::mtime_ns(&m);
            if (m.len(), mtime) != (p.size, p.mtime) {
                (p.size, p.mtime, p.still_since) = (m.len(), mtime, now);
            }
            let due = (p.still_since + settle).max(p.not_before);
            if due <= now {
                ready.entry(folder.clone()).or_default().push(path.clone());
            } else {
                next = next.min(due);
            }
            true
        });

        let mut tally = Tally::default();
        let batch = new_id();
        for (folder, mut paths) in ready {
            let rules: Vec<Rule> = core.store.lk().rules_for(&folder).into_iter().cloned().collect();
            let root = self.roots[&folder].path.clone();
            // most files match nothing: let go of those before any expensive check
            paths.retain(|p| {
                let wanted = engine::may_match(&rules, &root, p);
                if !wanted {
                    core.mark_seen(p);
                    self.pending.remove(&(folder.clone(), p.clone()));
                }
                wanted
            });
            if paths.is_empty() {
                continue;
            }
            let busy = engine::open_for_writing(&paths);
            paths.retain(|p| {
                let Ok(m) = std::fs::symlink_metadata(p) else { return false };
                if !busy.contains(&(m.dev(), m.ino())) && !engine::is_busy(p) {
                    return true;
                }
                if let Some(q) = self.pending.get_mut(&(folder.clone(), p.clone())) {
                    q.tries += 1;
                    q.not_before = Instant::now() + backoff(2, q.tries, 60);
                    next = next.min(q.not_before);
                }
                false
            });
            for chunk in paths.chunks(CHUNK) {
                if core.quitting.load(Ordering::SeqCst) {
                    return next;
                }
                let _running = core.run_lock.lk();
                let mut jobs = vec![];
                let mut quiet = HashSet::new();
                for path in chunk {
                    let key = (folder.clone(), path.clone());
                    let Some(p) = self.pending.get(&key) else { continue };
                    // a manual run or an undo may have dealt with it while we waited
                    if !p.force && core.is_seen(path, p.mtime) {
                        self.pending.remove(&key);
                        continue;
                    }
                    if p.reported {
                        quiet.insert(path.to_string_lossy().into_owned());
                    }
                    jobs.push(Job { path: path.clone(), done: p.done.clone() });
                }
                let handled: Vec<PathBuf> = jobs.iter().map(|j| j.path.clone()).collect();
                let results = run_guarded(&rules, &root, jobs, false, false);
                if !results.is_empty() {
                    tally.add(record(&core, &results, &batch, &quiet));
                    self.dirty = true;
                }

                for path in handled {
                    let key = (folder.clone(), path.clone());
                    let text = path.to_string_lossy();
                    match results.iter().find(|r| r.retry && r.path == text) {
                        Some(r) => {
                            let Some(p) = self.pending.get_mut(&key) else { continue };
                            p.done = r.done.clone();
                            p.force = true;
                            p.reported = true;
                            p.tries += 1;
                            p.not_before = Instant::now() + backoff(15, p.tries, 300);
                            next = next.min(p.not_before);
                        }
                        None => {
                            core.mark_seen(&path);
                            self.pending.remove(&key);
                        }
                    }
                }
                for r in results.iter().filter(|r| !r.retry) {
                    if rules.iter().any(|x| x.id == r.rule_id && x.matches_by_age()) {
                        let file = Path::new(r.final_path.as_ref().unwrap_or(&r.path));
                        let key = aged_key(&r.rule_id, file);
                        self.state.aged.entry(folder.clone()).or_default().insert(key);
                    }
                }
                self.save_state();
            }
        }
        core.failures.fetch_add(tally.lost, Ordering::SeqCst);
        if tally.applied + tally.skipped + tally.failed > 0 {
            let waiting = self.pending.values().filter(|p| p.reported).count();
            let mut text = tally.text();
            if waiting > 0 {
                text += &format!(" \u{00b7} {} waiting to retry", waiting);
            }
            *self.core.status.lk() = text.clone();
            if notify {
                notify_user("Riverrun", &text);
            }
            self.core.repaint();
        } else {
            // about a minute of waiting for someone else's writer is worth mentioning
            let stuck = self.pending.values().filter(|p| !p.reported && p.tries > 4).count();
            if stuck > 0 {
                *self.core.status.lk() =
                    format!("Waiting for {} file(s) another app is still writing", stuck);
                self.core.repaint();
            }
        }
        next
    }

    /// Written only after files were handled. Until then the older mark is the right one:
    /// after a crash it makes everything that arrived since count as new again.
    fn save_state(&mut self) {
        if !std::mem::take(&mut self.dirty) {
            return;
        }
        let pending = self.pending.iter().map(|((folder, path), p)| SavedJob {
            folder: folder.clone(),
            path: path.clone(),
            done: p.done.clone(),
        });
        self.state.pending = pending.collect();
        let now = now_ns();
        for id in self.roots.keys() {
            self.state.marks.insert(id.clone(), now);
        }
        let written = serde_json::to_vec(&self.state)
            .map_err(std::io::Error::other)
            .and_then(|b| write_atomic(&state_path(), &b));
        if let Err(e) = written {
            eprintln!("could not write {}: {}", state_path().display(), e);
            self.dirty = true;
        }
    }
}

fn backoff(base: u64, tries: u32, max: u64) -> Duration {
    Duration::from_secs((base << tries.saturating_sub(1).min(8)).min(max))
}

/// Identity of "this rule handled this file", stable while the file is edited or renamed.
fn aged_key(rule: &str, file: &Path) -> u64 {
    let id = std::fs::symlink_metadata(file).map(|m| (m.dev(), m.ino())).unwrap_or_default();
    hash_of(&(rule, id))
}

fn folder_problem(path: &Path, e: &std::io::Error) -> String {
    if let Some(drive) = engine::missing_drive(path) {
        return format!("Drive \u{201c}{}\u{201d} isn't connected", drive);
    }
    let shown = path.display();
    match e.kind() {
        std::io::ErrorKind::NotFound => format!("Folder not found: {}", shown),
        std::io::ErrorKind::PermissionDenied => format!(
            "macOS is blocking access to {}. Allow Riverrun in System Settings \u{2192} Privacy & Security \u{2192} Files and Folders.",
            shown
        ),
        _ => format!("Can't read {}: {}", shown, e),
    }
}

/// Post a macOS notification from osascript (no NotificationCenter crate).
fn notify_user(title: &str, body: &str) {
    let (title, body) = (title.to_string(), body.to_string());
    // its own thread so the child is reaped without holding anything up
    std::thread::spawn(move || {
        std::process::Command::new("/usr/bin/osascript")
            .args([
                "-e",
                "on run argv",
                "-e",
                "display notification (item 2 of argv) with title (item 1 of argv)",
                "-e",
                "end run",
                "--",
            ])
            .arg(title)
            .arg(body)
            .output()
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    // One test, because store_path() follows $HOME, which the whole process shares.
    // Exercises the real thread: FSEvents, settling, retry, restart, age rules.
    #[test]
    fn watcher_end_to_end() {
        let home = std::env::temp_dir().join(format!("riverrun-watch-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&home);
        let (inbox, out) = (home.join("inbox"), home.join("out"));
        std::fs::create_dir_all(&inbox).unwrap();
        std::env::set_var("RIVERRUN_STORE_DIR", home.join("store"));

        let rule = |name: &str, kind: &str, op: &str, value: &str, act: &str, params: &[(&str, &str)]| {
            let mut r = Rule::new("f", 0);
            r.id = name.into();
            r.name = name.into();
            r.recursion_depth = u32::MAX;
            r.mandatory = vec![Condition { id: "c".into(), kind: kind.into(), operator: op.into(), value: value.into() }];
            r.actions = vec![Action {
                id: "a".into(),
                kind: act.into(),
                params: params.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect(),
                position: 0,
            }];
            r
        };
        let dest = out.to_str().unwrap();
        let mut store = Store {
            folders: vec![Folder { id: "f".into(), path: inbox.to_string_lossy().into(), enabled: true, ..Default::default() }],
            rules: vec![
                rule("pdfs", "extension", "is", "pdf", "move_to_folder", &[("destination", dest)]),
                rule("log", "extension", "is", "log", "run_script", &[("script", "echo x >> \"$RIVERRUN_FILE\"")]),
                rule("old", "date_modified", "older_than", "1 day", "add_tag", &[("tags", "stale")]),
                rule("broken", "extension", "is", "bad", "run_script", &[("script", "exit 3")]),
            ],
            ..Default::default()
        };
        store.settings.settle_interval_secs = 0.3;
        std::fs::write(inbox.join("existing.pdf"), "x").unwrap();
        let wait = |what: &str, done: &dyn Fn() -> bool| {
            let start = Instant::now();
            while !done() {
                assert!(start.elapsed() < Duration::from_secs(20), "timed out: {what}");
                std::thread::sleep(Duration::from_millis(50));
            }
        };
        let pause = || std::thread::sleep(Duration::from_millis(1500));

        // --- live: new files are handled, existing ones are not, a script can't loop
        let (core, rx) = Core::new(store.clone(), String::new(), true);
        start(core.clone(), rx);
        wait("folder baseline", &|| state_path().exists());
        std::fs::write(inbox.join("a.pdf"), "x").unwrap();
        wait("a.pdf moved", &|| out.join("a.pdf").exists());
        std::fs::write(inbox.join("b.log"), "").unwrap();
        wait("script ran", &|| std::fs::read(inbox.join("b.log")).unwrap().len() >= 2);
        pause();
        assert_eq!(std::fs::read(inbox.join("b.log")).unwrap().len(), 2, "a script must not re-trigger itself");
        assert!(inbox.join("existing.pdf").exists(), "files from before aren't news");

        // a folder moved in arrives as a single event
        std::fs::create_dir_all(home.join("batch/deep")).unwrap();
        std::fs::write(home.join("batch/deep/c.pdf"), "x").unwrap();
        std::fs::rename(home.join("batch"), inbox.join("batch")).unwrap();
        wait("c.pdf moved", &|| out.join("c.pdf").exists());

        // a file still being written stays put until its writer is done
        let mut slow = std::fs::File::create(inbox.join("slow.pdf")).unwrap();
        std::io::Write::write_all(&mut slow, b"half").unwrap();
        pause();
        assert!(inbox.join("slow.pdf").exists(), "moved while still open for writing");
        drop(slow);
        wait("slow.pdf moved", &|| out.join("slow.pdf").exists());

        // a failure nobody saw is counted for the menu bar
        std::fs::write(inbox.join("x.bad"), "").unwrap();
        wait("failure counted", &|| core.failures.load(Ordering::SeqCst) == 1);

        // a timed pause holds files back, then ends by itself
        core.store.lk().settings.pause(now_secs() + 3);
        std::fs::write(inbox.join("later.pdf"), "x").unwrap();
        pause();
        assert!(inbox.join("later.pdf").exists(), "handled during a pause");
        std::thread::sleep(Duration::from_secs(2));
        core.send(Msg::Reconcile); // stands in for the heartbeat
        wait("later.pdf moved", &|| out.join("later.pdf").exists());
        assert!(!core.store.lk().settings.watching_paused);
        core.shutdown();
        drop(core);

        // --- downtime: what arrived while we weren't running is caught up on
        std::fs::write(inbox.join("missed.pdf"), "x").unwrap();
        let store = load();
        let (core, rx) = Core::new(store, String::new(), true);
        start(core.clone(), rx);
        wait("missed.pdf moved", &|| out.join("missed.pdf").exists());
        assert!(inbox.join("existing.pdf").exists());

        // --- destination unavailable: queued, reported once, finished after a restart
        std::fs::remove_dir_all(&out).unwrap();
        std::fs::write(&out, "a file where the folder should be").unwrap();
        std::fs::write(inbox.join("d.pdf"), "x").unwrap();
        let failures = |c: &Core| c.store.lk().history.iter().filter(|h| h.status == "failed").count();
        wait("failure reported", &|| failures(&core) == 1);
        core.shutdown();
        drop(core);
        std::fs::remove_file(&out).unwrap();
        let touched = std::process::Command::new("/usr/bin/touch")
            .args(["-t", "202001010000"])
            .arg(inbox.join("existing.pdf"))
            .status();
        assert!(touched.unwrap().success());
        let (core, _rx) = Core::new(load(), String::new(), true);
        let mut w = Watcher::new(core.clone());
        let spin = |w: &mut Watcher, what: &str, done: &dyn Fn() -> bool| {
            let start = Instant::now();
            while !done() {
                assert!(start.elapsed() < Duration::from_secs(20), "timed out: {what}");
                w.step(vec![]);
                std::thread::sleep(Duration::from_millis(50));
            }
        };
        spin(&mut w, "d.pdf moved after restart", &|| out.join("d.pdf").exists());
        assert_eq!(failures(&core), 1, "one failure, one history row");

        // --- age: the sweep tags the old file once, and no other rule touches it
        w.sweep();
        let tagged = |c: &Core| c.store.lk().history.iter().filter(|h| h.rule_name == "old").count();
        spin(&mut w, "old file tagged", &|| tagged(&core) == 1);
        w.sweep();
        w.step(vec![]);
        std::thread::sleep(Duration::from_millis(400));
        w.step(vec![]);
        assert_eq!(tagged(&core), 1, "once per file");
        assert!(inbox.join("existing.pdf").exists(), "the pdf rule must still ignore it");
        let _ = std::fs::remove_dir_all(&home);
    }

    fn load() -> Store {
        serde_json::from_slice(&std::fs::read(crate::store_path()).unwrap()).unwrap()
    }
}
