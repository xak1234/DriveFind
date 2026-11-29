//! One catalogue writer and one cancellable search reader. The UI only sends messages.
use crate::{
    catalog::{self, Result, Roots},
    search::{self, EntryFilter, Matches},
    windows,
};
use notify::{
    event::ModifyKind, Config, Event, EventKind, EventKindMask, RecommendedWatcher, RecursiveMode,
    Watcher,
};
use rusqlite::Connection;
use std::{
    collections::{BTreeMap, HashMap, HashSet, VecDeque},
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicBool, AtomicU64, Ordering},
        mpsc::{self, Receiver, Sender, TrySendError},
        Arc,
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

pub enum Update {
    Status(String, u64),
    Found(u64, std::result::Result<Matches, String>, Duration),
    Failed(String),
}
pub type Report = Arc<dyn Fn(Update) + Send + Sync>;
pub enum Command {
    Select(Roots),
    Rescan,
    Stop,
}
enum Query {
    Find(u64, String, EntryFilter),
    Stop,
}

pub struct Engine {
    pub control: Sender<Command>,
    queries: Sender<Query>,
    latest: Arc<AtomicU64>,
    threads: Vec<JoinHandle<()>>,
}
impl Engine {
    pub fn start(db: Connection, file: PathBuf, exclude: PathBuf, report: Report) -> Result<Self> {
        let reader = search::reader(&file)?;
        let (control, commands) = mpsc::channel();
        let (queries, requests) = mpsc::channel();
        let latest = Arc::new(AtomicU64::new(0));
        let generation = Arc::clone(&latest);
        let output = Arc::clone(&report);
        let index = thread::Builder::new()
            .name("file index".into())
            .spawn(move || {
                windows::background_priority();
                if let Err(e) = index_loop(db, exclude, commands, &output) {
                    output(Update::Failed(format!("Index stopped: {e}")));
                }
            })?;
        let search = thread::Builder::new()
            .name("file search".into())
            .spawn(move || {
                while let Ok(mut request) = requests.recv() {
                    for next in requests.try_iter() {
                        request = next;
                    }
                    let Query::Find(ticket, text, filter) = request else {
                        break;
                    };
                    let gen = Arc::clone(&generation);
                    reader.progress_handler(
                        2000,
                        Some(move || gen.load(Ordering::Relaxed) != ticket),
                    );
                    let start = Instant::now();
                    let found = search::find(&reader, &text, filter).map_err(|e| e.to_string());
                    if generation.load(Ordering::Relaxed) == ticket {
                        report(Update::Found(ticket, found, start.elapsed()));
                    }
                }
            })?;
        Ok(Self {
            control,
            queries,
            latest,
            threads: vec![index, search],
        })
    }

    pub fn invalidate(&self) -> u64 {
        self.latest.fetch_add(1, Ordering::Relaxed) + 1
    }
    pub fn query(&self, ticket: u64, text: String, filter: EntryFilter) {
        let _ = self.queries.send(Query::Find(ticket, text, filter));
    }
}
impl Drop for Engine {
    fn drop(&mut self) {
        self.invalidate();
        let _ = self.control.send(Command::Stop);
        let _ = self.queries.send(Query::Stop);
        for t in self.threads.drain(..) {
            let _ = t.join();
        }
    }
}

#[derive(Default)]
struct Queue {
    order: VecDeque<PathBuf>,
    flags: HashMap<PathBuf, bool>,
}
impl Queue {
    fn add(&mut self, path: PathBuf, deep: bool, priority: bool) {
        if let Some(existing) = self.flags.get_mut(&path) {
            *existing |= deep;
        } else {
            self.flags.insert(path.clone(), deep);
            if priority {
                self.order.push_front(path)
            } else {
                self.order.push_back(path)
            }
        }
    }
    fn pop(&mut self) -> Option<(PathBuf, bool)> {
        let path = self.order.pop_front()?;
        let deep = self.flags.remove(&path).unwrap_or(false);
        Some((path, deep))
    }
    fn drop_root(&mut self, root: &Path) {
        self.order.retain(|p| !p.starts_with(root));
        self.flags.retain(|p, _| !p.starts_with(root));
    }
}

struct Monitor {
    watcher: Option<RecommendedWatcher>,
    events: Receiver<notify::Result<Event>>,
    overflow: Arc<AtomicBool>,
    volumes: BTreeMap<String, u32>,
    watching: Roots,
}
impl Monitor {
    fn new() -> Self {
        let (send, events) = mpsc::sync_channel(1024);
        let overflow = Arc::new(AtomicBool::new(false));
        let missed = Arc::clone(&overflow);
        let kinds = EventKindMask::CREATE | EventKindMask::REMOVE | EventKindMask::MODIFY_NAME;
        let watcher = RecommendedWatcher::new(
            move |event: notify::Result<Event>| {
                if matches!(send.try_send(event), Err(TrySendError::Full(_))) {
                    missed.store(true, Ordering::Release);
                }
            },
            Config::default().with_event_kinds(kinds),
        )
        .ok();
        Self {
            watcher,
            events,
            overflow,
            volumes: BTreeMap::new(),
            watching: Roots::new(),
        }
    }

    fn probe(&mut self, db: &mut Connection, roots: &Roots, queue: &mut Queue) -> Result<bool> {
        let mut changed = false;
        let known: Roots = self
            .volumes
            .keys()
            .cloned()
            .chain(roots.iter().cloned())
            .collect();
        for root in known {
            let path = Path::new(&root);
            let serial = if roots.contains(&root) {
                windows::volume_serial(path)
            } else {
                None
            };
            let old = self.volumes.get(&root).copied();
            if old != serial {
                if self.watching.remove(&root) {
                    if let Some(w) = self.watcher.as_mut() {
                        let _ = w.unwatch(path);
                    }
                }
                queue.drop_root(path);
                if let Some(serial) = serial {
                    let tx = db.transaction()?;
                    catalog::mount(&tx, &root, serial)?;
                    tx.commit()?;
                    self.volumes.insert(root.clone(), serial);
                    queue.add(path.into(), true, false);
                } else {
                    self.volumes.remove(&root);
                    db.execute("UPDATE roots SET online=0 WHERE root=?1", [&root])?;
                }
                changed = true;
            }
            if serial.is_some() && !self.watching.contains(&root) {
                if let Some(w) = self.watcher.as_mut() {
                    if w.watch(path, RecursiveMode::Recursive).is_ok() {
                        self.watching.insert(root.clone());
                        queue.add(path.into(), true, false);
                    }
                }
            }
        }
        Ok(changed)
    }

    fn all(&self, queue: &mut Queue) {
        for root in self.volumes.keys() {
            queue.add(PathBuf::from(root), true, false);
        }
    }

    fn changes(&mut self, db: &Connection, exclude: &Path, queue: &mut Queue) -> Result<()> {
        let mut rescan = self.overflow.swap(false, Ordering::AcqRel);
        let mut reset = Roots::new();
        let mut parents = HashSet::new();
        let mut trees = HashSet::new();
        for event in self.events.try_iter().take(1024) {
            let e = match event {
                Ok(e) if !e.need_rescan() && !e.paths.is_empty() => e,
                Err(err) => {
                    for root in &self.watching {
                        if err.paths.is_empty() || err.paths.iter().any(|p| p.starts_with(root)) {
                            reset.insert(root.clone());
                        }
                    }
                    rescan = true;
                    continue;
                }
                _ => {
                    rescan = true;
                    continue;
                }
            };
            for path in e.paths {
                if path.starts_with(exclude) || !self.volumes.keys().any(|s| path.starts_with(s)) {
                    continue;
                }
                if let Some(p) = path.parent() {
                    parents.insert(p.to_owned());
                }
                if matches!(
                    e.kind,
                    EventKind::Create(_) | EventKind::Modify(ModifyKind::Name(_))
                ) {
                    trees.insert(path);
                }
            }
        }
        for root in reset {
            self.watching.remove(&root);
            if let Some(w) = self.watcher.as_mut() {
                let _ = w.unwatch(Path::new(&root));
            }
        }
        if rescan {
            self.all(queue);
        }
        for p in parents {
            if let Some(existing) = catalog::nearest_folder(db, &p)? {
                queue.add(existing, false, true);
            }
        }
        // A directory can be replaced at the same path between two notifications.
        for p in trees {
            if p.is_dir() && catalog::nearest_folder(db, &p)?.as_deref() == Some(p.as_path()) {
                queue.add(p, true, true);
            }
        }
        Ok(())
    }
}

fn group_number(n: u64) -> String {
    let s = n.to_string();
    let mut result = String::new();
    for (i, c) in s.chars().enumerate() {
        if i > 0 && (s.len() - i).is_multiple_of(3) {
            result.push(',');
        }
        result.push(c);
    }
    result
}

fn index_loop(
    mut db: Connection,
    exclude: PathBuf,
    commands: Receiver<Command>,
    report: &Report,
) -> Result<()> {
    let mut roots = catalog::selected(&db)?;
    let mut monitor = Monitor::new();
    let mut queue = Queue::default();
    let mut revision = 0;
    let mut skipped = 0usize;
    let mut probe_at = Instant::now();
    let mut report_at = Instant::now();
    let mut sweep_at = Instant::now() + Duration::from_secs(4 * 3600);
    let mut fallback_at = Instant::now() + Duration::from_secs(60);
    let mut previous = String::new();
    let mut last_revision = u64::MAX;
    let mut pending = None;
    loop {
        for cmd in pending.take().into_iter().chain(commands.try_iter()) {
            match cmd {
                Command::Stop => return Ok(()),
                Command::Select(new) => {
                    let tx = db.transaction()?;
                    catalog::set_selection(&tx, &new)?;
                    tx.commit()?;
                    roots = new;
                    probe_at = Instant::now();
                    report_at = Instant::now();
                    revision += 1;
                    skipped = 0;
                }
                Command::Rescan => {
                    monitor.all(&mut queue);
                    probe_at = Instant::now();
                    skipped = 0;
                    report_at = Instant::now();
                }
            }
        }
        let now = Instant::now();
        if now >= probe_at {
            if monitor.probe(&mut db, &roots, &mut queue)? {
                revision += 1;
                report_at = now;
            }
            probe_at = now + Duration::from_secs(8);
        }
        monitor.changes(&db, &exclude, &mut queue)?;
        if queue.order.is_empty() {
            if now >= sweep_at {
                monitor.all(&mut queue);
                skipped = 0;
                sweep_at = now + Duration::from_secs(4 * 3600);
            }
            if now >= fallback_at {
                for root in monitor
                    .volumes
                    .keys()
                    .filter(|r| !monitor.watching.contains(*r))
                {
                    queue.add(PathBuf::from(root), true, false);
                }
                fallback_at = now + Duration::from_secs(60);
            }
        }
        if now >= report_at {
            let n = catalog::total(&db)?;
            let count = format!(
                "{} {}",
                group_number(n),
                if n == 1 { "item" } else { "items" }
            );
            let mut status = if roots.is_empty() {
                "Choose drives to start indexing".into()
            } else if let Some(path) = queue.order.front() {
                let drive = path.ancestors().last().unwrap_or(path);
                format!("Indexing {}  ·  {count}", drive.display())
            } else if monitor.volumes.is_empty() {
                "Waiting for selected drives".into()
            } else if monitor.watching.len() == monitor.volumes.len() {
                format!(
                    "Watching {}  ·  {count}",
                    monitor
                        .watching
                        .iter()
                        .map(|r| r.trim_end_matches('\\'))
                        .collect::<Vec<_>>()
                        .join(", ")
                )
            } else {
                format!("Index ready  ·  {count}  ·  periodic refresh on unwatched drives")
            };
            let offline = roots.len().saturating_sub(monitor.volumes.len());
            if offline > 0 {
                status.push_str(&format!("  ·  {offline} offline"));
            }
            if skipped > 0 {
                status.push_str(&format!("  ·  {skipped} unreadable"));
            }
            if previous != status || last_revision != revision {
                previous = status.clone();
                last_revision = revision;
                report(Update::Status(status, revision));
            }
            report_at = now + Duration::from_millis(500);
        }
        if queue.order.is_empty() {
            match commands.recv_timeout(Duration::from_millis(250)) {
                Ok(cmd) => pending = Some(cmd),
                Err(mpsc::RecvTimeoutError::Disconnected) => return Ok(()),
                Err(mpsc::RecvTimeoutError::Timeout) => {}
            }
            continue;
        }
        let tx = db.transaction()?;
        let start = Instant::now();
        let mut changed = false;
        for _ in 0..48 {
            let Some((path, deep)) = queue.pop() else {
                break;
            };
            let scan = catalog::scan_directory(&tx, &path, deep, &exclude)?;
            changed |= scan.changed;
            skipped = skipped.saturating_add(scan.skipped);
            for p in scan.children {
                queue.add(p, true, false);
            }
            if start.elapsed() >= Duration::from_millis(100) {
                break;
            }
        }
        tx.commit()?;
        if changed {
            revision += 1;
        }
        if queue.order.is_empty() {
            report_at = Instant::now();
        }
    }
}
