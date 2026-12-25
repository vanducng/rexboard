//! What an agent's last turn used: its model, how full its context is, and how many tokens its
//! last request sent. The harness's own per-turn surface (Claude Code's status line, a Codex
//! hook, a pi extension) hands it to `rexboard usage`, which keeps it in a small file per pane;
//! serve reads those files and never a transcript.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::io::{Read, Write};
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, SystemTime};

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

use crate::state::create_private_dir;

/// A file no live pane names is removed once it is this old; younger, its pane may not be on
/// the board yet.
pub const ORPHAN_AFTER: chrono::Duration = chrono::Duration::minutes(10);

/// Blank is blank: a harness that does not report a figure leaves it out, never zero.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Usage {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    /// What `[models]` in config.toml calls `model`, set where rows are served and never kept or
    /// sent: each viewer has its own table.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model_display: Option<String>,
    /// The harness's reasoning effort as it says it (`high`, `xhigh`, `minimal`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub effort: Option<String>,
    /// Percent of the context window in use, 0-100.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ctx_pct: Option<u8>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ctx_window: Option<u64>,
    /// The prompt side of the last model request, cache hits included.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tok: Option<u64>,
    /// The harness's own estimate, at list price.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cost_usd: Option<f64>,
    /// Percent of the five-hour quota used, where the plan has one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub quota_5h: Option<u8>,
}

impl Usage {
    pub fn is_empty(&self) -> bool {
        *self == Self::default()
    }

    /// The model as the board shows it: its alias when `[models]` has one, else as reported.
    pub fn shown_model(&self) -> Option<&str> {
        self.model_display.as_deref().or(self.model.as_deref())
    }

    /// Sets `model_display` from `models` on an exact match of the reported name.
    pub fn alias(&mut self, models: &BTreeMap<String, String>) {
        self.model_display = (self.model.as_deref())
            .and_then(|name| models.get(name))
            .and_then(|alias| model(alias));
    }

    /// The one-line JSON a `usage` record carries to Rex: `{"v":1,"m":"Opus","c":42,...}`, only
    /// the figures that are set, each held to its range.
    pub fn to_report(&self) -> String {
        let mut doc = serde_json::json!({ "v": REPORT_VERSION });
        let mut put = |key: &str, value: Option<serde_json::Value>| {
            if let Some(value) = value {
                doc[key] = value;
            }
        };
        put("m", self.model.as_deref().and_then(model).map(Into::into));
        put("e", self.effort.as_deref().and_then(effort).map(Into::into));
        put("c", self.ctx_pct.map(|p| p.min(100).into()));
        put("w", self.ctx_window.map(Into::into));
        put("t", self.tok.map(Into::into));
        put("u", self.cost_usd.and_then(cost).map(Into::into));
        put("q", self.quota_5h.map(|p| p.min(100).into()));
        doc.to_string()
    }

    /// What a `usage` record's message says; None for anything that is not this version's
    /// document, over REPORT_MAX bytes, or with no figure in it. Each figure is held to its range
    /// again, since the record came over a wire.
    pub fn from_report(text: &str) -> Option<Self> {
        if text.len() > REPORT_MAX {
            return None;
        }
        let doc: serde_json::Value = serde_json::from_str(text).ok()?;
        if doc["v"] != REPORT_VERSION {
            return None;
        }
        let usage = Self {
            model: doc["m"].as_str().and_then(model),
            model_display: None,
            effort: doc["e"].as_str().and_then(effort),
            ctx_pct: percent(&doc["c"]),
            ctx_window: doc["w"].as_u64(),
            tok: doc["t"].as_u64(),
            cost_usd: doc["u"].as_f64().and_then(cost),
            quota_5h: percent(&doc["q"]),
        };
        (!usage.is_empty()).then_some(usage)
    }
}

/// The id of the sub-record that carries usage to Rex, beside the agent's own status.
pub const REPORT_ID: &str = "usage";
const REPORT_VERSION: u32 = 1;
/// A record's message over this is not read.
const REPORT_MAX: usize = 512;
const MODEL_MAX: usize = 64;
const EFFORT_MAX: usize = 12;
/// At most one report per pane in this long, unless a turn has just ended.
pub const REPORT_EVERY: chrono::Duration = chrono::Duration::seconds(5);

/// An effort word without control characters, cut to EFFORT_MAX characters; None if nothing is left.
pub fn effort(word: &str) -> Option<String> {
    let word: String = word
        .chars()
        .filter(|c| !c.is_control())
        .take(EFFORT_MAX)
        .collect();
    (!word.trim().is_empty()).then_some(word)
}

/// A model name without control characters, cut to MODEL_MAX characters; None if nothing is left.
fn model(name: &str) -> Option<String> {
    let name: String = name
        .chars()
        .filter(|c| !c.is_control())
        .take(MODEL_MAX)
        .collect();
    let name = name.trim();
    (!name.is_empty()).then(|| name.to_owned())
}

/// A cost in dollars to four decimals; None for a negative or non-finite one.
fn cost(usd: f64) -> Option<f64> {
    (usd.is_finite() && usd >= 0.0).then(|| (usd * 10_000.0).round() / 10_000.0)
}

/// `rexboard usage HARNESS [-- CMD]`. Keeping the numbers never breaks the status line it runs
/// in: a payload it cannot read, or a pane it cannot name, is skipped without a word.
pub fn run(name: &str, then: &[String]) -> crate::error::Result<()> {
    let mut input = Vec::new();
    let _ = std::io::stdin().take(1 << 20).read_to_end(&mut input);
    match named(name) {
        Ok(harness) => {
            if let Ok(payload) = serde_json::from_slice::<serde_json::Value>(&input) {
                keep(harness, &payload, harness.usage_per_turn(), true);
            }
        }
        // The status line it runs in still shows: an unknown name keeps nothing, and says so.
        Err(err) => {
            eprintln!("error: {err}");
            crate::hook::note(&format!("usage: {err}"));
        }
    }
    let Some((cmd, args)) = then.split_first() else {
        return Ok(());
    };
    let mut child = Command::new(cmd).args(args).stdin(Stdio::piped()).spawn()?;
    // A command that does not read its stdin closes it early; that is its business.
    let _ = child.stdin.take().expect("piped").write_all(&input);
    let status = child.wait()?;
    if !status.success() {
        std::process::exit(status.code().unwrap_or(1));
    }
    Ok(())
}

/// The harness `name` names, by its id or its short name.
pub fn named(name: &str) -> crate::error::Result<&'static dyn super::Harness> {
    super::by_name(name).ok_or_else(|| {
        let names: Vec<&str> = super::BUILTIN.iter().map(|h| h.name()).collect();
        crate::error::Error::usage_with(
            format!("no harness named {name}; harnesses: {}", names.join(", ")),
            &["rexboard hooks status"],
        )
    })
}

/// Keeps what `payload` says the last turn used, for the pane this process runs in; a payload
/// with no usage, or a pane it cannot name, keeps nothing. `may_report` is whether Rex is told too.
pub fn keep(
    harness: &dyn super::Harness,
    payload: &serde_json::Value,
    turn_end: bool,
    may_report: bool,
) {
    let env = |name: &str| std::env::var(name).ok();
    if let Some(usage) = harness.usage(payload)
        && let Some(key) = own_key(
            env("TMUX").as_deref(),
            env("TMUX_PANE").as_deref(),
            env("REX_BLOCK").as_deref(),
        )
        && let Ok(paths) = crate::state::Paths::find()
    {
        // One caller decides and publishes at a time; a contender skips, as its figures come again.
        let Some(_lock) = PaneLock::take(&paths.dir, &key, LOCK_WAIT) else {
            return;
        };
        let now = Utc::now();
        let last = sent_by(&paths.dir, &key);
        let report = may_report
            && env("REXBOARD_NO_USAGE_REPORT").is_none()
            && due(last.as_ref(), &usage, now, turn_end);
        // Nothing is sent that cannot be tracked: the file takes the figures first, with the old mark.
        if write(&paths.dir, &key, harness.id(), &usage, last, now).is_err() {
            return;
        }
        if report && crate::hook::report_usage(harness.id(), &usage) {
            let sent = Some(Sent::new(&usage, now));
            let _ = write(&paths.dir, &key, harness.id(), &usage, sent, now);
        }
    }
}

/// A pane's lock for deciding and publishing a report, so a burst of callers sends once. Its file
/// belongs to its pane's file and outlives it only until it is old.
struct PaneLock {
    _held: std::fs::File,
}

/// How long a caller waits for the lock before it skips its report.
const LOCK_WAIT: Duration = Duration::from_millis(200);

impl PaneLock {
    fn take(state: &Path, key: &str, wait: Duration) -> Option<Self> {
        let path = lock_path(state, key);
        create_private_dir(path.parent()?).ok()?;
        let deadline = std::time::Instant::now() + wait;
        loop {
            let file = std::fs::OpenOptions::new()
                .create(true)
                .append(true)
                .mode(0o600)
                .open(&path)
                .ok()?;
            if flock(&file) && same_file(&file, &path) {
                return Some(Self { _held: file });
            }
            // Either held by another, or removed while this waited and so not the lock any more.
            drop(file);
            if std::time::Instant::now() >= deadline {
                return None;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    /// Removes a lock file nobody holds, holding it while it goes so nobody takes the one being
    /// removed.
    fn remove(path: &Path) {
        if let Ok(file) = std::fs::OpenOptions::new().append(true).open(path)
            && flock(&file)
        {
            let _ = std::fs::remove_file(path);
        }
    }
}

fn lock_path(state: &Path, key: &str) -> PathBuf {
    dir(state).join(file_name(key).replace(".json", ".lock"))
}

fn flock(file: &std::fs::File) -> bool {
    use std::os::fd::AsRawFd;
    unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) == 0 }
}

/// Whether `path` still names the file that was opened.
fn same_file(file: &std::fs::File, path: &Path) -> bool {
    use std::os::unix::fs::MetadataExt;
    match (file.metadata(), std::fs::metadata(path)) {
        (Ok(a), Ok(b)) => (a.dev(), a.ino()) == (b.dev(), b.ino()),
        _ => false,
    }
}

/// What this pane last reported to Rex, from its file.
fn sent_by(state: &Path, key: &str) -> Option<Sent> {
    let sidecar: Sidecar =
        serde_json::from_slice(&std::fs::read(dir(state).join(file_name(key))).ok()?).ok()?;
    sidecar.sent
}

/// A percent as Rex and the harnesses report it, rounded into 0-100.
pub fn percent(value: &serde_json::Value) -> Option<u8> {
    value.as_f64().map(|p| p.round().clamp(0.0, 100.0) as u8)
}

/// The status line JSON Claude Code (and grok, in the same shape) pipes to its status line
/// command on each new message.
pub fn status_line(p: &serde_json::Value) -> Option<Usage> {
    let ctx = &p["context_window"];
    let model = &p["model"];
    let usage = Usage {
        model: model["display_name"]
            .as_str()
            .or_else(|| model["id"].as_str())
            .map(str::to_owned),
        model_display: None,
        effort: p["effort"]["level"].as_str().and_then(effort),
        ctx_pct: percent(&ctx["used_percentage"]),
        ctx_window: ctx["context_window_size"].as_u64(),
        // Before the first request a session reports 0 tokens and a cost of 0: nothing yet.
        tok: ctx["total_input_tokens"].as_u64().filter(|tok| *tok > 0),
        cost_usd: p["cost"]["total_cost_usd"]
            .as_f64()
            .filter(|cost| *cost > 0.0),
        quota_5h: percent(&p["rate_limits"]["five_hour"]["used_percentage"]),
    };
    (!usage.is_empty()).then_some(usage)
}

/// One pane's file: which pane, when, from which harness, and what it used.
#[derive(Debug, Serialize, Deserialize)]
struct Sidecar {
    key: String,
    ts: String,
    harness: String,
    #[serde(flatten)]
    usage: Usage,
    /// The figures last reported to Rex and when, so a report goes only on a change.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    sent: Option<Sent>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Sent {
    ts: String,
    usage: Usage,
}

impl Sent {
    pub fn new(usage: &Usage, now: DateTime<Utc>) -> Self {
        Self {
            ts: now.to_rfc3339_opts(chrono::SecondsFormat::Millis, true),
            usage: usage.clone(),
        }
    }
}

/// Whether `usage` goes to Rex now: it is not what was last sent, and the last send was
/// REPORT_EVERY ago or more, or a turn has just ended.
pub fn due(last: Option<&Sent>, usage: &Usage, now: DateTime<Utc>, turn_end: bool) -> bool {
    let Some(last) = last else {
        return true;
    };
    // What Rex would be told, not the raw figures: a cost change below four decimals says the same.
    if last.usage.to_report() == usage.to_report() {
        return false;
    }
    let at = DateTime::parse_from_rfc3339(&last.ts).map(|at| at.with_timezone(&Utc));
    match at {
        Ok(at) => turn_end || now - at >= REPORT_EVERY,
        Err(_) => true,
    }
}

fn dir(state: &Path) -> PathBuf {
    state.join("usage")
}

/// The pane this process runs in. Outside tmux, Rex's block id. Inside tmux, REX_BLOCK is the
/// pane that started the tmux server, so the tmux socket, server and pane name it instead:
/// `tmux:<socket file name>:<server pid>:<pane id>`, which serve finds again from the tmux
/// client in front. A server restarted on the same socket numbers its panes from `%0` again;
/// its new pid keeps them apart.
pub fn own_key(
    tmux: Option<&str>,
    tmux_pane: Option<&str>,
    rex_block: Option<&str>,
) -> Option<String> {
    match tmux {
        Some(tmux) => {
            let mut parts = tmux.split(',');
            let socket = parts.next().filter(|s| !s.is_empty())?;
            let server = parts.next().filter(|s| !s.is_empty())?;
            let name = Path::new(socket).file_name()?.to_str()?;
            let pane = tmux_pane.filter(|p| !p.is_empty())?;
            Some(tmux_key(name, server, pane))
        }
        None => rex_block.filter(|b| !b.is_empty()).map(str::to_owned),
    }
}

pub fn tmux_key(socket: &str, server: &str, pane: &str) -> String {
    format!("tmux:{socket}:{server}:{pane}")
}

/// Whether any file in `usage/` is a tmux pane's, so serve asks tmux only when one is.
pub fn any_tmux(state: &Path) -> bool {
    std::fs::read_dir(dir(state))
        .into_iter()
        .flatten()
        .flatten()
        .any(|entry| is_tmux_file(&entry.file_name()))
}

fn is_tmux_file(name: &std::ffi::OsStr) -> bool {
    name.as_encoded_bytes().starts_with(b"tmux-")
}

/// A key as a file name: only letters, digits, `.`, `_` and `-`.
fn file_name(key: &str) -> String {
    let safe: String = key
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-') {
                c
            } else {
                '-'
            }
        })
        .collect();
    format!("{safe}.json")
}

/// Writes the file whole, through a rename, so serve never reads half of one.
pub fn write(
    state: &Path,
    key: &str,
    harness: &str,
    usage: &Usage,
    sent: Option<Sent>,
    now: DateTime<Utc>,
) -> std::io::Result<()> {
    let dir = dir(state);
    create_private_dir(&dir)?;
    let sidecar = Sidecar {
        key: key.to_owned(),
        ts: now.to_rfc3339_opts(chrono::SecondsFormat::Millis, true),
        harness: harness.to_owned(),
        usage: usage.clone(),
        sent,
    };
    let path = dir.join(file_name(key));
    let tmp = path.with_extension(format!("json.{}", std::process::id()));
    let body = serde_json::to_vec(&sidecar).map_err(std::io::Error::other)?;
    write_fresh_private(&tmp, &body)?;
    std::fs::rename(tmp, path)
}

fn write_fresh_private(path: &Path, body: &[u8]) -> std::io::Result<()> {
    let _ = std::fs::remove_file(path);
    std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(path)?
        .write_all(body)
}

/// What one file held: its pane's key and the usage.
type Kept = Option<(String, Usage)>;

/// serve's view of `usage/`: each file's modified time and what it held, so a scan reads only
/// the files that changed since the last one.
#[derive(Default)]
pub struct Files {
    seen: HashMap<PathBuf, (SystemTime, Kept)>,
}

impl Files {
    /// Every file's usage, by its key, at any age: the last turn's figures stay true while a
    /// pane is idle. With `live`, a file whose pane is gone is removed once it is ORPHAN_AFTER
    /// old, and a stray temp file too; without it (before the first snapshot) nothing is removed.
    /// A file that holds no usage is skipped until it changes.
    pub fn read(
        &mut self,
        state: &Path,
        live: Option<&Live>,
        now: DateTime<Utc>,
    ) -> BTreeMap<String, Usage> {
        let mut seen = HashMap::new();
        let mut kept = BTreeMap::new();
        for entry in std::fs::read_dir(dir(state))
            .into_iter()
            .flatten()
            .flatten()
        {
            let path = entry.path();
            let Ok(modified) = entry.metadata().and_then(|m| m.modified()) else {
                continue;
            };
            let json = path.extension().is_some_and(|ext| ext == "json");
            // A lock belongs to its pane's file: it goes once that is gone and it is old, and only
            // when nobody holds it.
            if path.extension().is_some_and(|ext| ext == "lock") {
                let old = now.signed_duration_since(DateTime::<Utc>::from(modified)) > ORPHAN_AFTER;
                if live.is_some() && old && !path.with_extension("json").exists() {
                    PaneLock::remove(&path);
                }
                continue;
            }
            let held = match self.seen.remove(&path) {
                Some((at, held)) if at == modified => held,
                _ if json => match std::fs::read(&path) {
                    Ok(bytes) => parse_one(&bytes),
                    Err(_) => continue,
                },
                _ => None,
            };
            let orphan = live.is_some_and(|live| {
                let gone = match &held {
                    Some((key, _)) => live.is_gone(key),
                    None => live.tmux.is_some() || !is_tmux_file(&entry.file_name()),
                };
                gone && now.signed_duration_since(DateTime::<Utc>::from(modified)) > ORPHAN_AFTER
            });
            if orphan {
                let _ = std::fs::remove_file(&path);
                continue;
            }
            if let Some((key, usage)) = &held {
                kept.insert(key.clone(), usage.clone());
            }
            seen.insert(path, (modified, held));
        }
        self.seen = seen;
        kept
    }
}

fn parse_one(bytes: &[u8]) -> Kept {
    let sidecar: Sidecar = serde_json::from_slice(bytes).ok()?;
    Some((sidecar.key, sidecar.usage))
}

/// The panes on serve's own host, for telling which files may go.
#[derive(Debug, Default)]
pub struct Live {
    pub blocks: BTreeSet<String>,
    /// None when tmux was not looked at this time, which says nothing of any tmux pane.
    pub tmux: Option<Tmux>,
}

impl Live {
    fn is_gone(&self, key: &str) -> bool {
        if key.starts_with("tmux:") {
            self.tmux.as_ref().is_some_and(|tmux| tmux.is_gone(key))
        } else {
            !self.blocks.contains(key)
        }
    }
}

/// A tmux server by its own name for its socket and its pid. Two servers can have one pid, in
/// containers or one after the other.
type Server = (String, u32);

/// The server and the pane that a usage file's key names, if it is a tmux one.
fn tmux_pane(key: &str) -> Option<(Server, &str)> {
    let mut parts = key.strip_prefix("tmux:")?.rsplitn(3, ':');
    let (pane, pid, socket) = (parts.next()?, parts.next()?, parts.next()?);
    Some(((socket.to_owned(), pid.parse().ok()?), pane))
}

/// What the tmux servers behind some clients say.
#[derive(Debug, Default)]
pub struct Tmux {
    /// The usage key of the pane each client shows, by the client's pid.
    pub shown: BTreeMap<u32, String>,
    /// Every pane, shown or not, of each server that answered.
    panes: HashMap<Server, HashSet<String>>,
    /// The sockets, by file name, whose server did not answer.
    silent: HashSet<String>,
    not_tmux: HashSet<u32>,
}

impl Tmux {
    /// Asks each server once for its clients and all its panes. One that fails, takes too long or
    /// answers only in part has not answered.
    pub fn ask(procs: Procs, clients: &[u32]) -> Self {
        let sockets: BTreeSet<PathBuf> = procs
            .clients
            .iter()
            .filter(|proc| clients.contains(&proc.pid))
            .filter_map(|proc| socket_of(&proc.args))
            .collect();
        let mut tmux = Self {
            not_tmux: procs.not_tmux,
            ..Self::default()
        };
        for socket in sockets {
            let Some(name) = socket.file_name().and_then(|n| n.to_str()) else {
                continue;
            };
            let Some(path) = socket.to_str() else {
                continue;
            };
            // The socket by the server's own name for it, last as a path can have spaces.
            let clients = "client #{pid} #{pane_id} #{client_pid} #{socket_path}";
            let panes = "pane #{pid} #{pane_id} - #{socket_path}";
            let mut args = vec!["-S", path, "list-clients", "-F", clients];
            args.extend([";", "list-panes", "-a", "-F", panes]);
            args.extend([";", "display-message", "-p", "end"]);
            let heard = crate::hook::tmux(&args).and_then(|out| tmux.hear(&out));
            if heard.is_none() {
                tmux.silent.insert(name.to_owned());
            }
        }
        tmux
    }

    fn hear(&mut self, out: &str) -> Option<()> {
        let mut heard = Self::default();
        for line in out.strip_suffix("end")?.lines() {
            let words: Vec<&str> = line.splitn(5, ' ').collect();
            let [kind, pid, pane, client, socket] = words[..] else {
                return None;
            };
            let socket = Path::new(socket).file_name()?.to_str()?;
            match kind {
                "client" => {
                    let key = tmux_key(socket, pid, pane);
                    heard.shown.insert(client.parse().ok()?, key);
                }
                "pane" => {
                    let server = (socket.to_owned(), pid.parse().ok()?);
                    let panes = heard.panes.entry(server).or_default();
                    panes.insert(pane.to_owned());
                }
                _ => return None,
            }
        }
        self.shown.append(&mut heard.shown);
        for (server, panes) in heard.panes {
            self.panes.entry(server).or_default().extend(panes);
        }
        Some(())
    }

    /// Whether this pane is known to be gone: its server ended, or answered without it. A server
    /// nobody asked may still have it.
    fn is_gone(&self, key: &str) -> bool {
        let Some((server, pane)) = tmux_pane(key) else {
            return true;
        };
        match self.panes.get(&server) {
            Some(panes) => !panes.contains(pane),
            // Its pid says nothing here when it runs in another pid namespace.
            None if self.silent.contains(&server.0) => false,
            None => self.not_tmux.contains(&server.1) || !exists(server.1),
        }
    }
}

/// Only ESRCH says that no process has this pid.
fn exists(pid: u32) -> bool {
    let Ok(pid) = libc::pid_t::try_from(pid) else {
        return true;
    };
    let sent = unsafe { libc::kill(pid, 0) };
    sent == 0 || std::io::Error::last_os_error().raw_os_error() != Some(libc::ESRCH)
}

#[derive(Debug)]
struct TmuxProc {
    pid: u32,
    parent: u32,
    args: Vec<String>,
}

/// The processes that run on this host, and what finds a pane's tmux client among them.
#[derive(Debug, Default)]
pub struct Procs {
    clients: Vec<TmuxProc>,
    /// Those whose name was read and is no tmux at all, client or server.
    not_tmux: HashSet<u32>,
}

impl Procs {
    /// None when the list could not be read, or not to its end.
    pub fn read() -> Option<Self> {
        Self::list().filter(|procs| procs.not_tmux.contains(&std::process::id()))
    }

    #[cfg(target_os = "linux")]
    fn list() -> Option<Self> {
        /// None for a process that ended while the list was read, or that this user may not see.
        fn part(pid: u32, name: &str) -> std::io::Result<Option<String>> {
            match std::fs::read(format!("/proc/{pid}/{name}")) {
                Ok(bytes) => Ok(Some(String::from_utf8_lossy(&bytes).into_owned())),
                Err(err)
                    if matches!(
                        err.raw_os_error(),
                        Some(libc::ENOENT | libc::ESRCH | libc::EPERM | libc::EACCES)
                    ) =>
                {
                    Ok(None)
                }
                Err(err) => Err(err),
            }
        }
        let mut procs = Self::default();
        for entry in std::fs::read_dir("/proc").ok()? {
            let name = entry.ok()?.file_name();
            let Some(pid) = name.to_str().and_then(|name| name.parse().ok()) else {
                continue;
            };
            let Some(comm) = part(pid, "comm").ok()? else {
                continue;
            };
            if !procs.note(pid, comm.trim_end()) {
                continue;
            }
            let (Some(stat), Some(args)) = (part(pid, "stat").ok()?, part(pid, "cmdline").ok()?)
            else {
                continue;
            };
            // `pid (name) state parent ...`, where the name may have spaces and brackets.
            let parent = stat.rsplit(") ").next()?.split(' ').nth(1)?.parse().ok()?;
            let args = args.split_terminator('\0').map(str::to_owned).collect();
            procs.clients.push(TmuxProc { pid, parent, args });
        }
        Some(procs)
    }

    #[cfg(not(target_os = "linux"))]
    fn list() -> Option<Self> {
        let args = ["-axwwo", "pid=,ppid=,ucomm=,args="];
        crate::hook::output(&["ps", "/bin/ps"], &args).map(|out| Self::parse(&out))
    }

    #[cfg(any(test, not(target_os = "linux")))]
    fn parse(out: &str) -> Self {
        let mut procs = Self::default();
        for (pid, parent, name, args) in out.lines().filter_map(ps_line) {
            if procs.note(pid, name) {
                let args = args.split_whitespace().map(str::to_owned).collect();
                procs.clients.push(TmuxProc { pid, parent, args });
            }
        }
        procs
    }

    /// Notes a process by its name, and says whether it is a tmux client.
    fn note(&mut self, pid: u32, name: &str) -> bool {
        // tmux by another name still calls its server `NAME: server` on Linux.
        if !name.contains("tmux") && !name.ends_with(": server") {
            self.not_tmux.insert(pid);
        }
        // `tmux: client` where a program can name itself, which is on Linux.
        matches!(name, "tmux" | "tmux: client")
    }

    /// The tmux client a pane shows: its foreground process, or the one tmux child of that: a
    /// pane runs one under OpenRig's `sh -c ... tmux attach` wrapper, which is what Rex reports
    /// as the foreground process. With two, which one the pane shows is a guess, so there is none.
    pub fn client(&self, front: u32) -> Option<u32> {
        if self.clients.iter().any(|proc| proc.pid == front) {
            return Some(front);
        }
        let mut found = self.clients.iter().filter(|proc| proc.parent == front);
        found
            .next()
            .filter(|_| found.next().is_none())
            .map(|proc| proc.pid)
    }
}

/// A `ps` line as its pid, parent, name and command line.
#[cfg(any(test, not(target_os = "linux")))]
fn ps_line(line: &str) -> Option<(u32, u32, &str, &str)> {
    fn word(text: &str) -> Option<(&str, &str)> {
        text.trim_start().split_once(char::is_whitespace)
    }
    let (pid, rest) = word(line)?;
    let (parent, rest) = word(rest)?;
    let (name, args) = word(rest).unwrap_or((rest.trim_start(), ""));
    Some((pid.parse().ok()?, parent.parse().ok()?, name, args))
}

/// The socket a tmux client talks to, from its command line: `-S path`, `-L name`, or the
/// default one.
fn socket_of(args: &[String]) -> Option<PathBuf> {
    if args.is_empty() {
        return None;
    }
    let dir = || {
        let base = std::env::var_os("TMUX_TMPDIR").unwrap_or_else(|| "/tmp".into());
        PathBuf::from(base).join(format!("tmux-{}", unsafe { libc::getuid() }))
    };
    for (i, word) in args.iter().enumerate() {
        let next = || args.get(i + 1);
        match word.as_str() {
            "-S" => return next().map(PathBuf::from),
            "-L" => return next().map(|name| dir().join(name)),
            w if w.starts_with("-S") => return Some(PathBuf::from(&w[2..])),
            w if w.starts_with("-L") => return Some(dir().join(&w[2..])),
            _ => {}
        }
    }
    Some(dir().join("default"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture(name: &str) -> serde_json::Value {
        let path = format!(
            "{}/tests/fixtures/harness/usage/{name}",
            env!("CARGO_MANIFEST_DIR")
        );
        serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap()
    }

    fn parse(harness: &str, payload: &serde_json::Value) -> Option<Usage> {
        crate::harness::by_name(harness).unwrap().usage(payload)
    }

    #[test]
    fn a_wrappers_tmux_child_is_its_client() {
        let procs = Procs::parse(
            "    1     0 launchd          /sbin/launchd\n  \
             200     1 tmux             tmux -L seats new-session -d\n  \
             310   100 sh               /bin/sh -c tmux attach\n  \
             311   310 tmux             /usr/local/bin/tmux -L seats attach\n  \
             320   100 sh               /bin/sh -c tail\n  \
             321   320 tail             tail -f tmux\n  \
             330   100 tmux             /Apps/My Tool/tmux attach\n  \
             410   400 sh               sh\n  \
             411   410 tmux             tmux attach\n  \
             412   410 tmux             tmux attach\n  \
             500   100 zsh\n  \
             garbage\n",
        );
        assert_eq!(procs.client(310), Some(311), "tmux under its wrapper");
        assert_eq!(procs.client(320), None, "a wrapper of something else");
        assert_eq!(procs.client(311), Some(311), "tmux itself in front");
        assert_eq!(procs.client(100), Some(330), "a path with a space");
        assert_eq!(
            procs.client(410),
            None,
            "two tmux children: which is shown is a guess"
        );
        assert_eq!(Procs::default().client(1), None);
        assert_eq!(
            procs.not_tmux,
            HashSet::from([1, 310, 320, 321, 410, 500]),
            "every pid read, but tmux's own"
        );
    }

    #[test]
    fn a_client_is_known_by_the_name_linux_shows_too_and_a_server_is_not_one() {
        let mut procs = Procs::default();
        assert!(procs.note(10, "tmux"));
        assert!(procs.note(11, "tmux: client"));
        assert!(!procs.note(12, "tmux: server"));
        assert!(!procs.note(13, "sh"));
        assert!(!procs.note(14, "mux: server"), "tmux by another name");
        assert_eq!(procs.not_tmux, HashSet::from([13]));
    }

    #[test]
    fn this_hosts_processes_are_read_whole() {
        let procs = Procs::read().expect("a list with this process in it");
        assert!(
            procs
                .not_tmux
                .contains(&std::os::unix::process::parent_id())
        );
    }

    fn full() -> Usage {
        Usage {
            model: Some("Opus 5.5".into()),
            effort: Some("xhigh".into()),
            ctx_pct: Some(42),
            ctx_window: Some(200_000),
            tok: Some(84_210),
            cost_usd: Some(1.2345),
            quota_5h: Some(17),
            ..Usage::default()
        }
    }

    #[test]
    fn a_report_round_trips_and_leaves_out_what_is_not_set() {
        let report = full().to_report();
        assert_eq!(
            report,
            r#"{"v":1,"m":"Opus 5.5","e":"xhigh","c":42,"w":200000,"t":84210,"u":1.2345,"q":17}"#
        );
        assert!(report.len() < 130);
        assert_eq!(Usage::from_report(&report), Some(full()));
        let part = Usage {
            model: Some("grok-build-1".into()),
            ctx_pct: Some(12),
            ..Usage::default()
        };
        assert_eq!(part.to_report(), r#"{"v":1,"m":"grok-build-1","c":12}"#);
        assert_eq!(Usage::from_report(&part.to_report()), Some(part));
    }

    #[test]
    fn a_report_holds_every_figure_to_its_range_on_both_ends() {
        let long = Usage {
            model: Some(format!("a\u{7}b\n{}", "m".repeat(100))),
            ctx_pct: Some(250),
            quota_5h: Some(101),
            cost_usd: Some(0.123_456_789),
            ..Usage::default()
        };
        let back = Usage::from_report(&long.to_report()).unwrap();
        assert_eq!(back.model.as_deref().map(|m| m.chars().count()), Some(64));
        assert!(!back.model.unwrap().contains(['\u{7}', '\n']));
        assert_eq!(
            (back.ctx_pct, back.quota_5h, back.cost_usd),
            (Some(100), Some(100), Some(0.1235))
        );
        // A document that did not come from to_report is held to the same ranges.
        let wild = Usage::from_report(r#"{"v":1,"m":"\u0007x","c":250,"u":-3,"q":-5}"#).unwrap();
        let effort = |text: &str| Usage::from_report(text).and_then(|u| u.effort);
        assert_eq!(
            effort(&format!(r#"{{"v":1,"e":"a\u0007b{}"}}"#, "e".repeat(30))),
            Some(format!("ab{}", "e".repeat(10))),
            "control characters dropped, 12 characters kept"
        );
        assert_eq!(
            effort(r#"{"v":1,"e":"  ","c":1}"#),
            None,
            "blank is no effort"
        );
        assert_eq!(effort(r#"{"v":1,"e":3,"c":1}"#), None, "text only");
        assert_eq!(
            (
                wild.model.as_deref(),
                wild.ctx_pct,
                wild.cost_usd,
                wild.quota_5h
            ),
            (Some("x"), Some(100), None, Some(0))
        );
        assert_eq!(
            Usage {
                cost_usd: Some(f64::NAN),
                ..Usage::default()
            }
            .to_report(),
            r#"{"v":1}"#
        );
    }

    #[test]
    fn a_report_that_is_not_this_versions_or_is_too_big_is_not_read() {
        for text in [
            "",
            "{",
            "[]",
            r#"{"c":1}"#,
            r#"{"v":2,"c":1}"#,
            r#"{"v":1}"#,
            r#"{"v":1,"m":"  "}"#,
        ] {
            assert_eq!(Usage::from_report(text), None, "{text:?}");
        }
        let big = format!(r#"{{"v":1,"m":"x","pad":"{}"}}"#, "p".repeat(REPORT_MAX));
        assert_eq!(Usage::from_report(&big), None, "over {REPORT_MAX} bytes");
    }

    #[test]
    fn a_models_alias_is_an_exact_match_of_the_reported_name_and_the_raw_name_stays() {
        let models = BTreeMap::from([
            ("claude-opus-5-5".to_owned(), "opus-5.5".to_owned()),
            ("Opus 5.5".to_owned(), "opus-5.5".to_owned()),
            ("blank".to_owned(), "  ".to_owned()),
        ]);
        let seen = |name: &str| {
            let mut usage = Usage {
                model: Some(name.into()),
                ..Usage::default()
            };
            usage.alias(&models);
            (
                usage.model.clone().unwrap(),
                usage.shown_model().map(str::to_owned),
            )
        };
        assert_eq!(
            seen("claude-opus-5-5"),
            ("claude-opus-5-5".into(), Some("opus-5.5".into()))
        );
        assert_eq!(
            seen("Opus 5.5").1.as_deref(),
            Some("opus-5.5"),
            "both spellings, one name"
        );
        assert_eq!(
            seen("claude-opus-5-5-x").1.as_deref(),
            Some("claude-opus-5-5-x"),
            "exact, not a prefix"
        );
        assert_eq!(
            seen("opus 5.5").1.as_deref(),
            Some("opus 5.5"),
            "exact, not case-folded"
        );
        assert_eq!(
            seen("blank").1.as_deref(),
            Some("blank"),
            "a blank alias is no alias"
        );
        let json = serde_json::to_value(Usage {
            model: Some("m".into()),
            ..Usage::default()
        })
        .unwrap();
        assert!(
            json.get("model_display").is_none(),
            "only when an alias applies"
        );
        assert!(
            !Usage {
                model_display: Some("x".into()),
                model: Some("m".into()),
                ..Usage::default()
            }
            .to_report()
            .contains('x'),
            "an alias never goes on the wire"
        );
    }

    /// A rollout of `pad` bytes of other events after its last `turn_context`, which says `effort`.
    fn rollout_with(dir: &Path, effort: &str, pad: usize) -> serde_json::Value {
        let path = dir.join("rollout.jsonl");
        let mut text = format!(
            "{{\"timestamp\":\"t\",\"type\":\"turn_context\",\"payload\":{{\"model\":\"m\",\"effort\":\"{effort}\"}}}}\n"
        );
        let filler = format!(
            "{{\"type\":\"response_item\",\"payload\":{{\"text\":\"{}\"}}}}\n",
            "x".repeat(9_000)
        );
        while text.len() < pad {
            text.push_str(&filler);
        }
        text.push_str(
            r#"{"type":"event_msg","payload":{"type":"token_count","info":{"last_token_usage":{"input_tokens":5,"total_tokens":5},"model_context_window":475000}}}"#,
        );
        text.push('\n');
        std::fs::write(&path, text).unwrap();
        serde_json::json!({ "hook_event_name": "Stop", "model": "m", "transcript_path": path })
    }

    const COUNT: &str = r#"{"type":"event_msg","payload":{"type":"token_count","info":{"last_token_usage":{"input_tokens":5,"total_tokens":5},"model_context_window":475000}}}"#;

    fn context(effort: &str) -> String {
        format!(r#"{{"type":"turn_context","payload":{{"model":"m"{effort}}}}}"#)
    }

    fn stop_for(dir: &Path, lines: &[String]) -> serde_json::Value {
        let path = dir.join("rollout.jsonl");
        std::fs::write(&path, lines.join("\n") + "\n").unwrap();
        serde_json::json!({ "hook_event_name": "Stop", "model": "m", "transcript_path": path })
    }

    #[test]
    fn codex_stops_at_the_latest_turn_context_whether_it_has_an_effort_or_not() {
        let dir = tempfile::tempdir().unwrap();
        let older = context(r#","effort":"high""#);
        for (what, latest) in [
            ("null", context(r#","effort":null"#)),
            ("missing", context("")),
            ("empty", context(r#","effort":"""#)),
            ("blank", context(r#","effort":"  ""#)),
        ] {
            let stop = stop_for(dir.path(), &[older.clone(), latest, COUNT.to_owned()]);
            assert_eq!(
                parse("codex", &stop).and_then(|u| u.effort),
                None,
                "{what}: not the older high"
            );
        }
        let stop = stop_for(
            dir.path(),
            &[context(r#","effort":"low""#), COUNT.to_owned()],
        );
        assert_eq!(
            parse("codex", &stop).and_then(|u| u.effort).as_deref(),
            Some("low")
        );
    }

    #[test]
    fn codex_keeps_a_token_count_that_starts_exactly_on_the_tail_boundary() {
        let dir = tempfile::tempdir().unwrap();
        // The count's line starts at the byte the last TAIL bytes start at, and the rest of the
        // file, up to the end, is lines with no token_count in them.
        let tail = super::super::codex::TAIL as usize;
        let rest = tail - COUNT.len() - 1;
        let mut lines = vec![context(r#","effort":"high""#), "x".repeat(300)];
        lines.push(COUNT.to_owned());
        lines.push("y".repeat(rest - 1));
        let stop = stop_for(dir.path(), &lines);
        let len = std::fs::metadata(dir.path().join("rollout.jsonl"))
            .unwrap()
            .len() as usize;
        let text = std::fs::read_to_string(dir.path().join("rollout.jsonl")).unwrap();
        assert_eq!(
            text.find(COUNT).unwrap(),
            len - tail,
            "the count starts on the boundary"
        );
        let usage = parse("codex", &stop).unwrap();
        assert_eq!(usage.tok, Some(5), "TOK is read");
        assert_eq!(usage.ctx_window, Some(475_000));
        assert_eq!(usage.effort.as_deref(), Some("high"), "and the effort too");
    }

    #[test]
    fn codex_reads_effort_back_from_its_last_turn_context_up_to_2_mib_and_not_past() {
        let dir = tempfile::tempdir().unwrap();
        let effort = |pad: usize| {
            let stop = rollout_with(dir.path(), "ultra", pad);
            parse("codex", &stop).and_then(|u| u.effort)
        };
        assert_eq!(effort(0).as_deref(), Some("ultra"), "inside the tail");
        assert_eq!(
            effort(500_000).as_deref(),
            Some("ultra"),
            "a few chunks back"
        );
        assert_eq!(
            effort(2 * 1024 * 1024 - 20_000).as_deref(),
            Some("ultra"),
            "at the bound"
        );
        assert_eq!(
            effort(2 * 1024 * 1024 + 70_000),
            None,
            "past it, nothing, not a guess"
        );
        let stop = rollout_with(dir.path(), "ultra", 3 * 1024 * 1024);
        assert!(
            parse("codex", &stop).is_some_and(|u| u.tok == Some(5)),
            "the figures are still read"
        );
    }

    #[test]
    fn a_report_is_due_on_a_change_after_5_seconds_or_at_a_turn_end() {
        let now = Utc::now();
        let sent = |ago: i64, usage: &Usage| Sent::new(usage, now - chrono::Duration::seconds(ago));
        let (a, b) = (
            full(),
            Usage {
                ctx_pct: Some(43),
                ..full()
            },
        );
        assert!(due(None, &a, now, false), "never sent");
        assert!(
            !due(Some(&sent(600, &a)), &a, now, true),
            "the same figures, even at a turn end"
        );
        assert!(
            !due(Some(&sent(4, &a)), &b, now, false),
            "a change inside 5 s waits"
        );
        assert!(
            due(Some(&sent(5, &a)), &b, now, false),
            "a change after 5 s goes"
        );
        assert!(
            due(Some(&sent(1, &a)), &b, now, true),
            "a turn end does not wait"
        );
        let mut broken = sent(0, &a);
        broken.ts = "later".into();
        assert!(
            due(Some(&broken), &b, now, false),
            "an unreadable time does not hold a report"
        );
    }

    #[test]
    fn a_change_below_what_the_wire_carries_is_not_a_change() {
        let now = Utc::now();
        let a = Usage {
            cost_usd: Some(0.543476),
            ..full()
        };
        let b = Usage {
            cost_usd: Some(0.543480),
            ..full()
        };
        assert_ne!(a, b);
        assert_eq!(a.to_report(), b.to_report(), "four decimals");
        let sent = Sent::new(&a, now - chrono::Duration::seconds(60));
        assert!(
            !due(Some(&sent), &b, now, true),
            "even at a turn end, after a minute"
        );
        let c = Usage {
            cost_usd: Some(0.5436),
            ..full()
        };
        assert!(
            due(Some(&sent), &c, now, false),
            "a figure the wire does carry"
        );
    }

    fn age(path: &Path, by: chrono::Duration) {
        std::fs::File::options()
            .write(true)
            .open(path)
            .unwrap()
            .set_modified(SystemTime::from(Utc::now() - by))
            .unwrap();
    }

    #[test]
    fn a_live_panes_lock_is_never_aged_out_from_under_its_holder() {
        let dir = tempfile::tempdir().unwrap();
        let now = Utc::now();
        write(dir.path(), "block:live", "claude-code", &full(), None, now).unwrap();
        let held = PaneLock::take(dir.path(), "block:live", Duration::from_millis(50)).unwrap();
        let lock = lock_path(dir.path(), "block:live");
        age(&lock, ORPHAN_AFTER * 3);
        let live = Live {
            blocks: BTreeSet::from(["block:live".to_owned()]),
            tmux: None,
        };
        let mut files = Files::default();
        files.read(dir.path(), Some(&live), now);
        assert!(
            lock.exists(),
            "the pane's file is there: its lock stays, held or not"
        );
        assert!(
            PaneLock::take(dir.path(), "block:live", Duration::from_millis(30)).is_none(),
            "and is still the one lock"
        );
        // The pane's file goes with its pane, but a held lock is not taken from its holder.
        std::fs::remove_file(dir.path().join("usage/block-live.json")).unwrap();
        files.read(dir.path(), Some(&live), now);
        assert!(lock.exists(), "held");
        drop(held);
        // Gone on the first read after nobody holds it. Another test's fork can still carry a
        // copy of the descriptor until it execs, which holds the lock a moment after the holder
        // let go, so the reads go on until that copy is closed.
        let until = std::time::Instant::now() + Duration::from_secs(10);
        files.read(dir.path(), Some(&live), now);
        while lock.exists() {
            assert!(
                std::time::Instant::now() < until,
                "old, unheld and without its pane's file: gone"
            );
            std::thread::sleep(Duration::from_millis(5));
            files.read(dir.path(), Some(&live), now);
        }
    }

    #[test]
    fn a_caller_waiting_on_a_lock_that_is_removed_takes_the_new_one_not_the_old() {
        let dir = tempfile::tempdir().unwrap();
        let first = PaneLock::take(dir.path(), "block:x", Duration::from_millis(50)).unwrap();
        let waiter = std::thread::scope(|scope| {
            let waiter =
                scope.spawn(|| PaneLock::take(dir.path(), "block:x", Duration::from_secs(3)));
            std::thread::sleep(Duration::from_millis(100));
            std::fs::remove_file(lock_path(dir.path(), "block:x")).unwrap();
            drop(first);
            waiter.join().unwrap()
        });
        assert!(
            waiter.is_some(),
            "it retried onto the file that is there now"
        );
        assert!(
            PaneLock::take(dir.path(), "block:x", Duration::from_millis(30)).is_none(),
            "so a third caller finds that one held, not a lock on the removed file"
        );
    }

    #[test]
    fn what_was_last_sent_survives_each_write_and_is_read_back() {
        let dir = tempfile::tempdir().unwrap();
        let now = Utc::now();
        let mark = Sent::new(&full(), now);
        write(
            dir.path(),
            "block:x",
            "claude-code",
            &Usage {
                ctx_pct: Some(43),
                ..full()
            },
            Some(mark),
            now,
        )
        .unwrap();
        let sent = sent_by(dir.path(), "block:x").unwrap();
        assert_eq!(
            sent.usage.ctx_pct,
            Some(42),
            "the file keeps what Rex was told, not the latest"
        );
        assert!(sent_by(dir.path(), "block:none").is_none());
    }

    #[test]
    fn claude_and_grok_read_their_status_line() {
        assert_eq!(
            parse("claude", &fixture("claude-statusline.json")),
            Some(Usage {
                model: Some("Opus 5.5".into()),
                effort: Some("high".into()),
                ctx_pct: Some(7),
                ctx_window: Some(1_000_000),
                tok: Some(67910),
                cost_usd: Some(0.543476),
                quota_5h: Some(5),
                ..Usage::default()
            })
        );
        assert_eq!(
            parse("grok", &fixture("grok-statusline.json")),
            Some(Usage {
                model: Some("grok-build-1".into()),
                effort: Some("xhigh".into()),
                ctx_pct: Some(12),
                ..Usage::default()
            }),
            "what grok does not report stays blank"
        );
        assert_eq!(parse("claude", &serde_json::json!({ "cwd": "/x" })), None);
        assert_eq!(
            parse("claude", &fixture("claude-statusline-start.json")),
            Some(Usage {
                model: Some("Opus 5.5".into()),
                effort: Some("high".into()),
                ctx_window: Some(1_000_000),
                ..Usage::default()
            }),
            "before the first request: 0 tokens and a cost of 0 are blank, not 0"
        );
    }

    #[test]
    fn pi_reads_its_extensions_turn_end_and_a_zero_cost_is_blank() {
        assert_eq!(
            parse("pi", &fixture("pi-turn-end.json")),
            Some(Usage {
                model: Some("claude-sonnet-5-5".into()),
                effort: Some("medium".into()),
                ctx_pct: Some(14),
                ctx_window: Some(200_000),
                // input 25927 + cacheRead 1152 + cacheWrite 0; not the context's 27111, which
                // counts the reply's 32 too.
                tok: Some(27079),
                cost_usd: None,
                quota_5h: None,
                ..Usage::default()
            })
        );
    }

    #[test]
    fn codex_reads_the_last_token_count_in_its_rollouts_end_as_its_footer_does() {
        let rollout = format!(
            "{}/tests/fixtures/harness/usage/codex-rollout.jsonl",
            env!("CARGO_MANIFEST_DIR")
        );
        let stop = serde_json::json!({
            "hook_event_name": "Stop", "model": "gpt-5.5-codex", "transcript_path": rollout,
        });
        assert_eq!(
            parse("codex", &stop),
            Some(Usage {
                model: Some("gpt-5.5-codex".into()),
                effort: Some("high".into()),
                // (32495 - 12000) / (475000 - 12000) = 4.43%, as the footer's `Context 4% used`.
                ctx_pct: Some(4),
                ctx_window: Some(475_000),
                tok: Some(32490),
                cost_usd: None,
                quota_5h: Some(12),
                ..Usage::default()
            })
        );
        let gone =
            serde_json::json!({ "model": "gpt-5.5-codex", "transcript_path": "/nonexistent" });
        assert_eq!(
            parse("codex", &gone),
            Some(Usage {
                model: Some("gpt-5.5-codex".into()),
                ..Usage::default()
            }),
            "no rollout: the model alone"
        );
    }

    #[test]
    fn a_pane_is_keyed_by_its_block_outside_tmux_and_by_its_tmux_server_and_pane_inside() {
        assert_eq!(
            own_key(None, None, Some("block:01a1")).as_deref(),
            Some("block:01a1")
        );
        assert_eq!(
            own_key(
                Some("/tmp/tmux-501/default,1234,0"),
                Some("%3"),
                Some("block:stale")
            )
            .as_deref(),
            Some("tmux:default:1234:%3"),
            "inside tmux, REX_BLOCK is the server's pane, not this one"
        );
        assert_ne!(
            own_key(Some("/tmp/tmux-501/default,5678,0"), Some("%3"), None),
            own_key(Some("/tmp/tmux-501/default,1234,0"), Some("%3"), None),
            "a restarted server's %3 is another pane"
        );
        assert_eq!(
            own_key(Some("/tmp/tmux-501/default,1,0"), None, Some("block:x")),
            None
        );
        assert_eq!(
            own_key(Some("/tmp/tmux-501/default"), Some("%3"), None),
            None
        );
        assert_eq!(own_key(None, None, Some("")), None);
    }

    fn heard(out: &str) -> Option<Tmux> {
        let mut tmux = Tmux::default();
        tmux.hear(out).map(|()| tmux)
    }

    #[test]
    fn a_tmux_client_is_joined_to_its_server_and_pane() {
        let tmux = heard("client 1234 %3 4242 /tmp/my dir/seats\nend").unwrap();
        assert_eq!(
            tmux.shown.get(&4242),
            own_key(Some("/tmp/my dir/seats,1234,0"), Some("%3"), None).as_ref(),
            "the key the pane's own `rexboard usage` wrote"
        );
    }

    #[test]
    fn a_tmux_answer_counts_only_when_it_is_whole() {
        let mut tmux = Tmux::default();
        for part in [
            "",
            "client 1234 %3 4242 /tmp/s\npane 1234 %3 - /tmp/s",
            "client 1234 %3 4242 /tmp/s\npane 1234 %3 - /tmp/s\npane 12",
            "no server running on /tmp/tmux-501/default",
            "pane 1234 %3 - /tmp/s\nsomething else\nend",
            "pane x %3 - /tmp/s\nend",
            "pane 1234 %3 - \nend",
        ] {
            assert_eq!(tmux.hear(part), None, "{part:?}");
            assert!(tmux.shown.is_empty() && tmux.panes.is_empty());
        }
    }

    #[test]
    fn a_tmux_clients_socket_comes_from_its_command_line() {
        let socket = |args: &str| {
            let args: Vec<String> = args.split_whitespace().map(str::to_owned).collect();
            socket_of(&args)
        };
        let named = |args: &str| socket(args).map(|p| p.file_name().unwrap().to_owned());
        assert_eq!(named("tmux attach -t seat").unwrap(), "default");
        assert_eq!(
            named("/opt/homebrew/bin/tmux -L sysmon attach -t sysmon").unwrap(),
            "sysmon"
        );
        assert_eq!(named("tmux -Lseats attach").unwrap(), "seats");
        assert_eq!(
            socket("tmux -S /var/run/s attach"),
            Some(PathBuf::from("/var/run/s"))
        );
        assert_eq!(socket(""), None, "the client is gone");
    }

    #[test]
    fn a_tmux_pane_is_gone_only_when_its_server_ended_or_answered_without_it() {
        let mut child = Command::new("true").spawn().unwrap();
        let ended = child.id();
        child.wait().unwrap();
        let runs = std::process::id();
        let gone = |tmux: Option<&Tmux>, server: u32, pane: &str| {
            let key = tmux_key("seats", &server.to_string(), pane);
            tmux.is_some_and(|tmux| tmux.is_gone(&key))
        };
        let silent = Tmux::default();
        assert!(!gone(Some(&silent), runs, "%5"), "nobody asked its server");
        assert!(gone(Some(&silent), ended, "%5"), "its server ended");
        let answered = heard(&format!(
            "client {runs} %3 4242 /tmp/seats\npane {runs} %3 - /tmp/seats\n\
             pane {runs} %5 - /tmp/seats\nend"
        ));
        assert!(
            !gone(answered.as_ref(), runs, "%5"),
            "in a window not shown"
        );
        assert!(gone(answered.as_ref(), runs, "%6"), "not in the answer");
        let other = answered.map(|tmux| tmux.is_gone(&format!("tmux:other:{runs}:%6")));
        assert_eq!(other, Some(false), "another server with its pid");
        let mut twins = Tmux::default();
        for pane in ["%1", "%2"] {
            twins.hear(&format!("pane 10 {pane} - /tmp/seats\nend"));
        }
        assert!(
            !gone(Some(&twins), 10, "%1") && !gone(Some(&twins), 10, "%2"),
            "two containers with one name and one pid"
        );
        let reused = Tmux {
            not_tmux: HashSet::from([runs]),
            ..Tmux::default()
        };
        assert!(
            gone(Some(&reused), runs, "%5"),
            "its pid is another program"
        );
        assert!(exists(1), "one this user may not signal");
    }

    #[test]
    fn a_file_that_cannot_be_read_now_is_not_removed() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        write(dir.path(), "block:a", "codex", &full(), None, Utc::now()).unwrap();
        let path = dir.path().join("usage/block-a.json");
        age(&path, ORPHAN_AFTER * 3);
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o000)).unwrap();
        let live = Live {
            blocks: BTreeSet::from(["block:a".to_owned()]),
            tmux: None,
        };
        Files::default().read(dir.path(), Some(&live), Utc::now());
        assert!(path.exists());
    }

    #[test]
    fn a_scan_that_did_not_look_at_tmux_removes_no_tmux_file() {
        let dir = tempfile::tempdir().unwrap();
        let now = Utc::now();
        let usage = dir.path().join("usage");
        for key in ["tmux:seats:x:%5", "block:gone"] {
            write(dir.path(), key, "codex", &full(), None, now).unwrap();
        }
        std::fs::write(usage.join("tmux-seats-1--6.json"), "{").unwrap();
        for file in std::fs::read_dir(&usage).unwrap() {
            age(&file.unwrap().path(), ORPHAN_AFTER * 3);
        }
        let mut live = Live::default();
        let left = |live: &Live| {
            Files::default().read(dir.path(), Some(live), now);
            let mut names: Vec<_> = std::fs::read_dir(&usage)
                .unwrap()
                .map(|file| file.unwrap().file_name().into_string().unwrap())
                .collect();
            names.sort();
            names
        };
        assert_eq!(
            left(&live),
            ["tmux-seats-1--6.json", "tmux-seats-x--5.json"],
            "the plain pane's went"
        );
        live.tmux = Some(Tmux::default());
        assert!(left(&live).is_empty(), "no server and no usage in them");
    }

    #[test]
    fn written_usage_reads_back_at_any_age_while_its_pane_lives() {
        let dir = tempfile::tempdir().unwrap();
        let now = Utc::now();
        let usage = Usage {
            model: Some("Opus 5.5".into()),
            ctx_pct: Some(7),
            tok: Some(67910),
            ..Usage::default()
        };
        write(
            dir.path(),
            "tmux:default:1234:%3",
            "claude-code",
            &usage,
            None,
            now,
        )
        .unwrap();
        std::fs::write(dir.path().join("usage/broken.json"), "{").unwrap();
        let mut files = Files::default();
        let read = files.read(dir.path(), None, now);
        assert_eq!(read.len(), 1, "{read:?}");
        assert_eq!(read["tmux:default:1234:%3"], usage);
        let live = Live {
            tmux: Some(heard("pane 1234 %3 - /tmp/default\nend").unwrap()),
            ..Live::default()
        };
        let later = now + chrono::Duration::minutes(30);
        assert_eq!(
            files.read(dir.path(), Some(&live), later),
            read,
            "30 minutes idle, its last turn still stands"
        );
        let file =
            std::fs::read_to_string(dir.path().join("usage/tmux-default-1234--3.json")).unwrap();
        assert!(
            !file.contains("cost_usd"),
            "a figure not reported is left out: {file}"
        );
    }

    #[test]
    fn a_scan_rereads_only_a_changed_file_and_removes_one_no_live_pane_names() {
        let dir = tempfile::tempdir().unwrap();
        let now = Utc::now();
        let usage = |pct| Usage {
            ctx_pct: Some(pct),
            ..Usage::default()
        };
        write(
            dir.path(),
            "block:live",
            "claude-code",
            &usage(7),
            None,
            now,
        )
        .unwrap();
        write(
            dir.path(),
            "block:gone",
            "claude-code",
            &usage(9),
            None,
            now,
        )
        .unwrap();
        write(dir.path(), "block:new", "claude-code", &usage(3), None, now).unwrap();
        let usage_dir = dir.path().join("usage");
        std::fs::write(usage_dir.join("left.json.4242"), "{").unwrap();
        let age = |name: &str, by: chrono::Duration| {
            let at = SystemTime::from(now - by);
            std::fs::File::options()
                .write(true)
                .open(usage_dir.join(name))
                .unwrap()
                .set_modified(at)
                .unwrap();
        };
        let live = Live {
            blocks: BTreeSet::from(["block:live".to_owned()]),
            tmux: None,
        };
        let mut files = Files::default();
        assert_eq!(files.read(dir.path(), Some(&live), now).len(), 3);
        // Same modified time, new bytes: the scan keeps what it read.
        let path = usage_dir.join("block-live.json");
        let modified = std::fs::metadata(&path).unwrap().modified().unwrap();
        std::fs::write(
            &path,
            std::fs::read_to_string(&path).unwrap().replace("7", "8"),
        )
        .unwrap();
        std::fs::File::options()
            .write(true)
            .open(&path)
            .unwrap()
            .set_modified(modified)
            .unwrap();
        assert_eq!(
            files.read(dir.path(), Some(&live), now)["block:live"],
            usage(7)
        );
        write(
            dir.path(),
            "block:live",
            "claude-code",
            &usage(12),
            None,
            now,
        )
        .unwrap();
        age("block-live.json", chrono::Duration::seconds(-1));
        assert_eq!(
            files.read(dir.path(), Some(&live), now)["block:live"],
            usage(12),
            "a rewrite is read"
        );
        for name in ["block-live.json", "block-gone.json", "left.json.4242"] {
            age(name, ORPHAN_AFTER * 2);
        }
        let left = |files: &mut Files, live: Option<&Live>| {
            files.read(dir.path(), live, now);
            let mut names: Vec<_> = std::fs::read_dir(&usage_dir)
                .unwrap()
                .map(|e| e.unwrap().file_name().into_string().unwrap())
                .collect();
            names.sort();
            names
        };
        assert_eq!(
            left(&mut files, None).len(),
            4,
            "before the first snapshot nothing is removed"
        );
        assert_eq!(
            left(&mut files, Some(&live)),
            ["block-live.json", "block-new.json"],
            "a closed pane's old file and a stray temp file go; a live pane's stays at any age, \
             and a young one may be a pane the board has not seen yet"
        );
    }
}
