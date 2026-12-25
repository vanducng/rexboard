use std::collections::{BTreeMap, BTreeSet};

use chrono::{DateTime, SecondsFormat, Utc};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::collector::HostEvent;
use crate::error::{Error, Result};
use crate::event::{Event, LabelKind};
use crate::extension::contract::Item;
use crate::extension::field_id;
use crate::pane::{self, Pane, SessionSnap, Source};

pub type RowKey = (String, String);

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Group {
    NeedsYou,
    Working,
    Quiet,
    Unreported,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Row {
    /// `host/block_id`, the key `seen` and `next` take.
    pub key: String,
    #[serde(flatten)]
    pub pane: Pane,
    pub since: String,
    pub since_estimated: bool,
    pub turn_started: Option<String>,
    /// Seconds from entering `working` to the next `done` or `blocked`.
    pub last_turn: Option<i64>,
    pub seen: bool,
    pub stale: bool,
    /// The record says `working`, but it is old and the pane looks idle, so it is not trusted.
    #[serde(default)]
    pub suspect: bool,
    #[serde(default)]
    pub suspect_reason: Option<String>,
    pub group: Group,
    /// Extension fields, by id (`<extension>.<field>`).
    #[serde(default)]
    pub ext: BTreeMap<String, String>,
    /// What the agent's last turn used, for a pane on serve's own host; see `rexboard usage`.
    #[serde(default)]
    pub usage: Option<crate::harness::usage::Usage>,
    /// A `[[mark]]` rule in config.toml marks the row (decision 18).
    #[serde(default)]
    pub marked: bool,
    /// What marked it: `config`.
    #[serde(default)]
    pub marked_by: Vec<String>,
    /// The letter a-z this row's pane holds, set by `rexboard mark set` or the board's `"`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub letter: Option<char>,
    /// The group `ls --view` puts the row in, as the board's header names it without the count
    /// (`API`, `API @MINI`, `-`); null for any other row, as serve sends them.
    #[serde(default)]
    pub view_group: Option<String>,
}

impl Row {
    /// Whether `source` marked the row, ignoring case; `any` or nothing means any source.
    pub fn marked_by_source(&self, source: &str) -> bool {
        if source.is_empty() || source.eq_ignore_ascii_case("any") {
            return self.marked;
        }
        self.marked_by
            .iter()
            .any(|by| by.eq_ignore_ascii_case(source))
    }
}

/// How old a `working` report can get before a pane that looks idle makes it suspect.
const SUSPECT_AFTER_SECS: i64 = 120;

const SHELLS: [&str; 4] = ["zsh", "bash", "fish", "sh"];

#[derive(Debug)]
struct Entry {
    src: Source,
    pane: Pane,
    since: DateTime<Utc>,
    since_estimated: bool,
    turn_started: Option<DateTime<Utc>>,
    last_turn: Option<i64>,
    seen: bool,
    /// The result `seen` and the ages belong to; None while the pane shows none.
    report: Option<Report>,
    stale: bool,
    ext: BTreeMap<String, String>,
    /// The extensions whose last answer marks the row, a to z.
    ext_marks: BTreeSet<String>,
}

impl Entry {
    /// Why a `working` record is not believed: its last report is old and the pane disagrees,
    /// as when a hook never reported the turn's end.
    fn suspect(&self, now: DateTime<Utc>) -> Option<String> {
        let p = &self.pane;
        if p.state != "working" || p.source == "inferred" {
            return None;
        }
        let at = DateTime::parse_from_rfc3339(p.updated_at.as_deref()?).ok()?;
        let age = now - at.with_timezone(&Utc);
        if age.num_seconds() <= SUSPECT_AFTER_SECS {
            return None;
        }
        let at = at
            .with_timezone(&chrono::Local)
            .format(if age.num_days() >= 1 {
                "%b %-d %H:%M"
            } else {
                "%H:%M"
            });
        // Under tmux the title is tmux's and keeps its idle glyph while the agent works.
        let process = self.src.front();
        if process != Some("tmux") && p.title.starts_with("✳ ") {
            return Some(format!("reported working at {at}; the title shows idle"));
        }
        let shell = process.filter(|name| SHELLS.contains(name))?;
        Some(format!(
            "reported working at {at}; {shell} is back in front"
        ))
    }

    fn group(&self, now: DateTime<Utc>) -> Group {
        let p = &self.pane;
        if self.stale
            || p.source == "inferred"
            || p.state == "unknown"
            || self.suspect(now).is_some()
        {
            return Group::Unreported;
        }
        match p.state.as_str() {
            "blocked" | "error" => Group::NeedsYou,
            "done" if !self.seen => Group::NeedsYou,
            "working" => Group::Working,
            _ => Group::Quiet,
        }
    }

    fn row(&self, now: DateTime<Utc>) -> Row {
        let suspect_reason = self.suspect(now);
        Row {
            key: format!("{}/{}", self.pane.host, self.pane.block_id),
            pane: self.pane.clone(),
            since: stamp(self.since),
            since_estimated: self.since_estimated,
            turn_started: self.turn_started.map(stamp),
            last_turn: self.last_turn,
            seen: self.seen,
            stale: self.stale,
            suspect: suspect_reason.is_some(),
            suspect_reason,
            group: self.group(now),
            ext: self.ext.clone(),
            usage: self.pane.reported_usage.clone(),
            marked: !self.ext_marks.is_empty(),
            marked_by: self.ext_marks.iter().cloned().collect(),
            letter: None,
            view_group: None,
        }
    }
}

/// Pane rows for every host, with the history Rex does not keep: since, turn and seen.
#[derive(Debug, Default)]
pub struct Board {
    rows: BTreeMap<RowKey, Entry>,
    sessions: BTreeMap<(String, String), String>,
    tabs: BTreeMap<(String, String), String>,
    versions: BTreeMap<String, String>,
    warned: BTreeSet<String>,
    warnings: Vec<String>,
    transitions: Vec<Transition>,
}

/// What a restart keeps for a pane, in `state.json`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Memory {
    pub state: String,
    pub kind: Option<String>,
    pub since: String,
    pub since_estimated: bool,
    pub turn_started: Option<String>,
    pub last_turn: Option<i64>,
    pub seen: bool,
    /// None in a file from a version that did not keep it: the result counts as unchanged.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub report: Option<Report>,
}

/// Which `done`, `blocked` or `error` a pane shows: when Rex got it and a hash of its message.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Report {
    at: Option<String>,
    /// None when the message tells no two results apart.
    msg_hash: Option<String>,
}

impl Report {
    fn of(pane: &Pane) -> Option<Self> {
        is_result(&pane.state).then(|| Self {
            at: pane.updated_at.clone(),
            msg_hash: msg_hash(pane),
        })
    }

    /// Either is enough: a hook replay has a new time, a late final message the old one.
    fn covers(&self, pane: &Pane) -> bool {
        self.same_time(pane) || self.msg_hash.is_some() && self.msg_hash == msg_hash(pane)
    }

    fn same_time(&self, pane: &Pane) -> bool {
        let (a, b) = (self.at.as_deref(), pane.updated_at.as_deref());
        let time = |at: Option<&str>| DateTime::parse_from_rfc3339(at?).ok();
        match (time(a), time(b)) {
            (Some(a), Some(b)) => a == b,
            _ => a == b,
        }
    }

    /// The report to hold once `pane` is covered. One time keeps its first message: Claude's hook
    /// writes the next turn's just before the next `done`, which must not match it.
    fn or_newer(held: Option<Self>, pane: &Pane) -> Option<Self> {
        held.filter(|report| report.same_time(pane))
            .or_else(|| Self::of(pane))
    }
}

fn is_result(state: &str) -> bool {
    matches!(state, "done" | "blocked" | "error")
}

/// FNV-1a, so state.json holds across builds. None for no message, or the `Done` a hook sends
/// when it has none.
fn msg_hash(pane: &Pane) -> Option<String> {
    let msg = pane.msg.as_deref().filter(|msg| *msg != "Done")?;
    let hash = msg.bytes().fold(0xcbf2_9ce4_8422_2325_u64, |hash, byte| {
        (hash ^ u64::from(byte)).wrapping_mul(0x0100_0000_01b3)
    });
    Some(format!("{hash:016x}"))
}

/// One state change, appended to `transitions.jsonl`.
#[derive(Debug, Clone, Serialize)]
pub struct Transition {
    pub at: String,
    pub host: String,
    pub block_id: String,
    pub from: String,
    pub to: String,
    pub kind: Option<String>,
}

impl Board {
    /// Applies one host event at `now` and returns the rows it changed.
    pub fn apply(
        &mut self,
        host: &str,
        event: &HostEvent,
        now: DateTime<Utc>,
    ) -> Result<Vec<RowKey>> {
        let event = match event {
            HostEvent::Event(event, _) => event,
            HostEvent::Down { .. } => return Ok(self.mark_stale(host)),
            HostEvent::Failed(_) => return Ok(Vec::new()),
        };
        match event {
            Event::Snapshot {
                sessions,
                rex_version,
            } => {
                if let Some(version) = rex_version {
                    self.versions.insert(host.to_owned(), version.clone());
                }
                self.snapshot(host, sessions, now)
            }
            Event::SessionCreated { session } => {
                let sessions = self.parse(
                    host,
                    pane::parse_sessions(&Value::Array(vec![session.clone()])),
                )?;
                let mut keys = Vec::new();
                for session in sessions {
                    keys.extend(self.add_session(host, session, now, false)?);
                }
                Ok(keys)
            }
            Event::Status {
                block_id,
                record_id,
                record,
                ..
            } => {
                let record = self.parse(host, pane::parse_record(record))?;
                if let Some(at) = &record.updated_at {
                    self.time(host, at);
                }
                let id = record_id.clone().unwrap_or_default();
                Ok(self.change(host, block_id, now, |src| {
                    src.records.insert(id, record);
                }))
            }
            Event::StatusRemoved { block_id, ids, .. } => {
                Ok(self.change(host, block_id, now, |src| {
                    if ids.is_empty() {
                        src.records.clear();
                    }
                    for id in ids {
                        src.records.remove(id);
                    }
                }))
            }
            Event::Title {
                block_id, title, ..
            } => Ok(self.change(host, block_id, now, |src| {
                src.title = title.clone().unwrap_or_default();
            })),
            Event::Process {
                block_id,
                name,
                argv0,
                pid,
                ..
            } => Ok(self.change(host, block_id, now, |src| {
                src.process.clone_from(name);
                src.argv0.clone_from(argv0);
                src.pid = *pid;
            })),
            Event::BlockCreated {
                session_id,
                window_id,
                block,
            } => {
                let src = Source::new(
                    session_id,
                    window_id,
                    self.parse(host, pane::parse_block(block))?,
                );
                Ok(vec![self.insert(host, src, now, false)?])
            }
            Event::BlockMoved {
                block_id,
                window_id,
                ..
            } => Ok(self.change(host, block_id, now, |src| {
                src.window_id.clone_from(window_id);
            })),
            Event::BlockClosed { block_id, .. } => {
                let key = (host.to_owned(), block_id.clone());
                Ok(self.rows.remove(&key).map(|_| key).into_iter().collect())
            }
            Event::WindowCreated {
                window_id, label, ..
            } => {
                let tab = (host.to_owned(), window_id.clone());
                self.tabs.insert(tab, label.clone().unwrap_or_default());
                Ok(self.relabel(host, |src| &src.window_id == window_id))
            }
            Event::WindowClosed { window_id, .. } => {
                self.tabs.remove(&(host.to_owned(), window_id.clone()));
                Ok(self.remove(host, |src| &src.window_id == window_id))
            }
            Event::SessionDestroyed { session_id } => {
                self.sessions.remove(&(host.to_owned(), session_id.clone()));
                Ok(self.remove(host, |src| &src.session_id == session_id))
            }
            Event::Label {
                kind, id, label, ..
            } => {
                let label = label.clone().unwrap_or_default();
                match kind {
                    LabelKind::Session => {
                        self.sessions.insert((host.to_owned(), id.clone()), label);
                        Ok(self.relabel(host, |src| &src.session_id == id))
                    }
                    LabelKind::Window => {
                        self.tabs.insert((host.to_owned(), id.clone()), label);
                        Ok(self.relabel(host, |src| &src.window_id == id))
                    }
                    LabelKind::Block => Ok(self.change(host, id, now, |src| src.label = label)),
                }
            }
            Event::ChildExited { .. }
            | Event::ActiveWindow { .. }
            | Event::Tick
            | Event::Unknown => Ok(Vec::new()),
        }
    }

    /// Rows in board order at `now`: by group, then longest in state first.
    pub fn rows(&self, now: DateTime<Utc>) -> Vec<Row> {
        let mut entries: Vec<&Entry> = self.rows.values().collect();
        entries.sort_by_cached_key(|e| (e.group(now), urgency(e, now), e.since));
        entries.into_iter().map(|entry| entry.row(now)).collect()
    }

    /// The rows that are suspect at `now`. Time alone can make a row suspect, so serve checks
    /// this every second, not only on events.
    pub fn suspects(&self, now: DateTime<Utc>) -> BTreeSet<RowKey> {
        self.rows
            .iter()
            .filter(|(_, entry)| entry.suspect(now).is_some())
            .map(|(key, _)| key.clone())
            .collect()
    }

    fn snapshot(
        &mut self,
        host: &str,
        sessions: &Value,
        now: DateTime<Utc>,
    ) -> Result<Vec<RowKey>> {
        let sessions = self.parse(host, pane::parse_sessions(sessions))?;
        let old: BTreeMap<RowKey, Entry> = self
            .keys(host, |_| true)
            .into_iter()
            .filter_map(|key| self.rows.remove_entry(&key))
            .collect();
        self.sessions.retain(|(h, _), _| h != host);
        self.tabs.retain(|(h, _), _| h != host);
        let mut keys: Vec<RowKey> = old.keys().cloned().collect();
        for session in sessions {
            keys.extend(self.add_session(host, session, now, true)?);
        }
        // A snapshot knows nothing of extensions, so their fields and status carry over until
        // their next run.
        for (key, prev) in &old {
            let Some(entry) = self.rows.get_mut(key) else {
                continue;
            };
            entry.ext.clone_from(&prev.ext);
            entry.ext_marks.clone_from(&prev.ext_marks);
            if prev.src.fallback.is_some() {
                entry.src.fallback.clone_from(&prev.src.fallback);
                let pane = self.derive(host, &self.rows[key].src);
                let entry = self.rows.get_mut(key).expect("listed row");
                entry.report = Report::of(&pane);
                entry.seen = !is_result(&pane.state);
                entry.pane = pane;
            }
        }
        for (key, prev) in old {
            if let Some(entry) = self.rows.get_mut(&key)
                && (&entry.pane.state, &entry.pane.kind) == (&prev.pane.state, &prev.pane.kind)
                && prev.report.as_ref().is_none_or(|r| r.covers(&entry.pane))
            {
                entry.report = Report::or_newer(prev.report, &entry.pane);
                entry.since = prev.since;
                entry.since_estimated = prev.since_estimated;
                entry.turn_started = prev.turn_started;
                entry.last_turn = prev.last_turn;
                entry.seen = prev.seen;
            }
        }
        keys.sort();
        keys.dedup();
        Ok(keys)
    }

    fn add_session(
        &mut self,
        host: &str,
        session: SessionSnap,
        now: DateTime<Utc>,
        seeded: bool,
    ) -> Result<Vec<RowKey>> {
        self.sessions
            .insert((host.to_owned(), session.session_id.clone()), session.label);
        let mut keys = Vec::new();
        for window in session.windows {
            self.tabs
                .insert((host.to_owned(), window.window_id.clone()), window.label);
            for block in window.blocks {
                let src = Source::new(&session.session_id, &window.window_id, block);
                keys.push(self.insert(host, src, now, seeded)?);
            }
        }
        Ok(keys)
    }

    /// A row we did not see change. `seeded` means it came from a snapshot, so `since` is a guess.
    fn insert(
        &mut self,
        host: &str,
        src: Source,
        now: DateTime<Utc>,
        seeded: bool,
    ) -> Result<RowKey> {
        for record in src.records.values() {
            if let Some(at) = &record.updated_at {
                self.time(host, at);
            }
        }
        let pane = self.derive(host, &src);
        let reported = pane
            .updated_at
            .as_deref()
            .and_then(|at| self.time(host, at));
        let unreadable = pane.updated_at.is_some() && reported.is_none();
        let since = reported.unwrap_or(now);
        let entry = Entry {
            since,
            since_estimated: unreadable
                || seeded && (reported.is_none() || pane.state == "working"),
            turn_started: (pane.state == "working").then_some(since),
            last_turn: None,
            seen: !is_result(&pane.state),
            report: Report::of(&pane),
            stale: false,
            ext: BTreeMap::new(),
            ext_marks: BTreeSet::new(),
            src,
            pane,
        };
        let key = (host.to_owned(), entry.src.block_id.clone());
        self.rows.insert(key.clone(), entry);
        Ok(key)
    }

    /// Edits a row and returns it if there is something to announce; a frame of the spinner in its
    /// title is kept, but several come each second from every working agent.
    fn change(
        &mut self,
        host: &str,
        block_id: &str,
        now: DateTime<Utc>,
        edit: impl FnOnce(&mut Source),
    ) -> Vec<RowKey> {
        let key = (host.to_owned(), block_id.to_owned());
        let Some(mut entry) = self.rows.remove(&key) else {
            return Vec::new();
        };
        edit(&mut entry.src);
        let pane = self.derive(host, &entry.src);
        let entered = (&pane.state, &pane.kind) != (&entry.pane.state, &entry.pane.kind);
        let new_result = entry.report.as_ref().is_some_and(|r| !r.covers(&pane));
        if entered {
            self.transitions.push(Transition {
                at: stamp(now),
                host: host.to_owned(),
                block_id: block_id.to_owned(),
                from: entry.pane.state.clone(),
                to: pane.state.clone(),
                kind: pane.kind.clone(),
            });
        }
        if entered || new_result {
            let was_working = entry.pane.state == "working";
            entry.since = now;
            entry.since_estimated = false;
            match pane.state.as_str() {
                "working" => {
                    entry.turn_started = Some(now);
                    entry.seen = true;
                }
                "done" | "blocked" | "error" => {
                    if was_working && pane.state != "error" {
                        entry.last_turn = entry.turn_started.map(|t| (now - t).num_seconds());
                    }
                    entry.seen = false;
                }
                _ => {}
            }
            entry.report = Report::of(&pane);
        } else {
            entry.report = Report::or_newer(entry.report, &pane);
        }
        let unnoticed = !entry.stale && entry.pane.only_spun(&pane);
        entry.pane = pane;
        entry.stale = false;
        self.rows.insert(key.clone(), entry);
        if unnoticed { Vec::new() } else { vec![key] }
    }

    /// An extension's latest answer: its fields and its mark replace the ones it gave before, and its status,
    /// when the manifest provides one, becomes the fallback of a row with no native record.
    /// Another extension's fallback is kept until it lets go. Returns the rows that changed.
    pub fn extension(
        &mut self,
        name: &str,
        results: &BTreeMap<String, Item>,
        provides_status: bool,
        now: DateTime<Utc>,
    ) -> Vec<RowKey> {
        let prefix = format!("{name}.");
        let keys: Vec<RowKey> = self.rows.keys().cloned().collect();
        let mut changed = Vec::new();
        for key in keys {
            let item = results.get(&format!("{}/{}", key.0, key.1));
            let entry = self.rows.get_mut(&key).expect("listed row");
            let mut fields = entry.ext.clone();
            fields.retain(|id, _| !id.starts_with(&prefix));
            for (field, value) in item.iter().flat_map(|item| &item.fields) {
                fields.insert(field_id(name, field), value.clone());
            }
            let marked = item.is_some_and(|item| item.mark);
            let marks_changed = if marked {
                entry.ext_marks.insert(name.to_owned())
            } else {
                entry.ext_marks.remove(name)
            };
            let fields_changed = fields != entry.ext || marks_changed;
            entry.ext = fields;
            let mine = item
                .and_then(|item| item.status.clone())
                .filter(|_| provides_status)
                .map(|status| (name.to_owned(), status));
            let held_by_other = entry
                .src
                .fallback
                .as_ref()
                .is_some_and(|(holder, _)| holder != name);
            let fallback = if held_by_other {
                entry.src.fallback.clone()
            } else {
                mine
            };
            if fallback != entry.src.fallback {
                changed.extend(self.change(&key.0, &key.1, now, |src| src.fallback = fallback));
            } else if fields_changed {
                changed.push(key);
            }
        }
        changed
    }

    /// Marks every row of `host` stale, so they move to `unreported` without being dropped.
    pub fn mark_stale(&mut self, host: &str) -> Vec<RowKey> {
        let keys = self.keys(host, |_| true);
        for key in &keys {
            self.rows.get_mut(key).expect("listed row").stale = true;
        }
        keys
    }

    /// Marks a row seen: the person acted on it. False if there is no such row.
    pub fn mark_seen(&mut self, key: &RowKey) -> bool {
        self.rows
            .get_mut(key)
            .map(|entry| entry.seen = true)
            .is_some()
    }

    /// Drops a host that left `rex hosts`.
    pub fn forget(&mut self, host: &str) -> Vec<RowKey> {
        self.sessions.retain(|(h, _), _| h != host);
        self.tabs.retain(|(h, _), _| h != host);
        self.versions.remove(host);
        self.remove(host, |_| true)
    }

    /// Every row's memory, keyed `host/block_id`.
    pub fn memory(&self) -> BTreeMap<String, Memory> {
        self.rows
            .values()
            .map(|e| {
                let memory = Memory {
                    state: e.pane.state.clone(),
                    kind: e.pane.kind.clone(),
                    since: stamp(e.since),
                    since_estimated: e.since_estimated,
                    turn_started: e.turn_started.map(stamp),
                    last_turn: e.last_turn,
                    seen: e.seen,
                    report: e.report.clone(),
                };
                (format!("{}/{}", e.pane.host, e.pane.block_id), memory)
            })
            .collect()
    }

    /// Puts back what a restart kept for `host`'s panes whose state, kind and result did not change.
    pub fn restore(&mut self, host: &str, memory: &BTreeMap<String, Memory>) -> Vec<RowKey> {
        let mut keys = Vec::new();
        for (key, entry) in self.rows.iter_mut().filter(|((h, _), _)| h == host) {
            let Some(m) = memory.get(&format!("{host}/{}", key.1)) else {
                continue;
            };
            if (&m.state, &m.kind) != (&entry.pane.state, &entry.pane.kind)
                || m.report.as_ref().is_some_and(|r| !r.covers(&entry.pane))
            {
                continue;
            }
            let Ok(since) = DateTime::parse_from_rfc3339(&m.since) else {
                continue;
            };
            entry.since = since.with_timezone(&Utc);
            entry.since_estimated = m.since_estimated;
            entry.turn_started = m
                .turn_started
                .as_deref()
                .and_then(|t| DateTime::parse_from_rfc3339(t).ok())
                .map(|t| t.with_timezone(&Utc));
            entry.last_turn = m.last_turn;
            entry.seen = m.seen;
            entry.report = Report::or_newer(m.report.clone(), &entry.pane);
            keys.push(key.clone());
        }
        keys
    }

    pub fn take_transitions(&mut self) -> Vec<Transition> {
        std::mem::take(&mut self.transitions)
    }

    /// Warnings gathered since the last call.
    pub fn take_warnings(&mut self) -> Vec<String> {
        std::mem::take(&mut self.warnings)
    }

    fn version(&self, host: &str) -> &str {
        self.versions
            .get(host)
            .map_or("version unknown", String::as_str)
    }

    fn parse<T>(&self, host: &str, result: serde_json::Result<T>) -> Result<T> {
        result.map_err(|err| {
            Error::Rex(format!(
                "unexpected pane shape from Rex {}: {err}",
                self.version(host)
            ))
        })
    }

    /// An unreadable time counts as missing. One warning per host, so a long serve stays quiet.
    fn time(&mut self, host: &str, at: &str) -> Option<DateTime<Utc>> {
        if let Ok(t) = DateTime::parse_from_rfc3339(at) {
            return Some(t.with_timezone(&Utc));
        }
        if self.warned.insert(host.to_owned()) {
            self.warnings.push(format!(
                "warning: {host}: updated_at {at:?} is not RFC 3339 (Rex {}); time in state is estimated",
                self.version(host)
            ));
        }
        None
    }

    fn relabel(&mut self, host: &str, hit: impl Fn(&Source) -> bool) -> Vec<RowKey> {
        let keys = self.keys(host, hit);
        for key in &keys {
            let pane = self.derive(host, &self.rows[key].src);
            self.rows.get_mut(key).expect("listed row").pane = pane;
        }
        keys
    }

    fn remove(&mut self, host: &str, hit: impl Fn(&Source) -> bool) -> Vec<RowKey> {
        let keys = self.keys(host, hit);
        for key in &keys {
            self.rows.remove(key);
        }
        keys
    }

    fn keys(&self, host: &str, hit: impl Fn(&Source) -> bool) -> Vec<RowKey> {
        self.rows
            .iter()
            .filter(|((h, _), entry)| h == host && hit(&entry.src))
            .map(|(key, _)| key.clone())
            .collect()
    }

    fn derive(&self, host: &str, src: &Source) -> Pane {
        let label = |map: &BTreeMap<(String, String), String>, id: &str| {
            map.get(&(host.to_owned(), id.to_owned()))
                .cloned()
                .unwrap_or_default()
        };
        pane::derive(
            host,
            &label(&self.sessions, &src.session_id),
            &label(&self.tabs, &src.window_id),
            src,
        )
    }
}

/// Inside NeedsYou, blocked comes before error, then unseen done.
fn urgency(entry: &Entry, now: DateTime<Utc>) -> u8 {
    match entry.group(now) {
        Group::NeedsYou => pane::rank(&entry.pane.state),
        _ => 0,
    }
}

fn stamp(at: DateTime<Utc>) -> String {
    at.to_rfc3339_opts(SecondsFormat::Millis, true)
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use chrono::TimeDelta;
    use serde_json::json;

    use super::*;
    use crate::event;

    const FIXTURE: &str = include_str!("../tests/fixtures/board-turns.ndjson");

    fn at(secs: i64) -> DateTime<Utc> {
        DateTime::parse_from_rfc3339("2026-01-01T00:00:00Z")
            .unwrap()
            .with_timezone(&Utc)
            + TimeDelta::seconds(secs)
    }

    fn line(text: &str) -> HostEvent {
        let (event, raw) = event::parse(text, "test").unwrap();
        HostEvent::Event(event, raw)
    }

    /// Applies the first `n` fixture lines, line `i` at second `i`.
    fn replay(n: usize) -> Board {
        let mut board = Board::default();
        for (i, text) in FIXTURE.lines().take(n).enumerate() {
            board.apply("mini", &line(text), at(i as i64)).unwrap();
        }
        board
    }

    fn row(board: &Board, block: &str) -> Row {
        board
            .rows(at(10_000))
            .into_iter()
            .find(|r| r.pane.block_id == block)
            .unwrap()
    }

    fn snapshot(blocks: Value) -> HostEvent {
        line(
            &json!({ "v": 1, "type": "snapshot", "sessions": [{
                "session_id": "session:api", "label": "api",
                "windows": [{ "window_id": "window:api", "label": "main", "blocks": blocks }]
            }]})
            .to_string(),
        )
    }

    fn block(id: &str, state: &str, updated_at: &str) -> Value {
        json!({ "block_id": id, "label": "shell", "title": "", "process": {},
            "records": [{ "state": state, "app": "claude-code", "updated_at": updated_at }] })
    }

    const PANE: &str = "block:web-claude";

    #[test]
    fn since_holds_across_same_state_reports() {
        for n in 6..=9 {
            let row = row(&replay(n), PANE);
            assert_eq!(row.pane.state, "working");
            assert_eq!(row.since, stamp(at(5)), "after line {n}");
            assert!(row.seen && !row.since_estimated);
        }
        assert_eq!(
            row(&replay(9), PANE).pane.msg.as_deref(),
            Some("Still testing")
        );
    }

    #[test]
    fn blocked_after_working_sets_since_and_unseen() {
        let row = row(&replay(10), PANE);
        assert_eq!(row.pane.state, "blocked");
        assert_eq!(row.pane.kind.as_deref(), Some("permission"));
        assert_eq!(row.since, stamp(at(9)));
        assert!(!row.seen);
        assert_eq!(row.group, Group::NeedsYou);
        assert_eq!(row.last_turn, Some(4));
    }

    #[test]
    fn a_seen_decision_stays_in_needs_you() {
        let mut board = Board::default();
        let mut decision = block("block:ask", "blocked", "2026-01-01T00:00:00Z");
        decision["records"][0]["kind"] = json!("question");
        decision["records"].as_array_mut().unwrap().push(json!({
            "id": "ask", "state": "blocked", "msg": "decision",
            "updated_at": "2026-01-01T00:00:01Z"
        }));
        board
            .apply("mini", &snapshot(json!([decision])), at(1))
            .unwrap();
        let before = row(&board, "block:ask");
        assert!(!before.seen);
        board.mark_seen(&(before.pane.host.clone(), before.pane.block_id.clone()));
        let after = row(&board, "block:ask");
        assert!(after.seen);
        assert_eq!(after.group, Group::NeedsYou);
        assert_eq!(after.pane.ask.as_deref(), Some("decision"));
    }

    #[test]
    fn done_after_working_records_last_turn() {
        let row = row(&replay(13), PANE);
        assert_eq!(
            row.pane.state, "done",
            "a subagent record must not flip the row"
        );
        assert_eq!(
            row.pane.children,
            BTreeMap::from([("working".to_owned(), 1)])
        );
        assert_eq!(row.turn_started, Some(stamp(at(10))));
        assert_eq!(row.last_turn, Some(2));
        assert!(!row.seen);
    }

    #[test]
    fn prompt_removal_falls_back_to_title_inference() {
        let row = row(&replay(15), PANE);
        assert_eq!(row.pane.source, "inferred");
        assert_eq!(row.pane.state, "idle");
        assert_eq!(row.pane.harness.as_deref(), Some("claude-code"));
        assert!(row.pane.children.is_empty());
        assert_eq!(row.group, Group::Unreported);
        let gone = replay(21);
        assert!(
            gone.rows(at(10_000))
                .iter()
                .all(|r| r.pane.block_id != PANE)
        );
    }

    #[test]
    fn reconnect_snapshot_keeps_since_for_unchanged_state() {
        let mut board = Board::default();
        let first = snapshot(json!([
            block("block:a", "working", "2026-01-01T00:00:00Z"),
            block("block:b", "idle", "2026-01-01T00:00:00Z"),
        ]));
        board.apply("mini", &first, at(10)).unwrap();
        let down = HostEvent::Down {
            reason: "gone".into(),
            retry_in: Duration::from_secs(1),
        };
        board.apply("mini", &down, at(20)).unwrap();
        let again = snapshot(json!([
            block("block:a", "working", "2026-01-01T00:00:25Z"),
            block("block:b", "done", "2026-01-01T00:00:25Z"),
        ]));
        board.apply("mini", &again, at(30)).unwrap();
        let a = row(&board, "block:a");
        assert_eq!(a.since, stamp(at(0)));
        assert!(a.since_estimated && !a.stale);
        let b = row(&board, "block:b");
        assert_eq!(b.since, stamp(at(25)));
        assert!(!b.seen);
    }

    const SEAT: &str = "block:seat";

    fn report(state: &str, msg: Option<&str>, updated_at: &str) -> Value {
        json!({ "state": state, "app": "claude-code", "msg": msg, "updated_at": updated_at })
    }

    fn turn(msg: &str, updated_at: &str) -> Value {
        json!({ "id": "turn", "state": "done", "app": "claude-code", "msg": msg,
            "updated_at": updated_at })
    }

    fn seat(records: Value) -> HostEvent {
        snapshot(
            json!([{ "block_id": SEAT, "label": "seat-a", "title": "", "process": {},
            "records": records }]),
        )
    }

    fn status(record: Value) -> HostEvent {
        let id = record["id"].as_str().unwrap_or_default().to_owned();
        line(
            &json!({ "v": 1, "type": "status", "session_id": "session:api", "block_id": SEAT,
                "record_id": id, "record": record })
            .to_string(),
        )
    }

    /// A board whose seat has these records and was marked seen.
    fn handled(records: Value) -> Board {
        let mut board = Board::default();
        board.apply("mini", &seat(records), at(0)).unwrap();
        assert!(board.mark_seen(&("mini".to_owned(), SEAT.to_owned())));
        board
    }

    /// serve down, then up again with the seat's records as they are now.
    fn restarted(board: &Board, records: Value) -> Board {
        let saved = serde_json::to_string(&board.memory()).unwrap();
        let mut next = Board::default();
        next.apply("mini", &seat(records), at(500)).unwrap();
        next.restore("mini", &serde_json::from_str(&saved).unwrap());
        next
    }

    /// The seat after a restart, after the host's next snapshot, and after a live report.
    fn by_each_path(before: &Value, after: &Value) -> [(&'static str, Row); 3] {
        let restarted = restarted(&handled(json!([before])), json!([after]));
        let mut again = handled(json!([before]));
        again.apply("mini", &seat(json!([after])), at(500)).unwrap();
        let mut live = handled(json!([before]));
        live.apply("mini", &status(after.clone()), at(500)).unwrap();
        [
            ("restart", row(&restarted, SEAT)),
            ("snapshot", row(&again, SEAT)),
            ("live", row(&live, SEAT)),
        ]
    }

    const FIRST: &str = "2026-01-01T00:00:00Z";
    const SECOND: &str = "2026-01-01T00:05:00Z";

    #[test]
    fn a_new_result_is_unseen_and_has_its_own_age() {
        for (state, before, after) in [
            ("done", Some("Tests pass"), Some("Docs pass")),
            ("blocked", Some("Allow Bash?"), Some("Allow Edit?")),
            ("error", Some("Overloaded"), Some("Rate limited")),
            ("done", Some("Done"), Some("Done")),
            ("done", None, None),
            ("done", Some("Tests pass"), None),
            ("done", None, Some("Tests pass")),
        ] {
            let paths = by_each_path(&report(state, before, FIRST), &report(state, after, SECOND));
            for (path, row) in paths {
                let what = format!("{path}: {state} {before:?} then {after:?}");
                assert!(!row.seen, "{what}");
                assert_eq!(row.group, Group::NeedsYou, "{what}");
                let since = if path == "live" { at(500) } else { at(300) };
                assert_eq!(row.since, stamp(since), "{what}");
            }
        }
    }

    #[test]
    fn a_result_reported_again_stays_seen_with_its_age() {
        let first = report("done", Some("Tests pass"), FIRST);
        for (what, after) in [
            ("the same record", first.clone()),
            ("a hook replay", report("done", Some("Tests pass"), SECOND)),
            (
                "the same time written another way",
                report("done", Some("Tests pass"), "2026-01-01T02:00:00+02:00"),
            ),
        ] {
            for (path, row) in by_each_path(&first, &after) {
                assert!(row.seen, "{path}: {what}");
                assert_eq!(row.since, stamp(at(0)), "{path}: {what}");
            }
        }
        let bare = report("done", None, FIRST);
        for (path, row) in by_each_path(&bare, &bare) {
            assert!(row.seen, "{path}: the same record without a message");
        }
    }

    #[test]
    fn a_working_row_keeps_its_age_through_new_tool_calls() {
        let paths = by_each_path(
            &report("working", Some("Reading files"), FIRST),
            &report("working", Some("Running tests"), SECOND),
        );
        for (path, row) in paths {
            assert_eq!(row.since, stamp(at(0)), "{path}");
            assert_eq!(row.turn_started, Some(stamp(at(0))), "{path}");
            assert!(row.seen, "{path}");
        }
    }

    #[test]
    fn a_final_message_in_its_own_record_is_not_a_second_result() {
        let bare = report("done", None, FIRST);
        let late = turn("Tests pass", "2026-01-01T00:00:00.040Z");
        let mut live = handled(json!([bare]));
        live.apply("mini", &status(late.clone()), at(1)).unwrap();
        let mut again = handled(json!([bare]));
        again
            .apply("mini", &seat(json!([bare, late])), at(1))
            .unwrap();
        let restarted = restarted(&handled(json!([bare])), json!([bare, late]));
        for (path, board) in [("live", live), ("snapshot", again), ("restart", restarted)] {
            let row = row(&board, SEAT);
            assert_eq!(row.pane.msg.as_deref(), Some("Tests pass"), "{path}");
            assert!(row.seen, "{path}");
            assert_eq!(row.since, stamp(at(0)), "{path}");
        }
    }

    /// Claude's hook writes the turn's message just before Claude's own `done`, so for a moment
    /// the next message stands beside the last `done`.
    #[test]
    fn a_second_result_is_new_though_its_message_came_before_its_done() {
        let first = json!([
            report("done", None, "2026-01-01T00:00:00.040Z"),
            turn("Tests pass", FIRST)
        ]);
        let next_turn = turn("Docs pass", SECOND);
        let between = json!([first[0], next_turn]);
        let done = report("done", None, "2026-01-01T00:05:00.040Z");
        let step = |board: &mut Board, event: &HostEvent| {
            board.apply("mini", event, at(500)).unwrap();
        };

        let mut live = handled(first.clone());
        step(&mut live, &status(next_turn.clone()));
        let mut snapped = handled(first.clone());
        step(&mut snapped, &seat(between.clone()));
        let restarted = restarted(&handled(first), between);
        for (path, mut board) in [
            ("live", live),
            ("snapshot between", snapped),
            ("restart between", restarted),
        ] {
            step(&mut board, &status(done.clone()));
            let row = row(&board, SEAT);
            assert_eq!(row.pane.msg.as_deref(), Some("Docs pass"), "{path}");
            assert!(!row.seen, "{path}");
        }
    }

    /// The last `done` said nothing, so the next turn's message must not count as its own: that
    /// would match the next `done` and hide it.
    #[test]
    fn a_result_without_a_message_never_takes_the_next_ones() {
        let first = report("done", None, FIRST);
        let next_turn = turn("Docs pass", SECOND);
        let between = json!([first, next_turn]);
        let done = status(report("done", None, "2026-01-01T00:05:00.040Z"));

        let mut live = handled(json!([first]));
        live.apply("mini", &status(next_turn), at(500)).unwrap();
        let mut snapped = handled(json!([first]));
        snapped
            .apply("mini", &seat(between.clone()), at(500))
            .unwrap();
        let restarted = restarted(&handled(json!([first])), between);
        for (path, mut board) in [
            ("live", live),
            ("snapshot between", snapped),
            ("restart between", restarted),
        ] {
            assert!(row(&board, SEAT).seen, "{path}: no new done yet");
            board.apply("mini", &done, at(501)).unwrap();
            let row = row(&board, SEAT);
            assert_eq!(row.pane.msg.as_deref(), Some("Docs pass"), "{path}");
            assert!(!row.seen, "{path}");
        }
    }

    #[test]
    fn an_unhandled_result_stays_unseen_when_a_snapshot_leaves_it_to_an_extension() {
        use crate::extension::contract::Item;
        let mut board = Board::default();
        let native = json!([report("done", Some("Tests pass"), FIRST)]);
        board.apply("mini", &seat(native), at(0)).unwrap();
        let status = json!({ "state": "done", "kind": null, "msg": "Finished" });
        let answer = BTreeMap::from([(
            format!("mini/{SEAT}"),
            Item {
                status: Some(serde_json::from_value(status).unwrap()),
                ..Item::default()
            },
        )]);
        board.extension("fake", &answer, true, at(1));
        assert!(!row(&board, SEAT).seen);
        board.apply("mini", &seat(json!([])), at(2)).unwrap();
        let row = row(&board, SEAT);
        assert_eq!(
            (row.pane.source.as_str(), row.pane.state.as_str()),
            ("fake", "done")
        );
        assert!(!row.seen);
        assert_eq!(row.group, Group::NeedsYou);
    }

    #[test]
    fn a_new_result_marked_seen_stays_seen_in_turn() {
        let mut board = handled(json!([report("done", Some("Tests pass"), FIRST)]));
        let second = report("done", Some("Docs pass"), SECOND);
        board
            .apply("mini", &status(second.clone()), at(500))
            .unwrap();
        board.mark_seen(&("mini".to_owned(), SEAT.to_owned()));
        assert!(row(&restarted(&board, json!([second])), SEAT).seen);
    }

    #[test]
    fn state_json_keeps_a_hash_that_every_build_agrees_on_and_never_the_message() {
        let board = handled(json!([report("done", Some("Tests pass"), FIRST)]));
        let saved = serde_json::to_value(board.memory()).unwrap();
        assert_eq!(
            saved[format!("mini/{SEAT}")]["report"],
            json!({ "at": FIRST, "msg_hash": "749c97f40b533317" })
        );
        assert!(!saved.to_string().contains("Tests pass"));
    }

    #[test]
    fn memory_from_before_reports_were_kept_counts_as_unchanged() {
        let old = json!({ format!("mini/{SEAT}"): { "state": "done", "kind": null,
            "since": FIRST, "since_estimated": false, "turn_started": null, "last_turn": 60,
            "seen": true } });
        let mut board = Board::default();
        let second = report("done", Some("Docs pass"), SECOND);
        board
            .apply("mini", &seat(json!([second])), at(500))
            .unwrap();
        board.restore("mini", &serde_json::from_value(old).unwrap());
        let restored = row(&board, SEAT);
        assert!(restored.seen, "an upgrade brings back no handled result");
        assert_eq!(restored.since, stamp(at(0)));
        let third = report("done", Some("Lint pass"), "2026-01-01T00:09:00Z");
        assert!(
            !row(&restarted(&board, json!([third])), SEAT).seen,
            "and the next result is compared"
        );
    }

    fn titled(title: &str) -> HostEvent {
        line(
            &json!({ "v": 1, "type": "title", "session_id": "session:api", "block_id": SEAT,
                "title": title })
            .to_string(),
        )
    }

    /// A board with the seat's title and records, as its host's snapshot gave them.
    fn showing(title: &str, records: Value) -> Board {
        let mut board = Board::default();
        let blocks = json!([{ "block_id": SEAT, "label": "seat-a", "title": title, "process": {},
            "records": records }]);
        board.apply("mini", &snapshot(blocks), at(0)).unwrap();
        board
    }

    #[test]
    fn a_frame_of_the_spinner_is_kept_and_not_announced() {
        for records in [
            json!([report("working", Some("Reading files"), FIRST)]),
            json!([]),
        ] {
            let mut board = showing("⠋ seat-a", records);
            let before = row(&board, SEAT);
            for frame in ["⠙ seat-a", "◐ seat-a", "◑ seat-a", "⠹ seat-a"] {
                let changed = board.apply("mini", &titled(frame), at(5)).unwrap();
                assert!(changed.is_empty(), "{frame}");
            }
            let mut after = row(&board, SEAT);
            assert_eq!(after.pane.title, "⠹ seat-a", "ls has the last frame");
            after.pane.title = before.pane.title.clone();
            assert_eq!(after, before, "and nothing else moved");
        }
    }

    #[test]
    fn every_title_that_says_something_is_announced() {
        let working = json!([report("working", Some("Reading files"), FIRST)]);
        for (from, to) in [
            ("⠋ seat-a", "✳ seat-a"),
            ("✳ seat-a", "⠋ seat-a"),
            ("⠋ seat-a", "⠋ seat-b"),
            ("⠋ seat-a", "⠙ seat-b"),
            ("⠋ seat-a", "seat-a"),
            ("seat-a", "⠋ seat-a"),
            ("● seat-a", "✖ seat-a"),
        ] {
            let mut board = showing(from, working.clone());
            let changed = board.apply("mini", &titled(to), at(5)).unwrap();
            assert_eq!(changed.len(), 1, "{from} to {to}");
        }
    }

    #[test]
    fn a_pane_known_by_its_title_goes_to_working_and_back() {
        let mut board = showing("✳ seat-a", json!([]));
        for (secs, title, state) in [(5, "⠋ seat-a", "working"), (9, "✳ seat-a", "idle")] {
            let changed = board.apply("mini", &titled(title), at(secs)).unwrap();
            assert_eq!(changed.len(), 1, "{title}");
            let row = row(&board, SEAT);
            assert_eq!(
                (row.pane.state.as_str(), row.since),
                (state, stamp(at(secs)))
            );
        }
        assert_eq!(board.take_transitions().len(), 2);
    }

    #[test]
    fn a_frame_that_brings_a_stale_row_back_is_announced() {
        let mut board = showing(
            "⠋ seat-a",
            json!([report("working", Some("Reading files"), FIRST)]),
        );
        board.mark_stale("mini");
        let changed = board.apply("mini", &titled("⠙ seat-a"), at(5)).unwrap();
        assert_eq!(changed.len(), 1);
        assert!(!row(&board, SEAT).stale);
    }

    #[test]
    fn a_process_change_brings_its_own_pid() {
        let mut board = Board::default();
        let mut seat = block("block:seat", "working", "2026-01-01T00:00:00Z");
        seat["process"] = json!({ "name": "zsh", "pid": 10 });
        board
            .apply("mini", &snapshot(json!([seat])), at(0))
            .unwrap();
        let pid = |board: &Board| row(board, "block:seat").pane.pid;
        assert_eq!(pid(&board), Some(10));
        let changed = |pid: Value| {
            json!({ "v": 1, "type": "process", "session_id": "session:api",
                "block_id": "block:seat", "name": "tmux", "pid": pid })
            .to_string()
        };
        board
            .apply("mini", &line(&changed(json!(20))), at(1))
            .unwrap();
        assert_eq!(pid(&board), Some(20), "the tmux client's, not the shell's");
        board
            .apply("mini", &line(&changed(Value::Null)), at(2))
            .unwrap();
        assert_eq!(pid(&board), None, "none is none, not the last one");
    }

    #[test]
    fn needs_you_orders_blocked_first_then_longest_waiting() {
        let mut board = Board::default();
        let blocks = json!([
            block("block:done", "done", "2026-01-01T00:00:01Z"),
            block("block:error", "error", "2026-01-01T00:00:02Z"),
            block("block:late", "blocked", "2026-01-01T00:00:09Z"),
            block("block:early", "blocked", "2026-01-01T00:00:05Z"),
            block("block:busy", "working", "2026-01-01T00:00:00Z"),
        ]);
        board.apply("mini", &snapshot(blocks), at(10)).unwrap();
        let order: Vec<_> = board
            .rows(at(10_000))
            .into_iter()
            .map(|r| (r.group, r.pane.block_id))
            .collect();
        assert_eq!(
            order,
            [
                (Group::NeedsYou, "block:early".to_owned()),
                (Group::NeedsYou, "block:late".to_owned()),
                (Group::NeedsYou, "block:error".to_owned()),
                (Group::NeedsYou, "block:done".to_owned()),
                (Group::Working, "block:busy".to_owned()),
            ]
        );
    }

    #[test]
    fn stale_host_rows_move_to_unreported() {
        let mut board = Board::default();
        let blocks = json!([block("block:a", "blocked", "2026-01-01T00:00:00Z")]);
        board
            .apply("mini", &snapshot(blocks.clone()), at(1))
            .unwrap();
        board.apply("studio", &snapshot(blocks), at(1)).unwrap();
        let down = HostEvent::Down {
            reason: "gone".into(),
            retry_in: Duration::from_secs(1),
        };
        assert_eq!(board.apply("mini", &down, at(2)).unwrap().len(), 1);
        let rows = board.rows(at(10_000));
        let mini = rows.iter().find(|r| r.pane.host == "mini").unwrap();
        let studio = rows.iter().find(|r| r.pane.host == "studio").unwrap();
        assert!(mini.stale);
        assert_eq!(mini.group, Group::Unreported);
        assert_eq!(studio.group, Group::NeedsYou);
    }

    #[test]
    fn updated_at_is_parsed_not_compared_as_text() {
        let mut board = Board::default();
        // As text the -03:00 time sorts first; as a time it is an hour later.
        let blocks = json!([
            block("block:minus3", "done", "2026-01-01T02:00:00-03:00"),
            block("block:utc", "done", "2026-01-01T04:00:00Z"),
        ]);
        board.apply("mini", &snapshot(blocks), at(0)).unwrap();
        let rows = board.rows(at(10_000));
        assert_eq!(rows[0].pane.block_id, "block:utc");
        assert_eq!(rows[0].since, "2026-01-01T04:00:00.000Z");
        assert_eq!(rows[1].pane.block_id, "block:minus3");
        assert_eq!(rows[1].since, "2026-01-01T05:00:00.000Z");
    }

    #[test]
    fn unreadable_updated_at_is_estimated_with_one_warning_per_host() {
        let mut board = Board::default();
        let blocks = json!([
            block("block:x", "done", "yesterday"),
            block("block:y", "done", "last week"),
        ]);
        board.apply("mini", &snapshot(blocks), at(7)).unwrap();
        let row = row(&board, "block:x");
        assert_eq!(row.since, stamp(at(7)));
        assert!(row.since_estimated);
        assert_eq!(
            board.take_warnings(),
            [
                r#"warning: mini: updated_at "yesterday" is not RFC 3339 (Rex version unknown); time in state is estimated"#
            ]
        );
        assert!(board.take_warnings().is_empty());
    }

    #[test]
    fn bad_record_names_the_rex_version() {
        let mut board = Board::default();
        let snap = r#"{"v":1,"type":"snapshot","rex_version":"0.0.1-gabc","sessions":{}}"#;
        board.apply("mini", &line(snap), at(0)).unwrap();
        let status = r#"{"v":1,"type":"status","session_id":"s","block_id":"b","record_id":"","record":{"app":"x"}}"#;
        let err = board.apply("mini", &line(status), at(1)).unwrap_err();
        assert_eq!(err.code(), "REX");
        assert!(
            err.to_string()
                .starts_with("unexpected pane shape from Rex 0.0.1-gabc: missing field `state`"),
            "{err}"
        );
    }

    fn working(id: &str, title: &str, process: &str, updated_at: &str) -> Value {
        json!({ "block_id": id, "label": "seat-a", "title": title, "process": { "name": process },
            "records": [{ "state": "working", "app": "claude-code", "updated_at": updated_at,
                          "owner": { "name": "tmux" } }] })
    }

    #[test]
    fn a_working_seat_behind_the_sh_wrapper_is_not_suspect() {
        let block = |id: &str, argv0: &str| {
            json!({ "block_id": id, "label": "seat-a", "title": "✳ seat-a@demo",
                "process": { "name": "bash", "argv0": argv0 },
                "records": [{ "state": "working", "app": "claude-code",
                              "updated_at": "2026-01-01T00:00:00Z", "owner": { "name": "bash" } }] })
        };
        let mut board = Board::default();
        let blocks = json!([
            block("block:wrapped", "/bin/sh"),
            block("block:shell", "-bash")
        ]);
        board.apply("mini", &snapshot(blocks), at(5)).unwrap();
        let rows = board.rows(at(SUSPECT_AFTER_SECS + 1));
        let get = |id: &str| rows.iter().find(|r| r.pane.block_id == id).unwrap();
        assert!(
            !get("block:wrapped").suspect,
            "bash here is the wrapper above a tmux client, and the title is tmux's"
        );
        assert!(
            get("block:shell").suspect,
            "a login shell in front is still suspect"
        );
    }

    #[test]
    fn a_moved_block_keeps_its_row_and_takes_the_new_windows_tab() {
        let mut board = Board::default();
        board
            .apply(
                "mini",
                &snapshot(json!([block(
                    "block:seat",
                    "working",
                    "2026-01-01T00:00:00Z"
                )])),
                at(0),
            )
            .unwrap();
        let before = board.rows(at(1)).remove(0);
        assert_eq!(
            (before.pane.window_id.as_str(), before.pane.tab.as_str()),
            ("window:api", "main")
        );
        let events = [
            r#"{"v":1,"type":"window_created","session_id":"session:api","window_id":"window:two","label":"two"}"#,
            r#"{"v":1,"type":"block_moved","session_id":"session:api","block_id":"block:seat","window_id":"window:two"}"#,
        ];
        for (i, text) in events.iter().enumerate() {
            board.apply("mini", &line(text), at(2 + i as i64)).unwrap();
        }
        let after = board.rows(at(5)).remove(0);
        assert_eq!(
            (after.pane.window_id.as_str(), after.pane.tab.as_str()),
            ("window:two", "two")
        );
        assert_eq!(after.since, before.since, "a move is not a new row");
        let unknown = r#"{"v":1,"type":"block_moved","session_id":"session:api","block_id":"block:none","window_id":"window:two"}"#;
        assert!(
            board
                .apply("mini", &line(unknown), at(6))
                .unwrap()
                .is_empty()
        );
    }

    #[test]
    fn a_window_created_after_its_blocks_arrived_still_names_their_tab() {
        let mut board = Board::default();
        board
            .apply(
                "mini",
                &snapshot(json!([block(
                    "block:seat",
                    "working",
                    "2026-01-01T00:00:00Z"
                )])),
                at(0),
            )
            .unwrap();
        let moved = r#"{"v":1,"type":"block_moved","session_id":"session:api","block_id":"block:seat","window_id":"window:two"}"#;
        board.apply("mini", &line(moved), at(1)).unwrap();
        assert_eq!(board.rows(at(2))[0].pane.tab, "", "no label yet");
        let created = r#"{"v":1,"type":"window_created","session_id":"session:api","window_id":"window:two","label":"two"}"#;
        board.apply("mini", &line(created), at(3)).unwrap();
        assert_eq!(board.rows(at(4))[0].pane.tab, "two");
    }

    #[test]
    fn a_block_label_line_renames_the_pane_on_its_row() {
        let mut board = Board::default();
        board
            .apply(
                "mini",
                &snapshot(json!([block(
                    "block:seat",
                    "working",
                    "2026-01-01T00:00:00Z"
                )])),
                at(0),
            )
            .unwrap();
        assert_eq!(board.rows(at(1))[0].pane.pane, "shell");
        let renamed = r#"{"v":1,"type":"label","kind":"block","session_id":"session:api","id":"block:seat","label":"seat-b"}"#;
        let changed = board.apply("mini", &line(renamed), at(2)).unwrap();
        assert_eq!(changed.len(), 1, "the row is announced as changed");
        assert_eq!(board.rows(at(3))[0].pane.pane, "seat-b");
    }

    #[test]
    fn an_old_working_report_with_an_idle_pane_is_suspect() {
        let mut board = Board::default();
        let blocks = json!([
            working(
                "block:idle-title",
                "✳ seat-a@demo",
                "2.1.0",
                "2026-01-01T00:00:00Z"
            ),
            working(
                "block:under-tmux",
                "✳ seat-t@demo",
                "tmux",
                "2026-01-01T00:00:00Z"
            ),
            working("block:shell", "", "zsh", "2026-01-01T00:00:00Z"),
            working(
                "block:busy",
                "◐ seat-a@demo",
                "2.1.0",
                "2026-01-01T00:00:00Z"
            ),
        ]);
        board.apply("mini", &snapshot(blocks), at(5)).unwrap();
        let fresh = board.rows(at(SUSPECT_AFTER_SECS));
        assert!(
            fresh.iter().all(|r| !r.suspect),
            "a recent report is trusted"
        );
        let later = board.rows(at(SUSPECT_AFTER_SECS + 1));
        let get = |id: &str| later.iter().find(|r| r.pane.block_id == id).unwrap();
        let idle = get("block:idle-title");
        assert!(idle.suspect);
        assert_eq!(idle.pane.state, "working", "the raw state stays");
        assert_eq!(idle.group, Group::Unreported);
        assert!(
            idle.suspect_reason
                .as_deref()
                .unwrap()
                .ends_with("; the title shows idle")
        );
        let tmux = get("block:under-tmux");
        assert!(
            !tmux.suspect,
            "under tmux the title is tmux's, not the agent's"
        );
        assert_eq!(tmux.group, Group::Working);
        let shell = get("block:shell");
        assert!(shell.suspect);
        assert!(
            shell
                .suspect_reason
                .as_deref()
                .unwrap()
                .ends_with("; zsh is back in front")
        );
        let busy = get("block:busy");
        assert!(!busy.suspect, "the harness is still in front");
        assert_eq!(busy.group, Group::Working);
        assert_eq!(
            board.suspects(at(SUSPECT_AFTER_SECS + 1)).len(),
            2,
            "serve can see a row turn suspect with time alone"
        );
        let day_old = board.rows(at(86_400 + 5));
        let reason = day_old
            .iter()
            .find(|r| r.pane.block_id == "block:shell")
            .and_then(|r| r.suspect_reason.clone())
            .unwrap();
        assert!(
            reason.starts_with("reported working at Jan 1 ")
                || reason.starts_with("reported working at Dec 31 "),
            "a report a day old gives its date: {reason}"
        );
    }

    #[test]
    fn an_extension_marks_a_row_until_its_answer_goes_and_a_snapshot_keeps_it() {
        use crate::extension::contract::Item;
        let mut board = replay(3);
        let key = format!("mini/{PANE}");
        let marking = BTreeMap::from([(
            key.clone(),
            Item {
                mark: true,
                ..Item::default()
            },
        )]);
        assert_eq!(board.extension("team", &marking, false, at(4)).len(), 1);
        let marked = row(&board, PANE);
        assert_eq!(
            (marked.marked, marked.marked_by),
            (true, vec!["team".to_owned()])
        );
        assert!(
            board.extension("team", &marking, false, at(5)).is_empty(),
            "the same answer changes nothing"
        );
        board.extension("fake", &marking, false, at(5));
        assert_eq!(row(&board, PANE).marked_by, ["fake", "team"], "a to z");
        let snap = snapshot(json!([block(PANE, "idle", "2026-01-01T00:00:00Z")]));
        board.apply("mini", &snap, at(6)).unwrap();
        assert_eq!(
            row(&board, PANE).marked_by,
            ["fake", "team"],
            "a snapshot knows no extensions"
        );
        let nothing = BTreeMap::new();
        assert_eq!(board.extension("team", &nothing, false, at(7)).len(), 1);
        assert_eq!(
            row(&board, PANE).marked_by,
            ["fake"],
            "its answer went, its mark with it"
        );
        board.extension("fake", &nothing, false, at(8));
        assert!(!row(&board, PANE).marked);
    }

    #[test]
    fn rows_from_a_serve_without_suspect_fields_parse() {
        let row = serde_json::to_value(replay(3).rows(at(3)).remove(0)).unwrap();
        let mut old = row.as_object().unwrap().clone();
        old.remove("suspect");
        old.remove("suspect_reason");
        let parsed: Row = serde_json::from_value(Value::Object(old)).unwrap();
        assert!(!parsed.suspect && parsed.suspect_reason.is_none());
    }
}
