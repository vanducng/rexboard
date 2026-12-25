use std::collections::{BTreeMap, BTreeSet};
use std::io::{BufRead, BufReader, Write};
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::{UnixListener, UnixStream};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender, SyncSender, TrySendError};
use std::sync::{Arc, Mutex, PoisonError};
use std::thread;
use std::time::{Duration, Instant};

use serde::Deserialize;
use serde_json::{Value, json};

use crate::board::{Board, Group, Memory, Row};
use crate::collector::{self, Collector, HostEvent, HostId, Servers, Step};
use crate::error::{Error, Result};
use crate::event::Event;
use crate::extension::runner::Report;
use crate::extension::running::Running;
use crate::favorites::{self, Favorites};
use crate::harness::{
    self,
    usage::{self, Usage},
};
use crate::letters::{self, Letters};
use crate::marks::Marks;
use crate::state::{self, Lock, Paths, Record};
use crate::{interrupted, rex, stop_on_signals};

pub const VERSION: u64 = 1;

/// This build's version. Debug builds take REXBOARD_TEST_VERSION, so tests can stand up an
/// older or newer serve without a second build.
pub fn version() -> String {
    if cfg!(debug_assertions)
        && let Ok(version) = std::env::var("REXBOARD_TEST_VERSION")
    {
        return version;
    }
    env!("CARGO_PKG_VERSION").to_owned()
}
const DEBOUNCE: Duration = Duration::from_millis(100);
const SAVE_EVERY: Duration = Duration::from_secs(1);
const HEARTBEAT: Duration = Duration::from_secs(1);
const SUBSCRIBER_BUFFER: usize = 4;
const RESCAN: Duration = Duration::from_secs(300);

/// Debug builds take `var` in seconds, so a test can see a timer without waiting for it.
fn timer(var: &str, default: Duration) -> Duration {
    if cfg!(debug_assertions)
        && let Some(secs) = std::env::var(var).ok().and_then(|secs| secs.parse().ok())
    {
        return Duration::from_secs(secs);
    }
    default
}

fn rescan_every() -> Duration {
    timer("REXBOARD_TEST_RESCAN_SECS", RESCAN)
}

/// Every request answered from the board waits this long at most for every host's first
/// snapshot after serve starts.
const READY_WITHIN: Duration = Duration::from_secs(5);

fn ready_within() -> Duration {
    timer("REXBOARD_TEST_READY_WITHIN_SECS", READY_WITHIN)
}

#[derive(Debug, Clone, Copy, Deserialize)]
#[serde(rename_all = "snake_case")]
enum LetterOp {
    Set,
    Clear,
    Ls,
    Find,
}

#[derive(Debug, Deserialize)]
#[serde(tag = "cmd", rename_all = "snake_case")]
enum Request {
    Rows,
    Subscribe,
    Seen {
        key: String,
        /// Set by a jump, so `next` outside a pane starts after the pane it went to.
        #[serde(default)]
        jump: bool,
    },
    Next {
        after: Option<String>,
        #[serde(default)]
        back: bool,
        /// The marked rows, not NEEDS YOU.
        #[serde(default)]
        marked: bool,
        /// With `marked`, only the rows this source marked; none or `any` for every one.
        #[serde(default)]
        source: Option<String>,
    },
    /// `*`: a pane, by its labels, becomes a favorite or stops being one.
    Favorite {
        host: String,
        session: String,
        tab: String,
        pane: String,
        on: bool,
    },
    /// The pane the jump before the last one went to, for `jump -`.
    Back,
    /// Letter marks: give a pane (`key`, or a block id) `letter`, free a letter or the pane's, list
    /// them, or find the row a letter's pane is.
    Letter {
        op: LetterOp,
        letter: Option<char>,
        key: Option<String>,
    },
    /// The resident board `owner` (its pid) shows these rows, by key, as numbers 1, 2, 3…; no
    /// keys means it shows none any more.
    Numbers {
        owner: i32,
        keys: Option<Vec<String>>,
    },
    /// The row the board shows as number `n`, and how many it shows.
    Shown {
        n: usize,
    },
    Stop,
    /// Which rexboard this serve is, so a newer client can replace it.
    Version,
}

enum Msg {
    Host(HostId, HostEvent),
    Ext(Report),
    /// Each local row's usage, by row key, as the usage files say now.
    Usage(BTreeMap<String, Usage>),
    Hosts(Vec<String>),
    Request(Request, SyncSender<String>),
}

/// Runs serve in this process until `stop`, SIGINT or SIGTERM.
pub fn run() -> Result<()> {
    let paths = Paths::find()?;
    crate::log::date_if_stderr_is(&paths.log());
    paths.create()?;
    let Some((mut lock, previous)) = Lock::take(&paths.lock())? else {
        return Err(Error::ServeRunning(format!(
            "serve is already running (lock {})",
            paths.lock().display()
        )));
    };
    // Recorded before anything slow, so serve --stop never finds an old pid under a held lock.
    lock.write(&Record {
        pid: std::process::id() as i32,
        ..Record::default()
    })?;
    paths.tighten();
    if !previous.rex.is_empty() && paths.socket.exists() {
        eprintln!("serve {} ended without stopping", previous.pid);
    }
    state::sweep(&previous);
    state::roll(&paths.transitions());
    let rex_path = rex::locate()?.display().to_string();
    let record = |children: Vec<i32>| Record {
        pid: std::process::id() as i32,
        rex: rex_path.clone(),
        children,
    };
    lock.write(&record(Vec::new()))?;
    let _ = std::fs::remove_file(&paths.socket);
    let listener = {
        let _guard = rex::fd_guard();
        UnixListener::bind(&paths.socket)
    }
    .map_err(|err| Error::serve(format!("could not bind {}: {err}", paths.socket.display())))?;
    std::fs::set_permissions(&paths.socket, std::fs::Permissions::from_mode(0o600))?;
    listener.set_nonblocking(true)?;
    stop_on_signals();
    eprintln!(
        "serve {} listening on {}",
        std::process::id(),
        paths.socket.display()
    );

    if cfg!(debug_assertions) && std::env::var_os("REXBOARD_TEST_PANIC").is_some() {
        let _ = thread::spawn(|| panic!("asked to by a test\nand on a second line")).join();
    }

    let (tx, rx) = mpsc::channel();
    let accept_tx = tx.clone();
    thread::spawn(move || accept(&listener, &accept_tx));
    let mut reducer = Reducer::new(state::load(&paths.state()), tx);
    reducer.rescan_now();
    let result = reducer.run(&rx, &paths, &mut lock, &record);
    drop(reducer);
    let _ = std::fs::remove_file(&paths.socket);
    let _ = lock.write(&record(Vec::new()));
    eprintln!("serve {} stopped", std::process::id());
    result
}

fn accept(listener: &UnixListener, tx: &Sender<Msg>) {
    loop {
        // Polled so the fd lock is held per attempt, never across a blocking accept.
        let accepted = {
            let _guard = rex::fd_guard();
            listener.accept()
        };
        match accepted {
            Ok((stream, _)) => {
                let tx = tx.clone();
                thread::spawn(move || connection(stream, &tx));
            }
            Err(err) if err.kind() == std::io::ErrorKind::WouldBlock => {
                thread::sleep(Duration::from_millis(20));
            }
            Err(err) => {
                eprintln!("serve: accept failed: {err}");
                thread::sleep(Duration::from_millis(200));
            }
        }
    }
}

fn connection(stream: UnixStream, tx: &Sender<Msg>) {
    let _ = stream.set_nonblocking(false);
    let Ok(mut out) = stream.try_clone() else {
        return;
    };
    for line in BufReader::new(stream).lines() {
        let Ok(line) = line else { return };
        if line.trim().is_empty() {
            continue;
        }
        let request = match serde_json::from_str::<Request>(&line) {
            Ok(request) => request,
            Err(err) => {
                let reply = error_line("USAGE", &format!("bad request: {err}"));
                if out.write_all(format!("{reply}\n").as_bytes()).is_err() {
                    return;
                }
                continue;
            }
        };
        if matches!(request, Request::Version) {
            let reply = json!({ "v": VERSION, "rexboard": version() });
            if out.write_all(format!("{reply}\n").as_bytes()).is_err() {
                return;
            }
            continue;
        }
        let streaming = matches!(request, Request::Subscribe);
        // Bounded: a subscriber that stops reading loses lines instead of growing serve.
        let (reply_tx, reply_rx) = mpsc::sync_channel(SUBSCRIBER_BUFFER);
        if tx.send(Msg::Request(request, reply_tx)).is_err() {
            return;
        }
        for reply in reply_rx.iter() {
            // One write per line: serve may exit right after a stop reply, and a client must
            // never see the JSON without its newline.
            if out.write_all(format!("{reply}\n").as_bytes()).is_err() {
                return;
            }
            if !streaming {
                break;
            }
        }
        if streaming {
            return;
        }
    }
}

/// What a resident board shows: the key of each row from number 1, and when it said so.
struct Numbering {
    owner: i32,
    keys: Vec<String>,
    drawn: Instant,
}

/// Whether a process with this pid is running.
fn alive(pid: i32) -> bool {
    pid > 0
        && (unsafe { libc::kill(pid, 0) } == 0
            || std::io::Error::last_os_error().raw_os_error() == Some(libc::EPERM))
}

fn error_line(code: &str, message: &str) -> Value {
    json!({ "v": VERSION, "error": { "code": code, "message": message } })
}

/// Why a host is down, as kept and sent with every rows line: cut as the log cuts a bad line,
/// since a dying observer's last stderr line can be any length.
fn capped(reason: &str) -> String {
    reason.chars().take(500).collect()
}

struct Reducer {
    board: Board,
    memory: BTreeMap<String, Memory>,
    collectors: BTreeMap<HostId, Collector>,
    servers: Servers,
    marks_awaiting: BTreeMap<HostId, BTreeMap<String, Memory>>,
    told: BTreeSet<String>,
    hosts: BTreeMap<HostId, &'static str>,
    /// Why a host is down or stopped, until it is up again.
    host_errors: BTreeMap<HostId, String>,
    restored: BTreeSet<HostId>,
    host_tx: Sender<(HostId, HostEvent)>,
    tx: Sender<Msg>,
    subscribers: Subscribers,
    /// Requests that need every host's first snapshot, answered once it is in.
    waiting: Vec<(Request, SyncSender<String>)>,
    started: Instant,
    announced: bool,
    rows_cache: Option<String>,
    /// `frame()` as subscribers last got it.
    framed: Value,
    suspects: BTreeSet<(String, String)>,
    /// The keys the last two jumps went to, older first, kept in state.json.
    jumps: Vec<String>,
    /// What each resident board shows, by its pid. Held in memory only: a number means something
    /// while a board shows it, so it goes with the board, and with serve.
    numbering: Vec<Numbering>,
    rows_due: Option<Instant>,
    save_due: Option<Instant>,
    extensions: Running,
    /// `[models]` from config.toml, read again with the extensions.
    models: BTreeMap<String, String>,
    /// `[[mark]]` from config.toml, read again with the extensions, and the rules already named
    /// in the log as skipped.
    marks: Marks,
    /// `[hosts] exclude` from the last config.toml that read; a bad file keeps it.
    exclude: Vec<String>,
    /// Why config.toml could not be read, until a read succeeds.
    config_bad: Option<crate::config::Bad>,
    /// A config.toml has read well at least once since serve started.
    config_read: bool,
    mark_warned: BTreeSet<String>,
    /// The `*` marks from favorites.json, read again with the extensions, and why the file could
    /// not be read, until it can.
    favorites: Favorites,
    favorites_bad: Option<String>,
    /// The letters from letters.json, kept the same way.
    letters: Letters,
    letters_bad: Option<String>,
    usage: BTreeMap<String, Usage>,
    /// The local rows the usage watcher joins its files to.
    usage_panes: Arc<Mutex<Option<Vec<UsagePane>>>>,
}

/// A row on serve's own host: its usage file is named for its block, or for the tmux pane its
/// tmux client shows.
#[derive(Clone)]
struct UsagePane {
    row: String,
    block: String,
    /// The foreground process, which may be a tmux client or a wrapper around one.
    front: Option<u32>,
    /// None too while the host is down, since what was in front then may not be now.
    process: Option<String>,
}

impl UsagePane {
    /// Whether tmux itself is in front, so the pane's own block is not what it shows.
    fn is_tmux(&self) -> bool {
        self.front.is_some() && self.process.as_deref() == Some("tmux")
    }

    /// Any program may be a wrapper around a tmux client, but for an agent itself.
    fn may_show_tmux(&self) -> bool {
        self.front.is_some() && harness::name_of(None, self.process.as_deref(), "").is_none()
    }
}

/// How often the usage files and tmux clients are read again.
const USAGE_EVERY: Duration = Duration::from_secs(2);

/// Reads the usage files off the reducer's thread, since joining a tmux seat lists the host's
/// processes and runs `tmux`, and sends each local row's usage whenever it is read. `panes` is
/// None until this host's first snapshot, and while it is, no file is removed.
fn watch_usage(
    state: std::path::PathBuf,
    panes: Arc<Mutex<Option<Vec<UsagePane>>>>,
    tx: Sender<Msg>,
) {
    thread::spawn(move || {
        let mut files = usage::Files::default();
        let mut shown: BTreeMap<u32, String> = BTreeMap::new();
        loop {
            thread::sleep(USAGE_EVERY);
            let known = panes.lock().unwrap_or_else(PoisonError::into_inner).clone();
            let first_snapshot = known.is_some();
            let panes = known.unwrap_or_default();
            let look = panes.iter().any(UsagePane::may_show_tmux) && usage::any_tmux(&state);
            let procs = look.then(usage::Procs::read).flatten();
            let clients: Vec<Option<u32>> = panes
                .iter()
                .map(|pane| procs.as_ref()?.client(pane.front?))
                .collect();
            let asked: Vec<u32> = clients.iter().flatten().copied().collect();
            let live = usage::Live {
                blocks: panes.iter().map(|pane| pane.block.clone()).collect(),
                tmux: procs.map(|procs| usage::Tmux::ask(procs, &asked)),
            };
            if let Some(tmux) = &live.tmux {
                // A client whose server did not answer this time still shows what it did.
                shown.retain(|client, _| asked.contains(client));
                shown.extend(tmux.shown.clone());
            }
            let kept = files.read(&state, first_snapshot.then_some(&live), chrono::Utc::now());
            let by_row = panes
                .iter()
                .zip(clients)
                .filter_map(|(pane, client)| {
                    let usage = match client {
                        Some(client) => kept.get(shown.get(&client)?),
                        None if pane.is_tmux() => None,
                        None => kept.get(&pane.block),
                    };
                    Some((pane.row.clone(), usage?.clone()))
                })
                .collect();
            if tx.send(Msg::Usage(by_row)).is_err() {
                return;
            }
        }
    });
}

impl Reducer {
    fn new(saved: state::Saved, tx: Sender<Msg>) -> Self {
        let (host_tx, host_rx) = mpsc::channel::<(HostId, HostEvent)>();
        let forward = tx.clone();
        thread::spawn(move || {
            for (host, event) in host_rx {
                if forward.send(Msg::Host(host, event)).is_err() {
                    return;
                }
            }
        });
        let (ext_tx, ext_rx) = mpsc::channel::<Report>();
        let forward = tx.clone();
        thread::spawn(move || {
            for report in ext_rx {
                if forward.send(Msg::Ext(report)).is_err() {
                    return;
                }
            }
        });
        Self {
            board: Board::default(),
            memory: saved.panes,
            collectors: BTreeMap::new(),
            servers: Servers::default(),
            marks_awaiting: BTreeMap::new(),
            told: BTreeSet::new(),
            hosts: BTreeMap::new(),
            host_errors: BTreeMap::new(),
            restored: BTreeSet::new(),
            host_tx,
            tx,
            subscribers: Subscribers::default(),
            waiting: Vec::new(),
            started: Instant::now(),
            announced: false,
            rows_cache: None,
            framed: Value::Null,
            suspects: BTreeSet::new(),
            jumps: saved.jumps,
            numbering: Vec::new(),
            rows_due: None,
            save_due: None,
            extensions: Running::new(ext_tx),
            models: BTreeMap::new(),
            marks: Marks::default(),
            exclude: Vec::new(),
            config_bad: None,
            config_read: false,
            mark_warned: BTreeSet::new(),
            favorites: Favorites::default(),
            favorites_bad: None,
            letters: Letters::default(),
            letters_bad: None,
            usage: BTreeMap::new(),
            usage_panes: Arc::default(),
        }
    }

    fn run(
        &mut self,
        rx: &Receiver<Msg>,
        paths: &Paths,
        lock: &mut Lock,
        record: &dyn Fn(Vec<i32>) -> Record,
    ) -> Result<()> {
        let mut beat = Instant::now();
        let mut rescanned = Instant::now();
        let mut children = Vec::new();
        watch_usage(
            paths.dir.clone(),
            Arc::clone(&self.usage_panes),
            self.tx.clone(),
        );
        while !interrupted() {
            let now = Instant::now();
            if self.rows_due.is_some_and(|due| now >= due) {
                self.rows_due = None;
                self.extensions
                    .set_rows(&self.board.rows(chrono::Utc::now()));
                self.subscribers.owe_all();
            }
            if self.subscribers.owed() {
                // Serialized once per change, not on every pass while a reader is owed rows.
                if self.rows_cache.is_none() {
                    self.framed = self.frame();
                    self.rows_cache = Some(self.rows_line().to_string());
                }
                let line = self.rows_cache.as_deref().unwrap_or_default();
                self.subscribers.pay(line);
            }
            if self.save_due.is_some_and(|due| now >= due) {
                self.save_due = None;
                if let Err(err) = state::save(&paths.state(), &self.memory_to_save(), &self.jumps) {
                    eprintln!("serve: could not save state: {err}");
                }
            }
            if now.duration_since(beat) >= HEARTBEAT {
                beat = now;
                // A working report goes suspect with time alone, with no event to say so.
                let suspects = self.board.suspects(chrono::Utc::now());
                if suspects != self.suspects {
                    self.suspects = suspects;
                    self.rows_changed();
                }
                self.check_frame();
                let line = json!({ "v": VERSION, "heartbeat": true }).to_string();
                self.subscribers.heartbeat(&line);
                *self
                    .usage_panes
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner) =
                    self.restored.contains("local").then(|| self.local_panes());
                let pids: Vec<i32> = self
                    .collectors
                    .values()
                    .map(Collector::pid)
                    .filter(|&p| p > 0)
                    .collect();
                if pids != children {
                    children = pids;
                    lock.write(&record(children.clone()))?;
                }
            }
            if now.duration_since(rescanned) >= rescan_every() {
                rescanned = now;
                self.rescan();
            }
            self.drain_ready();
            let msg = match rx.recv_timeout(Duration::from_millis(50)) {
                Ok(msg) => msg,
                Err(RecvTimeoutError::Timeout) => continue,
                Err(RecvTimeoutError::Disconnected) => break,
            };
            match msg {
                Msg::Host(host, event) => self.host_event(&host, &event, paths),
                Msg::Ext(report) => self.ext_report(report, paths),
                Msg::Usage(usage) => {
                    if usage != self.usage {
                        self.usage = usage;
                        self.rows_changed();
                    }
                }
                Msg::Hosts(labels) => self.set_hosts(&labels),
                Msg::Request(Request::Stop, reply) => {
                    offer(&reply, &json!({ "v": VERSION, "ok": true }).to_string());
                    break;
                }
                Msg::Request(request, reply) => self.request(request, reply),
            }
        }
        state::save(&paths.state(), &self.memory_to_save(), &self.jumps)
    }

    /// The board's memory, plus what was loaded for hosts whose first snapshot has not come,
    /// so a host offline for a whole run keeps its seen and since for the next one.
    fn memory_to_save(&self) -> BTreeMap<String, Memory> {
        let mut memory: BTreeMap<String, Memory> = self
            .memory
            .iter()
            .filter(|(key, _)| {
                key.split_once('/')
                    .is_none_or(|(host, _)| !self.restored.contains(host))
            })
            .map(|(key, m)| (key.clone(), m.clone()))
            .collect();
        memory.extend(self.board.memory());
        memory
    }

    fn rescan_now(&mut self) {
        self.sync_extensions();
        self.sync_favorites();
        self.sync_letters();
        match collector::hosts_without(&self.exclude) {
            Ok(labels) => self.set_hosts(&labels),
            Err(err) => {
                eprintln!("serve: rex hosts failed, watching this host only: {err}");
                self.set_hosts(&[]);
            }
        }
    }

    /// `rex hosts` can be slow over the network, so later scans run off the reducer thread.
    fn rescan(&mut self) {
        self.sync_extensions();
        self.sync_favorites();
        self.sync_letters();
        let tx = self.tx.clone();
        let exclude = self.exclude.clone();
        thread::spawn(move || match collector::hosts_without(&exclude) {
            Ok(labels) => {
                let _ = tx.send(Msg::Hosts(labels));
            }
            Err(err) => eprintln!("serve: rex hosts failed, keeping the current hosts: {err}"),
        });
    }

    fn set_hosts(&mut self, labels: &[String]) {
        self.rows_cache = None;
        let mut want: Vec<HostId> = vec!["local".into()];
        want.extend(labels.iter().cloned());
        let gone: Vec<HostId> = self
            .collectors
            .keys()
            .filter(|h| !want.contains(h))
            .cloned()
            .collect();
        for host in gone {
            self.collectors.remove(&host);
            self.hosts.remove(&host);
            self.host_errors.remove(&host);
            self.marks_awaiting.remove(&host);
            let step = Step {
                forget: vec![host.clone()],
                restart: self.servers.remove(&host),
                ..Step::default()
            };
            self.apply_step(&step, &step.restart);
            self.rows_changed();
        }
        for host in want {
            if !self.collectors.contains_key(&host) {
                self.collectors
                    .insert(host.clone(), Collector::of(&host, self.host_tx.clone()));
                self.hosts.insert(host, "starting");
            }
        }
    }

    fn host_event(&mut self, host: &str, event: &HostEvent, paths: &Paths) {
        // A title worth sending clears it in rows_changed; a spinner's frame must not, or a reader
        // that stalled has every row built again for each one.
        if !matches!(event, HostEvent::Event(Event::Title { .. }, _)) {
            self.rows_cache = None;
        }
        if !self.hosts.contains_key(host) || self.hosts[host] == "stopped" {
            return;
        }
        let step = self.servers.take(host, event);
        let to = self.servers.shown_as(host).unwrap_or(host).to_owned();
        let mut changed = self.apply_step(&step, std::slice::from_ref(&to));
        if to != host
            && let Some(marks) = self.marks_awaiting.remove(&to)
        {
            changed.extend(self.board.restore(&to, &marks));
        }
        if !step.skip {
            changed.extend(match event {
                HostEvent::Failed(err) => self.stop_host(host, err),
                event => match self.board.apply(host, event, chrono::Utc::now()) {
                    Ok(mut changed) => {
                        self.note_host(host, event, &mut changed);
                        changed
                    }
                    Err(err) => {
                        if let Some(collector) = self.collectors.get(host) {
                            collector.restart(host, &err, event);
                        }
                        Vec::new()
                    }
                },
            });
        }
        for warning in self.board.take_warnings() {
            eprintln!("{warning}");
        }
        if let Err(err) = state::append(&paths.transitions(), &self.board.take_transitions()) {
            eprintln!("serve: could not append transitions: {err}");
        }
        if !changed.is_empty() || !step.hid.is_empty() || !step.restart.is_empty() {
            self.rows_changed();
        }
    }

    fn apply_step(&mut self, step: &Step, to: &[HostId]) -> Vec<(String, String)> {
        let mut changed = Vec::new();
        for name in &step.forget {
            for to in to {
                self.move_marks(name, to);
            }
            changed.extend(self.board.forget(name));
        }
        for (name, first) in &step.hid {
            // What was saved for it before it was hidden is older than what will move to it.
            self.restored.insert(name.clone());
            self.hosts.insert(name.clone(), "up");
            self.host_errors
                .insert(name.clone(), format!("same Rex server as {first}"));
            let said = format!("{name} reaches the same Rex server as {first}");
            if self.told.insert(said.clone()) {
                eprintln!("serve: {said}; its panes show under {first}");
            }
        }
        for name in &step.restart {
            self.host_errors.remove(name);
            self.collectors
                .insert(name.clone(), Collector::of(name, self.host_tx.clone()));
        }
        changed
    }

    fn move_marks(&mut self, from: &str, to: &str) {
        let marks = self.board.memory().into_iter().filter_map(|(key, marks)| {
            let block = key.strip_prefix(from)?.strip_prefix('/')?;
            Some((format!("{to}/{block}"), marks))
        });
        self.marks_awaiting
            .entry(to.to_owned())
            .or_default()
            .extend(marks);
    }

    fn names_besides(&self, host: &str) -> Vec<String> {
        let others = self.servers.others(host).into_iter();
        others.map(|(name, _)| name).collect()
    }

    fn also_named(&self) -> BTreeMap<&str, Vec<String>> {
        let hosts = self.hosts.keys();
        hosts
            .map(|host| (host.as_str(), self.names_besides(host)))
            .filter(|(_, others)| !others.is_empty())
            .collect()
    }

    fn other_ids(&self, id: &favorites::Id) -> Vec<favorites::Id> {
        let others = self.names_besides(&id.host).into_iter();
        others
            .map(|host| favorites::Id { host, ..id.clone() })
            .collect()
    }

    fn ids_elsewhere(&self, row: &Row) -> Vec<favorites::Id> {
        let own = favorites::Id::of(row);
        own.map(|id| self.other_ids(&id)).unwrap_or_default()
    }

    fn position_under_any_name(&self, rows: &[Row], id: &str) -> Option<usize> {
        rows.iter()
            .position(|row| row.key == id || row.pane.block_id == id)
            .or_else(|| {
                let (host, block) = id.split_once('/')?;
                let others = self.names_besides(host);
                rows.iter()
                    .position(|row| row.pane.block_id == block && others.contains(&row.pane.host))
            })
    }

    /// A host's state from an event the board took: down, or up on a snapshot, restoring its
    /// remembered rows on the first one.
    fn note_host(&mut self, host: &str, event: &HostEvent, changed: &mut Vec<(String, String)>) {
        match event {
            HostEvent::Down { reason, .. } => {
                self.hosts.insert(host.to_owned(), "down");
                self.host_errors.insert(host.to_owned(), capped(reason));
            }
            HostEvent::Event(Event::Snapshot { .. }, _) => {
                let first = self.restored.insert(host.to_owned());
                let moved = self.marks_awaiting.remove(host);
                // Before serve is ready nothing was on a board, so a name's own saved marks stand.
                match moved.filter(|marks| !marks.is_empty() && (!first || self.announced)) {
                    Some(marks) => changed.extend(self.board.restore(host, &marks)),
                    None if first => changed.extend(self.board.restore(host, &self.memory)),
                    None => {}
                }
                self.hosts.insert(host.to_owned(), "up");
                self.host_errors.remove(host);
            }
            _ => {}
        }
    }

    fn stop_host(&mut self, host: &str, err: &Error) -> Vec<(String, String)> {
        eprintln!("warning: {host} stopped and will not restart: {err}");
        self.hosts.insert(host.to_owned(), "stopped");
        self.host_errors
            .insert(host.to_owned(), capped(&err.to_string()));
        self.board.mark_stale(host)
    }

    /// Re-reads favorites.json, so a hand edit shows, after keeping the entries of the panes on the
    /// board from aging out; a file that cannot be read means none, said once.
    fn sync_favorites(&mut self) {
        let Ok(paths) = Paths::find() else { return };
        let now = chrono::Utc::now();
        let live = self.live_ids(now);
        if let Err(why) = favorites::touch(&paths.favorites(), &live, now.timestamp()) {
            eprintln!("warning: favorites: {why}");
        }
        let (favorites, bad) = Favorites::load(&paths.favorites());
        if bad != self.favorites_bad {
            if let Some(why) = &bad {
                eprintln!("warning: favorites: {why}; no favorites until it reads again");
            }
            self.favorites_bad = bad;
        }
        if favorites != self.favorites {
            self.favorites = favorites;
            self.rows_changed();
        }
    }

    /// Re-reads letters.json as `sync_favorites` does favorites.json.
    fn sync_letters(&mut self) {
        let Ok(paths) = Paths::find() else { return };
        let now = chrono::Utc::now();
        let live = self.live_ids(now);
        if let Err(why) = letters::touch(&paths.letters(), &live, now.timestamp()) {
            eprintln!("warning: letters: {why}");
        }
        let (letters, bad) = Letters::load(&paths.letters());
        if bad != self.letters_bad {
            if let Some(why) = &bad {
                eprintln!("warning: letters: {why}; no letters until it reads again");
            }
            self.letters_bad = bad;
        }
        if letters != self.letters {
            self.letters = letters;
            self.rows_changed();
        }
    }

    fn live_ids(&self, now: chrono::DateTime<chrono::Utc>) -> Vec<favorites::Id> {
        let rows = self.board.rows(now);
        let own = rows.iter().filter_map(favorites::Id::of);
        own.flat_map(|id| {
            let mut ids = self.other_ids(&id);
            ids.push(id);
            ids
        })
        .collect()
    }

    /// Marks the rows the rules, the extensions, the user's `*` mark and the letters they gave:
    /// `config` first, then `favorite`, and `letter` last among the sources.
    fn mark(&self, rows: &mut [Row]) {
        self.marks.apply(rows, |host| self.names_besides(host));
        self.favorites.apply(rows);
        for row in rows.iter_mut() {
            let elsewhere = self.ids_elsewhere(row);
            if !row.marked_by.iter().any(|by| by == favorites::FAVORITE)
                && elsewhere.iter().any(|id| self.favorites.contains(id))
            {
                row.marked_by.push(favorites::FAVORITE.into());
                row.marked = true;
            }
        }
        self.letters.apply(rows);
        for row in rows.iter_mut().filter(|row| row.letter.is_none()) {
            let elsewhere = self.ids_elsewhere(row);
            row.letter = elsewhere.iter().find_map(|id| self.letters.of(id));
            if row.letter.is_some() {
                row.marked_by.push(letters::LETTER.into());
                row.marked = true;
            }
        }
    }

    /// `mark set|clear|ls` and `jump @a`: what each says is in docs/cli.md.
    fn letter(&mut self, op: LetterOp, letter: Option<char>, key: Option<&str>) -> Value {
        let now = chrono::Utc::now();
        let mut rows = self.board.rows(now);
        self.mark(&mut rows);
        let at_key = key.map(|key| self.position_under_any_name(&rows, key).map(|at| &rows[at]));
        if letter.is_some_and(|letter| !letter.is_ascii_lowercase()) {
            return error_line("USAGE", "a mark is a letter from a to z");
        }
        let row_of = |id: &favorites::Id| {
            rows.iter().find(|row| {
                favorites::Id::of(row).as_ref() == Some(id) || self.ids_elsewhere(row).contains(id)
            })
        };
        let no_holder = |letter: char| {
            error_line(
                "NO_MARK",
                &format!("no pane holds mark {letter} · rexboard mark ls"),
            )
        };
        match (op, letter) {
            (LetterOp::Ls, _) => {
                let list: Vec<_> = self
                    .letters
                    .held()
                    .iter()
                    .map(|(letter, id)| {
                        let row = row_of(id);
                        json!({
                            "letter": letter.to_string(), "host": id.host, "session": id.session,
                            "tab": id.tab, "pane": id.pane, "on_board": row.is_some(),
                            "key": row.map(|row| row.key.clone()),
                        })
                    })
                    .collect();
                json!({ "v": VERSION, "letters": list })
            }
            (LetterOp::Find, Some(letter)) => match self.letters.pane(letter).map(row_of) {
                None => no_holder(letter),
                Some(Some(row)) => json!({ "v": VERSION, "row": row }),
                Some(None) => error_line(
                    "NO_MARK",
                    &format!("mark {letter}'s pane is not on the board · rexboard mark ls"),
                ),
            },
            (LetterOp::Set, Some(letter)) => {
                let Some(Some(row)) = at_key else {
                    return error_line(
                        "NOT_FOUND",
                        &format!("no pane {}", key.unwrap_or_default()),
                    );
                };
                let Some(id) = favorites::Id::of(row) else {
                    return error_line(
                        "USAGE",
                        "this pane has no label of its own; label it in Rex to give it a letter",
                    );
                };
                let key = row.key.clone();
                let elsewhere = self.other_ids(&id);
                let replaced: Vec<_> = elsewhere
                    .iter()
                    .filter_map(|name| self.letters.of(name))
                    .filter(|held| *held != letter)
                    .collect();
                match self.save_letter(now, |path, live| {
                    for held in replaced {
                        letters::clear(path, held, live, now.timestamp())?;
                    }
                    let moved = letters::set(path, letter, &id, live, now.timestamp())?;
                    Ok(moved.filter(|from| !elsewhere.contains(from)))
                }) {
                    Ok(moved) => json!({
                        "v": VERSION, "ok": true, "letter": letter.to_string(), "key": key,
                        "moved_from": moved.map(|id| id.pane),
                    }),
                    Err(reply) => reply,
                }
            }
            (LetterOp::Clear, named) => {
                let letter = named.or_else(|| {
                    let Some(Some(row)) = at_key else { return None };
                    row.letter
                });
                let Some(letter) = letter else {
                    return match at_key {
                        Some(Some(_)) => json!({ "v": VERSION, "ok": true, "cleared": null }),
                        Some(None) => {
                            error_line("NOT_FOUND", &format!("no pane {}", key.unwrap_or_default()))
                        }
                        None => error_line("USAGE", "which mark? a letter from a to z, or a key"),
                    };
                };
                if self.letters.pane(letter).is_none() {
                    return no_holder(letter);
                }
                match self.save_letter(now, |path, live| {
                    letters::clear(path, letter, live, now.timestamp())
                }) {
                    Ok(_) => json!({ "v": VERSION, "ok": true, "cleared": letter.to_string() }),
                    Err(reply) => reply,
                }
            }
            (_, None) => error_line("USAGE", "which mark? a letter from a to z"),
        }
    }

    /// Runs one change of letters.json, then reads it back and tells the boards.
    fn save_letter(
        &mut self,
        now: chrono::DateTime<chrono::Utc>,
        change: impl FnOnce(
            &std::path::Path,
            &[favorites::Id],
        ) -> std::result::Result<Option<favorites::Id>, String>,
    ) -> std::result::Result<Option<favorites::Id>, Value> {
        let Ok(paths) = Paths::find() else {
            return Err(error_line("ERROR", "no state dir"));
        };
        let live = self.live_ids(now);
        let done = change(&paths.letters(), &live).map_err(|why| {
            eprintln!("warning: letters: {why}");
            error_line("ERROR", &why)
        })?;
        let (letters, bad) = Letters::load(&paths.letters());
        self.letters = letters;
        self.letters_bad = bad;
        self.rows_changed();
        Ok(done)
    }

    /// `*`: makes the pane with these labels a favorite or not, in favorites.json, and says what
    /// else still marks it.
    fn favorite(&mut self, id: &favorites::Id, on: bool) -> Value {
        let now = chrono::Utc::now();
        let names_nothing = id.pane.is_empty()
            || (on
                && self.board.rows(now).iter().any(|row| {
                    let pane = &row.pane;
                    (
                        pane.host.as_str(),
                        pane.session.as_str(),
                        pane.tab.as_str(),
                        pane.pane.as_str(),
                    ) == (
                        id.host.as_str(),
                        id.session.as_str(),
                        id.tab.as_str(),
                        id.pane.as_str(),
                    ) && crate::output::generic(pane)
                }));
        if names_nothing {
            return error_line(
                "USAGE",
                "this pane has no label of its own; label it in Rex to favorite it",
            );
        }
        let Ok(paths) = Paths::find() else {
            return error_line("ERROR", "no state dir");
        };
        let live = self.live_ids(now);
        let mut names = vec![id.clone()];
        if !on {
            names.extend(self.other_ids(id));
        }
        for name in &names {
            if let Err(why) = favorites::set(&paths.favorites(), name, on, &live, now.timestamp()) {
                eprintln!("warning: favorites: {why}");
                return error_line("ERROR", &why);
            }
        }
        let (favorites, bad) = Favorites::load(&paths.favorites());
        self.favorites = favorites;
        self.favorites_bad = bad;
        self.rows_changed();
        let mut rows = self.board.rows(now);
        self.mark(&mut rows);
        let still: Vec<_> = rows
            .iter()
            .find(|row| favorites::Id::of(row).as_ref() == Some(id))
            .map(|row| {
                row.marked_by
                    .iter()
                    .filter(|s| *s != favorites::FAVORITE)
                    .cloned()
                    .collect()
            })
            .unwrap_or_default();
        json!({ "v": VERSION, "ok": true, "favorite": on, "still": still })
    }

    /// Re-reads the extensions, the model aliases and the mark rules; an extension that stopped takes its fields
    /// and status off the rows, since no later run of it will.
    fn sync_extensions(&mut self) {
        let now = chrono::Utc::now();
        let mut changed = false;
        let loaded = crate::config::try_load();
        let mut bad = loaded.as_ref().err().cloned();
        if let Some(bad) = &mut bad {
            bad.last_good = self.config_read;
        }
        if bad != self.config_bad {
            if let Some(bad) = &bad {
                eprintln!("warning: {}; {}", bad.why, bad.going_on());
            }
            self.config_bad = bad;
            changed = true;
        }
        if let Ok(config) = loaded {
            self.config_read = true;
            self.exclude = config.hosts.exclude.clone();
            changed |= std::mem::replace(&mut self.models, config.models) != self.models;
            let marks = Marks::new(config.mark.as_ref());
            for why in &marks.skipped {
                if self.mark_warned.insert(why.clone()) {
                    eprintln!("warning: config.toml {why}");
                }
            }
            changed |= std::mem::replace(&mut self.marks, marks) != self.marks;
        }
        for name in self.extensions.sync() {
            changed |= !self
                .board
                .extension(&name, &BTreeMap::new(), false, now)
                .is_empty();
        }
        if changed {
            self.rows_changed();
        }
    }

    /// An extension's run: its state for `ext ls` and the board, and its rows when it sent any.
    fn ext_report(&mut self, report: Report, paths: &Paths) {
        self.rows_cache = None;
        let Some(provides_status) = self.extensions.provides_status(&report.name) else {
            return;
        };
        let was = self
            .extensions
            .states
            .insert(report.name.clone(), report.state.clone());
        let flipped =
            was.is_none_or(|was| (was.ok, was.error) != (report.state.ok, report.state.error));
        let changed = report.results.is_some_and(|results| {
            let now = chrono::Utc::now();
            !self
                .board
                .extension(&report.name, &results, provides_status, now)
                .is_empty()
        });
        if let Err(err) = state::append(&paths.transitions(), &self.board.take_transitions()) {
            eprintln!("serve: could not append transitions: {err}");
        }
        if changed || flipped {
            self.rows_changed();
        }
    }

    fn rows_changed(&mut self) {
        self.rows_cache = None;
        let now = Instant::now();
        self.rows_due.get_or_insert(now + DEBOUNCE);
        self.save_due.get_or_insert(now + SAVE_EVERY);
    }

    /// Answers what parked while the board was still filling. Runs on every ready pass, not
    /// just the announce: a host rescan finds puts the board back to starting.
    fn drain_ready(&mut self) {
        if !self.ready() {
            return;
        }
        if !self.announced {
            // Subscribers that came before every host reported get rows now.
            self.announced = true;
            self.subscribers.owe_all();
        }
        for (request, reply) in std::mem::take(&mut self.waiting) {
            self.request(request, reply);
        }
    }

    /// Every host has sent its first snapshot or failed, or serve has waited long enough.
    fn ready(&self) -> bool {
        self.hosts.values().all(|state| *state != "starting")
            || self.started.elapsed() >= ready_within()
    }

    /// The rows on serve's own host, for the usage watcher.
    fn local_panes(&self) -> Vec<UsagePane> {
        let up = self.hosts.get("local") == Some(&"up");
        self.board
            .rows(chrono::Utc::now())
            .into_iter()
            .filter(|row| row.pane.host == "local")
            .map(|row| UsagePane {
                front: row.pane.pid,
                process: row.pane.process.filter(|_| up),
                block: row.pane.block_id,
                row: row.key,
            })
            .collect()
    }

    /// What a rows line says around its rows: the hosts and the extensions. A run's time and
    /// length are left out, since they change with every run.
    fn frame(&mut self) -> Value {
        let ran: BTreeMap<_, _> = (self.extensions.states.iter())
            .map(|(name, run)| (name, (run.ok, &run.error)))
            .collect();
        let ran = json!(ran);
        json!([
            self.hosts,
            self.host_errors,
            self.also_named(),
            ran,
            self.extensions.fields(),
            self.extensions.actions(),
        ])
    }

    /// Sends the rows when only what is around them changed, such as a host with no panes that
    /// went down: no row says so.
    fn check_frame(&mut self) {
        if !self.announced {
            return;
        }
        let frame = self.frame();
        if frame != self.framed {
            self.framed = frame;
            self.rows_changed();
        }
    }

    fn rows_line(&mut self) -> Value {
        let actions = self.extensions.actions();
        let mut rows = self.board.rows(chrono::Utc::now());
        for row in &mut rows {
            // The row has what the host's hook told Rex; a local file wins over it, whole.
            if let Some(local) = self.usage.get(&row.key) {
                row.usage = Some(local.clone());
            }
            if let Some(usage) = &mut row.usage {
                usage.alias(&self.models);
            }
        }
        self.mark(&mut rows);
        json!({
            "v": VERSION,
            "rows": rows,
            "hosts": self.hosts,
            "host_errors": self.host_errors,
            "also_named": self.also_named(),
            "config_problem": self.config_bad,
            "extensions": self.extensions.states,
            "fields": self.extensions.fields(),
            "actions": actions,
        })
    }

    fn request(&mut self, request: Request, reply: SyncSender<String>) {
        let line = match request {
            // Read the board before its first snapshot and a pane that exists is NOT_FOUND.
            Request::Rows
            | Request::Back
            | Request::Letter { .. }
            | Request::Seen { .. }
            | Request::Next { .. }
            | Request::Favorite { .. }
            | Request::Shown { .. }
                if !self.ready() =>
            {
                self.waiting.push((request, reply));
                return;
            }
            Request::Rows => self.rows_line(),
            Request::Subscribe => {
                self.subscribers.add(reply, self.ready());
                return;
            }
            Request::Seen { key, jump } => {
                let rows = self.board.rows(chrono::Utc::now());
                let at = self.position_under_any_name(&rows, &key);
                let key = at.map_or(key, |at| rows[at].key.clone());
                match split(&key) {
                    Some(row) if self.board.mark_seen(&row) => {
                        if jump && self.jumps.last() != Some(&key) {
                            self.jumps.push(key.clone());
                            let extra = self.jumps.len().saturating_sub(2);
                            self.jumps.drain(..extra);
                        }
                        self.rows_changed();
                        json!({ "v": VERSION, "ok": true, "key": key })
                    }
                    _ => error_line("NOT_FOUND", &format!("no pane {key}")),
                }
            }
            Request::Next {
                after,
                back,
                marked,
                source,
            } => {
                let after = after.or_else(|| self.jumps.last().cloned());
                self.next(
                    after.as_deref(),
                    back,
                    marked.then(|| source.as_deref().unwrap_or("any")),
                )
            }
            Request::Favorite {
                host,
                session,
                tab,
                pane,
                on,
            } => self.favorite(
                &favorites::Id {
                    host,
                    session,
                    tab,
                    pane,
                },
                on,
            ),
            Request::Back => self.back(),
            Request::Letter { op, letter, key } => self.letter(op, letter, key.as_deref()),
            Request::Numbers { owner, keys } => {
                self.numbering.retain(|board| board.owner != owner);
                if let Some(keys) = keys {
                    self.numbering.push(Numbering {
                        owner,
                        keys,
                        drawn: Instant::now(),
                    });
                }
                json!({ "v": VERSION, "ok": true })
            }
            Request::Shown { n } => self.shown(n),
            Request::Stop => unreachable!("handled in run"),
            Request::Version => unreachable!("answered by the connection"),
        };
        offer(&reply, &line.to_string());
    }

    /// The row the board drawn last shows as `n`, and how many rows it shows. A board that is no
    /// longer running shows nothing, whatever it said last.
    fn shown(&mut self, n: usize) -> Value {
        self.numbering.retain(|board| alive(board.owner));
        let Some(numbering) = self.numbering.iter().max_by_key(|board| board.drawn) else {
            return error_line(
                "NO_BOARD_NUMBERS",
                "no board is showing numbers · open rexboard board",
            );
        };
        let count = numbering.keys.len();
        let Some(key) = n.checked_sub(1).and_then(|i| numbering.keys.get(i)) else {
            return error_line(
                "NOT_SHOWN",
                &format!("no row {n} · rows 1-{count} on the board"),
            );
        };
        match self
            .board
            .rows(chrono::Utc::now())
            .into_iter()
            .find(|row| row.key == *key)
        {
            Some(row) => json!({
                "v": VERSION, "row": row, "count": count,
                "drawn_ms_ago": numbering.drawn.elapsed().as_millis() as u64,
            }),
            None => error_line(
                "NOT_SHOWN",
                &format!("row {n} is gone · the board will redraw"),
            ),
        }
    }

    /// The row of the jump before the last: going there makes it the last, so a second `jump -`
    /// comes back, as `cd -` does.
    fn back(&self) -> Value {
        let Some(key) = self.jumps.len().checked_sub(2).map(|i| &self.jumps[i]) else {
            return error_line("NOT_FOUND", "no previous jump yet");
        };
        let rows = self.board.rows(chrono::Utc::now());
        match self.position_under_any_name(&rows, key) {
            Some(at) => json!({ "v": VERSION, "row": rows[at] }),
            None => error_line("NOT_FOUND", "previous pane is gone"),
        }
    }

    /// The NEEDS YOU row (or with `marked`, the one that source marked) after `after` (a key, or
    /// the block id of the pane asking), unseen
    /// rows first: a jump marks its row seen, so the queue moves on. Seen blocked or erroring
    /// rows still need you, so they cycle once nothing is unseen.
    fn next(&self, after: Option<&str>, back: bool, marked: Option<&str>) -> Value {
        let mut rows = if let Some(source) = marked {
            // Marked rows in list order, seen or not: a mark is the user's own, not a queue.
            let mut rows = self.board.rows(chrono::Utc::now());
            rows.retain(|row| row.pane.is_agent());
            self.mark(&mut rows);
            rows.retain(|row| row.marked_by_source(source));
            if rows.is_empty() {
                return error_line("NO_MARKED_ROW", &Error::no_marked_row(source).to_string());
            }
            rows
        } else {
            let needs: Vec<_> = self
                .board
                .rows(chrono::Utc::now())
                .into_iter()
                .filter(|row| row.group == Group::NeedsYou)
                .collect();
            let mut rows: Vec<_> = needs.iter().filter(|row| !row.seen).cloned().collect();
            if rows.is_empty() {
                rows = needs;
            }
            if rows.is_empty() {
                return error_line("NOBODY_NEEDS_YOU", "nobody needs you");
            }
            rows
        };
        if back {
            rows.reverse();
        }
        let at = after.and_then(|id| self.position_under_any_name(&rows, id));
        let pick = at.map_or(0, |i| (i + 1) % rows.len());
        json!({ "v": VERSION, "row": rows[pick] })
    }
}

/// Each subscriber has a few lines of room. A rows line that does not fit stays owed and goes out
/// as soon as there is room, so a reader that stalls still ends on the current rows.
#[derive(Default)]
struct Subscribers {
    subs: Vec<(SyncSender<String>, bool)>,
}

impl Subscribers {
    fn add(&mut self, tx: SyncSender<String>, owed: bool) {
        self.subs.push((tx, owed));
    }

    fn owe_all(&mut self) {
        for (_, owed) in &mut self.subs {
            *owed = true;
        }
    }

    fn owed(&self) -> bool {
        self.subs.iter().any(|(_, owed)| *owed)
    }

    /// Sends `rows` to every subscriber owed it that has room.
    fn pay(&mut self, rows: &str) {
        self.subs.retain_mut(|(tx, owed)| {
            if !*owed {
                return true;
            }
            match tx.try_send(rows.to_owned()) {
                Ok(()) => {
                    *owed = false;
                    true
                }
                Err(TrySendError::Full(_)) => true,
                Err(TrySendError::Disconnected(_)) => false,
            }
        });
    }

    /// A subscriber still owed rows gets no heartbeat, so the room goes to the rows.
    fn heartbeat(&mut self, line: &str) {
        self.subs.retain(|(tx, owed)| *owed || offer(tx, line));
    }
}

/// Sends unless the receiver is full; each rows line is a whole snapshot, so a skipped one is
/// replaced by the next. False once the receiver is gone.
fn offer(to: &SyncSender<String>, line: &str) -> bool {
    !matches!(
        to.try_send(line.to_owned()),
        Err(TrySendError::Disconnected(_))
    )
}

fn split(key: &str) -> Option<(String, String)> {
    key.split_once('/')
        .map(|(host, block)| (host.to_owned(), block.to_owned()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_answer_read_from_the_board_waits_for_the_first_snapshot() {
        let (tx, _rx) = mpsc::channel::<Msg>();
        let mut reducer = Reducer::new(state::Saved::default(), tx);
        reducer.hosts.insert("mini".into(), "starting");
        assert!(!reducer.ready(), "a starting host is not ready");

        let key = || Some("mini/block:seat-a".to_owned());
        let from_the_board = [
            Request::Rows,
            Request::Back,
            Request::Seen {
                key: key().unwrap(),
                jump: false,
            },
            Request::Next {
                after: None,
                back: false,
                marked: false,
                source: None,
            },
            // An empty pane label, so that a `favorite` let through by a broken gate fails
            // with USAGE instead of writing this fake pane to the real favorites.json.
            Request::Favorite {
                host: "mini".into(),
                session: "web".into(),
                tab: "shell".into(),
                pane: String::new(),
                on: true,
            },
            Request::Letter {
                op: LetterOp::Set,
                letter: Some('a'),
                key: key(),
            },
            Request::Shown { n: 1 },
        ];
        let want = from_the_board.len();
        for request in from_the_board {
            let (reply, answers) = mpsc::sync_channel(1);
            reducer.request(request, reply);
            assert!(
                answers.try_recv().is_err(),
                "answered from a board that has had no snapshot: a pane that exists reads as gone"
            );
        }
        assert_eq!(reducer.waiting.len(), want, "each one parked");

        // `numbers` only records what a board drew, so it reads nothing and never parks.
        let (reply, answers) = mpsc::sync_channel(1);
        reducer.request(
            Request::Numbers {
                owner: 1,
                keys: Some(Vec::new()),
            },
            reply,
        );
        assert!(
            answers.try_recv().is_ok(),
            "numbers does not read the board"
        );
    }

    #[test]
    fn a_spinners_frame_leaves_the_rows_built_for_a_stalled_reader() {
        let dir = tempfile::tempdir().unwrap();
        let paths = Paths {
            socket: dir.path().join("serve.sock"),
            dir: dir.path().to_owned(),
        };
        let (tx, _rx) = mpsc::channel::<Msg>();
        let mut reducer = Reducer::new(state::Saved::default(), tx);
        reducer.hosts.insert("mini".into(), "up");
        let send = |reducer: &mut Reducer, line: Value| {
            let (event, raw) = crate::event::parse(&line.to_string(), "test").unwrap();
            reducer.host_event("mini", &HostEvent::Event(event, raw), &paths);
        };
        let title = |title: &str| {
            json!({ "v": 1, "type": "title", "session_id": "session:api",
                "block_id": "block:seat", "title": title })
        };
        let snapshot = json!({ "v": 1, "type": "snapshot", "sessions": [{
            "session_id": "session:api", "label": "api", "windows": [{
                "window_id": "window:api", "label": "main", "blocks": [{
                    "block_id": "block:seat", "label": "seat-a", "title": "⠋ seat-a",
                    "process": {}, "records": [] }] }] }] });
        send(&mut reducer, snapshot);

        reducer.rows_due = None;
        reducer.rows_cache = Some("rows".into());
        send(&mut reducer, title("⠙ seat-a"));
        assert_eq!(reducer.rows_cache.as_deref(), Some("rows"), "not rebuilt");
        assert!(reducer.rows_due.is_none(), "and nothing to send");

        send(&mut reducer, title("✳ seat-a"));
        assert!(reducer.rows_cache.is_none(), "idle now: built again");
        assert!(reducer.rows_due.is_some(), "and sent");
    }

    #[test]
    fn a_change_of_a_host_or_an_extension_without_rows_is_sent_once() {
        let dir = tempfile::tempdir().unwrap();
        let paths = Paths {
            socket: dir.path().join("serve.sock"),
            dir: dir.path().to_owned(),
        };
        let (tx, _rx) = mpsc::channel::<Msg>();
        let mut reducer = Reducer::new(state::Saved::default(), tx);
        let seat = json!([{ "session_id": "session:api", "label": "api", "windows": [{
            "window_id": "window:api", "label": "main", "blocks": [{
                "block_id": "block:seat", "label": "seat-a", "title": "⠋ seat-a",
                "process": {}, "records": [] }] }] }]);
        let line = |line: Value| {
            let (event, raw) = crate::event::parse(&line.to_string(), "test").unwrap();
            HostEvent::Event(event, raw)
        };
        for (host, sessions) in [("studio", seat), ("mini", json!([]))] {
            reducer.hosts.insert(host.into(), "starting");
            let snapshot = json!({ "v": 1, "type": "snapshot", "sessions": sessions });
            reducer.host_event(host, &line(snapshot), &paths);
        }
        reducer.drain_ready();
        // Each step, then a second of spinner frames on the host that has panes.
        let mut sent = |step: &dyn Fn(&mut Reducer)| {
            reducer.check_frame();
            reducer.rows_due = None;
            step(&mut reducer);
            for frame in ["⠙ seat-a", "⠹ seat-a"] {
                let title = json!({ "v": 1, "type": "title", "session_id": "session:api",
                    "block_id": "block:seat", "title": frame });
                reducer.host_event("studio", &line(title), &paths);
            }
            reducer.check_frame();
            reducer.rows_due.is_some()
        };
        let down = |reason: &str| HostEvent::Down {
            reason: reason.into(),
            retry_in: Duration::from_secs(1),
        };
        assert!(!sent(&|_| {}), "frames alone");
        assert!(
            sent(&|r| r.host_event("mini", &down("gone"), &paths)),
            "down"
        );
        assert!(
            !sent(&|r| r.host_event("mini", &down("gone"), &paths)),
            "the same again"
        );
        assert!(
            sent(&|r| r.host_event("mini", &down("timed out"), &paths)),
            "another reason"
        );
        assert!(sent(&|r| {
            r.hosts.insert("mbp".into(), "starting");
        }));
        assert!(sent(&|r| {
            r.hosts.remove("mbp");
        }));
        // A second name of mini's server: hidden, so what happens to it changes no row.
        let snapshot = json!({ "v": 1, "type": "snapshot", "server": "one", "sessions": [] });
        assert!(sent(&|r| {
            r.hosts.insert("mini-b".into(), "starting");
            for host in ["mini", "mini-b"] {
                r.host_event(host, &line(snapshot.clone()), &paths);
            }
            assert_eq!(r.servers.shown_as("mini-b"), Some("mini"));
        }));
        assert!(
            sent(&|r| r.host_event("mini-b", &down("gone"), &paths)),
            "a hidden name went down"
        );
        assert!(
            !sent(&|r| r.host_event("mini-b", &down("gone"), &paths)),
            "the same again"
        );
        assert!(
            sent(&|r| r.servers.reached("studio", Some("one"))),
            "one more name for that server"
        );
        let ran = |ms| crate::extension::runner::RunState {
            ok: true,
            error: None,
            at: String::new(),
            ms,
        };
        assert!(sent(&|r| {
            r.extensions.states.insert("fake".into(), ran(1));
        }));
        assert!(!sent(&|r| {
            r.extensions.states.insert("fake".into(), ran(2));
        }));
        assert!(
            sent(&|r| {
                r.extensions.states.remove("fake");
            }),
            "disabled"
        );
    }

    #[test]
    fn a_request_parked_after_the_announce_is_still_answered() {
        let (tx, _rx) = mpsc::channel::<Msg>();
        let mut reducer = Reducer::new(state::Saved::default(), tx);

        // The announce has happened: every host serve knew about had reported.
        reducer.hosts.insert("local".into(), "up");
        reducer.drain_ready();
        assert!(reducer.announced, "ready with one host up announces");

        // rescan finds another host, so the board goes back to filling.
        reducer.hosts.insert("mini".into(), "starting");
        assert!(!reducer.ready(), "a starting host is not ready");

        let (reply, answers) = mpsc::sync_channel(1);
        reducer.request(Request::Rows, reply);
        assert_eq!(reducer.waiting.len(), 1, "it parked rather than answering");
        assert!(
            answers.try_recv().is_err(),
            "nothing is answered while the board is filling"
        );

        reducer.hosts.insert("mini".into(), "up");
        reducer.drain_ready();
        assert!(
            reducer.waiting.is_empty() && answers.try_recv().is_ok(),
            "the drain runs after the announce too, or this request hangs its caller forever"
        );
    }

    #[test]
    fn stalled_subscriber_ends_on_the_current_rows() {
        let (tx, rx) = mpsc::sync_channel(SUBSCRIBER_BUFFER);
        let mut subs = Subscribers::default();
        subs.add(tx, true);
        subs.pay("rows 1");
        for _ in 0..SUBSCRIBER_BUFFER {
            subs.heartbeat("beat");
        }
        subs.owe_all();
        subs.pay("rows 2");
        assert!(
            subs.owed(),
            "the reader is stalled, so rows 2 is still owed"
        );
        subs.heartbeat("beat");
        subs.owe_all();
        subs.pay("rows 3");
        let drained: Vec<String> = rx.try_iter().collect();
        assert_eq!(
            drained.len(),
            SUBSCRIBER_BUFFER,
            "the buffer bounds what a stalled reader holds"
        );
        assert_eq!(drained[0], "rows 1");
        subs.heartbeat("beat");
        assert!(rx.try_recv().is_err(), "no heartbeat while rows are owed");
        subs.pay("rows 3");
        assert!(!subs.owed());
        let last: Vec<String> = rx.try_iter().collect();
        assert_eq!(last, ["rows 3"], "the reader resumes on the current rows");
    }

    #[test]
    fn what_was_in_front_of_a_host_that_is_down_is_not_known() {
        let dir = tempfile::tempdir().unwrap();
        let paths = Paths {
            dir: dir.path().to_path_buf(),
            socket: dir.path().join("serve.sock"),
        };
        let (tx, _rx) = mpsc::channel::<Msg>();
        let mut reducer = Reducer::new(state::Saved::default(), tx);
        reducer.hosts.insert("local".into(), "starting");
        let snapshot = json!({ "v": 1, "type": "snapshot", "sessions": [{
            "session_id": "session:api", "label": "api", "windows": [{
            "window_id": "window:api", "label": "main", "blocks": [{
                "block_id": "block:seat", "label": "seat-a", "title": "",
                "process": { "name": "claude", "pid": 310 }, "records": [] }] }] }] });
        let (event, raw) = crate::event::parse(&snapshot.to_string(), "test").unwrap();
        reducer.host_event("local", &HostEvent::Event(event, raw), &paths);
        assert!(!reducer.local_panes()[0].may_show_tmux());
        let down = HostEvent::Down {
            reason: "gone".into(),
            retry_in: Duration::from_secs(1),
        };
        reducer.host_event("local", &down, &paths);
        assert!(reducer.local_panes()[0].may_show_tmux());
    }

    #[test]
    fn only_an_agent_in_front_rules_out_a_tmux_client() {
        let may = |front, process: Option<&str>| {
            UsagePane {
                row: "local/block:a".into(),
                block: "block:a".into(),
                front,
                process: process.map(str::to_owned),
            }
            .may_show_tmux()
        };
        for wrapper in ["tmux", "dash", "sh", "bash", "zsh", "mosh", "node", ""] {
            assert!(may(Some(310), Some(wrapper)), "{wrapper}");
        }
        assert!(may(Some(310), None), "a process nobody named");
        for agent in ["claude", "2.1.207", "codex"] {
            assert!(!may(Some(310), Some(agent)), "{agent}");
        }
        assert!(!may(None, Some("dash")), "no pid to look below");
    }

    #[test]
    fn a_gone_subscriber_is_dropped() {
        let (tx, rx) = mpsc::sync_channel(SUBSCRIBER_BUFFER);
        let mut subs = Subscribers::default();
        subs.add(tx, true);
        drop(rx);
        subs.pay("rows");
        assert!(subs.subs.is_empty());
    }
}
