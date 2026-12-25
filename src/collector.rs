use std::collections::BTreeMap;
use std::io::{BufRead, BufReader, Read, Write};
use std::os::unix::process::CommandExt;
use std::process::{Child, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicI32, Ordering};
use std::sync::mpsc::{self, RecvTimeoutError, Sender};
use std::thread;
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use crate::error::{Error, Result};
use crate::event::{self, Event};
use crate::rex;

pub const OBSERVER: &str = concat!(
    include_str!("lua/lib.lua"),
    "\n",
    include_str!("lua/observer.lua")
);

const TICK: Duration = Duration::from_secs(30);
/// Three missed ticks means the host is gone.
const SILENCE: Duration = Duration::from_secs(90);
const MAX_BACKOFF: Duration = Duration::from_secs(30);

pub type HostId = String;

pub const LOCAL_NAMED: &str =
    "a host in `rex hosts` is named local, which means this machine here, so it is not asked";

#[derive(Debug)]
pub enum HostEvent {
    /// A parsed line and the object it came from.
    Event(Event, Value),
    /// The observer stopped; a new one starts after `retry_in`.
    Down { reason: String, retry_in: Duration },
    /// The stream cannot be read. The collector has stopped.
    Failed(Error),
}

/// Keeps one `rex [-S host] do - --all` observer alive for a host.
pub struct Collector {
    stop: Arc<AtomicBool>,
    pgid: Arc<AtomicI32>,
}

impl Collector {
    pub fn spawn(host: Option<String>, tx: Sender<(HostId, HostEvent)>) -> Self {
        let stop = Arc::new(AtomicBool::new(false));
        let pgid = Arc::new(AtomicI32::new(0));
        let (stop2, pgid2) = (stop.clone(), pgid.clone());
        thread::spawn(move || supervise(host, &tx, &stop2, &pgid2));
        Self { stop, pgid }
    }

    /// The observer for the host called `name`; `local` is this machine.
    pub fn of(name: &str, tx: Sender<(HostId, HostEvent)>) -> Self {
        Self::spawn((name != "local").then(|| name.to_owned()), tx)
    }

    /// The running observer's pid, which is also its process group; 0 between runs.
    pub fn pid(&self) -> i32 {
        self.pgid.load(Ordering::SeqCst)
    }

    /// For an event the board rejects: ends the running observer, so the host goes down and a new
    /// snapshot follows after the backoff.
    pub fn restart(&self, host: &str, err: &Error, event: &HostEvent) {
        if let HostEvent::Event(_, raw) = event {
            warn_restart(host, err, &raw.to_string());
        }
        kill_group(self.pid());
    }
}

impl Drop for Collector {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        kill_group(self.pgid.swap(0, Ordering::SeqCst));
    }
}

fn kill_group(pgid: i32) {
    if pgid > 0 {
        unsafe { libc::kill(-pgid, libc::SIGTERM) };
    }
}

fn supervise(
    host: Option<String>,
    tx: &Sender<(HostId, HostEvent)>,
    stop: &AtomicBool,
    pgid: &AtomicI32,
) {
    let id: HostId = host.clone().unwrap_or_else(|| "local".into());
    let send = |event| tx.send((id.clone(), event)).is_ok();
    let mut backoff = Duration::from_secs(1);
    while !stop.load(Ordering::SeqCst) {
        let started = Instant::now();
        let reason = match observe(host.as_deref(), stop, pgid, &send) {
            Ok(reason) => reason,
            Err(err) => {
                send(HostEvent::Failed(err));
                return;
            }
        };
        // A run that fails on every event dies fast, so only a run that outlived a tick resets.
        if started.elapsed() >= TICK {
            backoff = Duration::from_secs(1);
        }
        if stop.load(Ordering::SeqCst)
            || !send(HostEvent::Down {
                reason,
                retry_in: backoff,
            })
        {
            return;
        }
        let mut waited = Duration::ZERO;
        while waited < backoff && !stop.load(Ordering::SeqCst) {
            thread::sleep(Duration::from_millis(50));
            waited += Duration::from_millis(50);
        }
        backoff = (backoff * 2).min(MAX_BACKOFF);
    }
}

/// Runs one observer until it ends or goes silent, and returns why. Err means rex is missing or speaks another contract.
fn observe(
    host: Option<&str>,
    stop: &AtomicBool,
    pgid: &AtomicI32,
    send: &dyn Fn(HostEvent) -> bool,
) -> Result<String> {
    let mut child = match start(host) {
        Ok(child) => child,
        Err(err @ Error::RexNotFound(_)) => return Err(err),
        Err(err) => return Ok(err.to_string()),
    };
    pgid.store(child.id() as i32, Ordering::SeqCst);
    if stop.load(Ordering::SeqCst) {
        stop_child(&mut child, pgid);
        return Ok("stopped".into());
    }
    let stderr = last_line(child.stderr.take().expect("piped stderr"));
    let stdout = child.stdout.take().expect("piped stdout");
    let (lines_tx, lines) = mpsc::channel();
    thread::spawn(move || {
        for line in BufReader::new(stdout).lines() {
            if lines_tx.send(line).is_err() {
                break;
            }
        }
    });
    let mut version = "version unknown".to_owned();
    let reason = loop {
        match lines.recv_timeout(SILENCE) {
            Ok(Ok(line)) if line.trim().is_empty() => {}
            Ok(Ok(line)) => match event::parse(&line, &version) {
                Ok((event, raw)) => {
                    if let Event::Snapshot {
                        rex_version: Some(v),
                        ..
                    } = &event
                    {
                        version.clone_from(v);
                    }
                    if !send(HostEvent::Event(event, raw)) {
                        break "stopped".to_owned();
                    }
                }
                Err(err @ Error::ContractMismatch(_)) => {
                    stop_child(&mut child, pgid);
                    return Err(err);
                }
                Err(err) => {
                    warn_restart(host.unwrap_or("local"), &err, &line);
                    break err.to_string();
                }
            },
            Ok(Err(err)) => break format!("read failed: {err}"),
            Err(RecvTimeoutError::Timeout) => {
                break format!("no line for {}s", SILENCE.as_secs());
            }
            Err(RecvTimeoutError::Disconnected) => break "observer exited".to_owned(),
        }
    };
    if reason == "observer exited" {
        exit_soon(&mut child);
    }
    let status = stop_child(&mut child, pgid);
    let mut reason = status.map_or(reason.clone(), |s| format!("{reason} ({s})"));
    if let Some(line) = stderr.join().ok().flatten() {
        reason = format!("{reason}: {line}");
    }
    Ok(reason)
}

fn warn_restart(host: &str, err: &Error, line: &str) {
    let line: String = line.chars().take(500).collect();
    eprintln!("warning: {host}: {err}; restarting its observer: {line}");
}

/// The last non-empty stderr line, skipping the banner `rex do` prints when it starts listening.
fn last_line(pipe: impl Read + Send + 'static) -> thread::JoinHandle<Option<String>> {
    thread::spawn(move || {
        BufReader::new(pipe)
            .lines()
            .map_while(std::result::Result::ok)
            .map(|line| line.trim().to_owned())
            .filter(|line| !line.is_empty() && !line.starts_with("listening:"))
            .last()
    })
}

fn start(host: Option<&str>) -> Result<Child> {
    let rex = rex::locate()?;
    let mut cmd = rex::command(&rex);
    if let Some(host) = host {
        cmd.args(["-S", host]);
    }
    cmd.args(["do", "-", "--all", "--fail-fast"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .process_group(0);
    let mut child = rex::spawn(&mut cmd)
        .map_err(|err| Error::RexNotFound(format!("could not run {}: {err}", rex.display())))?;
    let mut stdin = child.stdin.take().expect("piped stdin");
    if let Err(err) = stdin.write_all(OBSERVER.as_bytes()) {
        kill_group(child.id() as i32);
        let _ = child.wait();
        return Err(err.into());
    }
    Ok(child)
}

/// stdout can close a moment before the process is reaped; wait up to 1s so the reason has its status.
fn exit_soon(child: &mut Child) {
    for _ in 0..100 {
        if child.try_wait().ok().flatten().is_some() {
            return;
        }
        thread::sleep(Duration::from_millis(10));
    }
}

fn stop_child(child: &mut Child, pgid: &AtomicI32) -> Option<std::process::ExitStatus> {
    let status = child.try_wait().ok().flatten();
    kill_group(pgid.swap(0, Ordering::SeqCst));
    let _ = child.wait();
    status
}

/// A server with several names shows under `local`, else the first; one with no id never merges.
#[derive(Debug, Default)]
pub struct Servers {
    seen: BTreeMap<HostId, Seen>,
    shown_under: BTreeMap<HostId, HostId>,
}

#[derive(Debug)]
struct Seen {
    server: String,
    connected: bool,
}

/// What one host event changes besides the board applying it.
#[derive(Debug, Default, PartialEq)]
pub struct Step {
    /// The event is from a name shown under another, so the board does not take it.
    pub skip: bool,
    pub forget: Vec<HostId>,
    /// Names whose panes show under another from now, with that name.
    pub hid: Vec<(HostId, HostId)>,
    /// Hidden names to observe again, as their panes no longer show under another.
    pub restart: Vec<HostId>,
}

fn rank(host: &str) -> (bool, &str) {
    (host != "local", host)
}

impl Servers {
    pub fn take(&mut self, host: &str, event: &HostEvent) -> Step {
        let mut step = Step::default();
        match event {
            HostEvent::Event(Event::Snapshot { .. }, line) => {
                self.reached(host, line["server"].as_str());
                if let Some(first) = self.shown_as(host).map(str::to_owned) {
                    step.skip = true;
                    step.forget.push(host.to_owned());
                    self.shown_under.insert(host.to_owned(), first.clone());
                    step.hid.push((host.to_owned(), first));
                } else {
                    self.shown_under.remove(host);
                    for (other, connected) in self.others(host) {
                        step.forget.push(other.clone());
                        if connected {
                            self.shown_under.insert(other.clone(), host.to_owned());
                            step.hid.push((other, host.to_owned()));
                        }
                    }
                }
            }
            HostEvent::Down { .. } | HostEvent::Failed(_) => self.lost(host),
            HostEvent::Event(..) => step.skip = self.shown_under.contains_key(host),
        }
        step.restart = self.release();
        step
    }

    /// Drops a name that left `rex hosts`; returns the hidden names to observe again.
    pub fn remove(&mut self, host: &str) -> Vec<HostId> {
        self.seen.remove(host);
        self.shown_under.remove(host);
        self.release()
    }

    pub fn reached(&mut self, host: &str, server: Option<&str>) {
        match server.filter(|server| !server.is_empty()) {
            Some(server) => {
                let seen = Seen {
                    server: server.to_owned(),
                    connected: true,
                };
                self.seen.insert(host.to_owned(), seen);
            }
            None => {
                self.seen.remove(host);
            }
        }
    }

    /// The connected name `host`'s panes show under instead of its own.
    pub fn shown_as(&self, host: &str) -> Option<&str> {
        let server = &self.seen.get(host)?.server;
        self.seen
            .iter()
            .filter(|(name, seen)| {
                seen.connected && &seen.server == server && rank(name) < rank(host)
            })
            .map(|(name, _)| name.as_str())
            .min_by_key(|name| rank(name))
    }

    /// The other names last seen on `host`'s server, and whether each is connected.
    pub fn others(&self, host: &str) -> Vec<(HostId, bool)> {
        let Some(at) = self.seen.get(host) else {
            return Vec::new();
        };
        self.seen
            .iter()
            .filter(|(name, seen)| *name != host && seen.server == at.server)
            .map(|(name, seen)| (name.clone(), seen.connected))
            .collect()
    }

    fn lost(&mut self, host: &str) {
        self.shown_under.remove(host);
        if let Some(seen) = self.seen.get_mut(host) {
            seen.connected = false;
        }
    }

    fn release(&mut self) -> Vec<HostId> {
        let released: Vec<_> = self
            .shown_under
            .keys()
            .filter(|name| self.shown_as(name).is_none())
            .cloned()
            .collect();
        for name in &released {
            self.lost(name);
        }
        released
    }
}

/// `local` if `name` reaches this machine's own Rex server, else `name`.
pub fn this_machine_or<'a>(name: &'a str, exclude: &[String]) -> &'a str {
    let same = name != "local"
        && !exclude.iter().any(|skip| skip == name)
        && rex::run_script(None, include_str!("lua/same.lua"), &json!({ "name": name }))
            .is_ok_and(|reply| reply["same"] == true);
    if !same {
        return name;
    }
    eprintln!("note: {name} shows under local");
    "local"
}

/// Remote host labels from `rex hosts --json`, less `hosts.exclude` in config.toml.
pub fn hosts() -> Result<Vec<String>> {
    hosts_without(&crate::config::load()?.hosts.exclude)
}

/// The same scan with the exclude list given, for serve, which must not lose a host to a bad file.
pub fn hosts_without(exclude: &[String]) -> Result<Vec<String>> {
    let rex = rex::locate()?;
    let mut cmd = rex::command(&rex);
    cmd.args(["hosts", "--json"])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let out = rex::spawn(&mut cmd)
        .and_then(Child::wait_with_output)
        .map_err(|err| Error::RexNotFound(format!("could not run {}: {err}", rex.display())))?;
    if !out.status.success() {
        let text = String::from_utf8_lossy(&out.stderr);
        let why = text.lines().find(|line| !line.trim().is_empty());
        return Err(Error::Rex(format!(
            "rex hosts failed ({}): {}",
            out.status,
            why.unwrap_or("no output")
        )));
    }
    let value: Value = serde_json::from_slice(&out.stdout).map_err(|err| {
        Error::Rex(format!(
            "rex hosts printed something that is not JSON: {err}"
        ))
    })?;
    let mut labels = Vec::new();
    for entry in value["hosts"].as_array().into_iter().flatten() {
        let Some(label) = entry["host"]["label"].as_str() else {
            return Err(Error::Rex(format!(
                "rex hosts entry has no host.label: {entry}"
            )));
        };
        if exclude.iter().any(|skip| skip == label) {
            continue;
        }
        if label == "local" {
            static SAID: AtomicBool = AtomicBool::new(false);
            if !SAID.swap(true, Ordering::Relaxed) {
                eprintln!("warning: {LOCAL_NAMED}");
            }
            continue;
        }
        labels.push(label.to_owned());
    }
    Ok(labels)
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use super::*;

    fn snapshot(server: &str) -> HostEvent {
        let event = Event::Snapshot {
            sessions: json!([]),
            rex_version: None,
        };
        HostEvent::Event(event, json!({ "server": server }))
    }

    fn down() -> HostEvent {
        HostEvent::Down {
            reason: "gone".into(),
            retry_in: Duration::from_secs(1),
        }
    }

    fn follow(servers: &mut Servers, shown: &mut BTreeSet<String>, name: &str, event: HostEvent) {
        let step = servers.take(name, &event);
        for gone in &step.forget {
            shown.remove(gone);
        }
        if !step.skip && matches!(event, HostEvent::Event(..)) {
            shown.insert(name.to_owned());
        }
        assert!(!shown.is_empty(), "the panes are on no name after {name}");
    }

    #[test]
    fn a_restarted_server_is_never_unshown_whichever_name_sees_it_first() {
        for (sooner, later) in [("mini", "studio"), ("studio", "mini")] {
            for (noticed, silent) in [(true, false), (true, true), (false, true)] {
                let mut servers = Servers::default();
                let mut shown = BTreeSet::new();
                let at = &mut |name: &str, event| follow(&mut servers, &mut shown, name, event);
                at("mini", snapshot("one"));
                at("studio", snapshot("one"));
                if noticed {
                    at(sooner, down());
                }
                if !silent {
                    at(later, down());
                }
                at(sooner, snapshot("two"));
                at(later, down());
                at(later, snapshot("two"));
                at(sooner, down());
                at(sooner, snapshot("two"));

                assert_eq!(shown, BTreeSet::from(["mini".to_owned()]), "{sooner} first");
            }
        }
    }

    #[test]
    fn a_hidden_name_is_observed_again_once_its_panes_show_nowhere() {
        let mut servers = Servers::default();
        servers.take("local", &snapshot("one"));
        let step = servers.take("mini", &snapshot("one"));
        assert!(step.skip);
        assert_eq!(step.hid, [("mini".to_owned(), "local".to_owned())]);

        assert_eq!(servers.take("local", &down()).restart, ["mini"]);
        assert_eq!(servers.take("local", &down()).restart, Vec::<String>::new());
    }
}
