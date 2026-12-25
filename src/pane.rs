use std::collections::BTreeMap;
use std::fmt;
use std::marker::PhantomData;

use serde::de::{Error as _, IgnoredAny, MapAccess, SeqAccess, Unexpected, Visitor};
use serde::{Deserialize, Deserializer, Serialize};
use serde_json::Value;

#[derive(Debug, Deserialize)]
pub struct Snapshot {
    #[serde(default, deserialize_with = "seq")]
    pub hosts: Vec<HostSnap>,
}

#[derive(Debug, Deserialize)]
pub struct HostSnap {
    pub host: String,
    pub error: Option<String>,
    /// The id of the Rex server this name reached, when it gives one.
    pub server: Option<String>,
    #[serde(default)]
    pub sessions: Value,
}

#[derive(Debug, Deserialize)]
pub struct SessionSnap {
    pub session_id: String,
    #[serde(default)]
    pub label: String,
    #[serde(default, deserialize_with = "seq")]
    pub windows: Vec<WindowSnap>,
}

#[derive(Debug, Deserialize)]
pub struct WindowSnap {
    pub window_id: String,
    #[serde(default)]
    pub label: String,
    #[serde(default, deserialize_with = "seq")]
    pub blocks: Vec<BlockSnap>,
}

#[derive(Debug, Deserialize)]
pub struct BlockSnap {
    block_id: String,
    #[serde(default)]
    label: String,
    #[serde(default, deserialize_with = "seq")]
    records: Vec<Record>,
    title: Option<String>,
    #[serde(default)]
    process: Process,
}

#[derive(Debug, Default, Deserialize)]
struct Process {
    name: Option<String>,
    argv0: Option<String>,
    pid: Option<u32>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct Record {
    id: Option<String>,
    pub state: String,
    kind: Option<String>,
    msg: Option<String>,
    app: Option<String>,
    effective_app: Option<String>,
    owner: Option<Owner>,
    pub updated_at: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
struct Owner {
    name: Option<String>,
}

/// What Rex reports for one pane; a `Pane` is derived from it.
#[derive(Debug, Clone)]
pub struct Source {
    pub session_id: String,
    pub window_id: String,
    pub block_id: String,
    pub label: String,
    pub title: String,
    pub process: Option<String>,
    /// The foreground process's first argument as it shows it.
    pub argv0: Option<String>,
    pub pid: Option<u32>,
    /// Keyed by record id; `""` is the pane's main record.
    pub records: BTreeMap<String, Record>,
    /// An extension's status and its name, used only while the pane has no record of its own.
    pub fallback: Option<(String, crate::extension::contract::Status)>,
}

impl Source {
    /// Whether Rex shows OpenRig's `sh -c ... tmux attach` wrapper in front: a shell started
    /// by path as `sh`, which no one types into and which keeps a tmux client below it. A plain
    /// shell shows `zsh` or `-zsh`.
    pub fn is_wrapper(&self) -> bool {
        self.argv0.as_deref().is_some_and(|a| a.ends_with("/sh"))
    }

    /// The process the pane shows: `tmux` for the wrapper around one.
    pub fn front(&self) -> Option<&str> {
        if self.is_wrapper() {
            Some("tmux")
        } else {
            self.process.as_deref()
        }
    }

    pub fn new(session_id: &str, window_id: &str, block: BlockSnap) -> Self {
        Self {
            session_id: session_id.to_owned(),
            window_id: window_id.to_owned(),
            block_id: block.block_id,
            label: block.label,
            title: block.title.unwrap_or_default(),
            process: block.process.name,
            argv0: block.process.argv0,
            pid: block.process.pid,
            records: block
                .records
                .into_iter()
                .map(|r| (r.id.clone().unwrap_or_default(), r))
                .collect(),
            fallback: None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Pane {
    pub host: String,
    pub session_id: String,
    pub session: String,
    pub window_id: String,
    pub tab: String,
    pub block_id: String,
    pub pane: String,
    pub title: String,
    /// The foreground process, as in `zsh` or `tmux`.
    pub process: Option<String>,
    /// Whether the pane shows a tmux client: tmux in front, or the `/bin/sh` wrapper OpenRig runs
    /// around one.
    #[serde(default)]
    pub tmux: bool,
    /// Its pid, on its host; for a tmux client, what finds the tmux pane it shows.
    #[serde(default)]
    pub pid: Option<u32>,
    pub harness: Option<String>,
    pub state: String,
    pub kind: Option<String>,
    #[serde(default)]
    pub ask: Option<String>,
    pub msg: Option<String>,
    pub updated_at: Option<String>,
    pub source: String,
    pub children: BTreeMap<String, usize>,
    /// What the agent's own hook reported to Rex of its last turn (a `usage` record). Serve
    /// reads it and offers it as the row's `usage`, so clients never see it here.
    #[serde(skip)]
    pub reported_usage: Option<crate::harness::usage::Usage>,
}

impl Pane {
    /// A pane with a status record or a known harness; the rest are plain shells.
    pub fn is_agent(&self) -> bool {
        self.source != "inferred" || self.harness.is_some()
    }

    /// Whether `next` is this pane with only another frame of the working spinner in its title.
    pub fn only_spun(&self, next: &Self) -> bool {
        spinning(&self.title).is_some_and(|rest| spinning(&next.title) == Some(rest)) && {
            let mut same = next.clone();
            same.title.clone_from(&self.title);
            same == *self
        }
    }

    pub fn in_tmux(&self) -> bool {
        self.tmux || self.process.as_deref() == Some("tmux")
    }
}

pub fn parse_sessions(sessions: &Value) -> serde_json::Result<Vec<SessionSnap>> {
    #[derive(Deserialize)]
    struct Sessions(#[serde(deserialize_with = "seq")] Vec<SessionSnap>);
    Sessions::deserialize(sessions).map(|s| s.0)
}

pub fn parse_block(block: &Value) -> serde_json::Result<BlockSnap> {
    BlockSnap::deserialize(block)
}

pub fn parse_record(record: &Value) -> serde_json::Result<Record> {
    Record::deserialize(record)
}

/// Lua encodes an empty table as `{}`, so an empty list can arrive as an object. Anything else is drift.
fn seq<'de, D: Deserializer<'de>, T: Deserialize<'de>>(d: D) -> Result<Vec<T>, D::Error> {
    struct Seq<T>(PhantomData<T>);
    impl<'de, T: Deserialize<'de>> Visitor<'de> for Seq<T> {
        type Value = Vec<T>;
        fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
            f.write_str("a list, or {} for an empty one")
        }
        fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Vec<T>, A::Error> {
            let mut items = Vec::new();
            while let Some(item) = seq.next_element()? {
                items.push(item);
            }
            Ok(items)
        }
        fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Vec<T>, A::Error> {
            match map.next_key::<IgnoredAny>()? {
                None => Ok(Vec::new()),
                Some(_) => Err(A::Error::invalid_type(Unexpected::Map, &self)),
            }
        }
    }
    d.deserialize_any(Seq(PhantomData))
}

pub fn rank(state: &str) -> u8 {
    match state {
        "blocked" => 0,
        "error" => 1,
        "done" => 2,
        "working" => 3,
        "idle" => 4,
        _ => 5,
    }
}

pub fn derive(host: &str, session: &str, tab: &str, src: &Source) -> Pane {
    let turn = src.records.get(TURN);
    // Metadata records describe the pane, not an agent's state.
    let others = || {
        src.records
            .iter()
            .filter(|(id, _)| *id != TURN && *id != USAGE && *id != "ask")
            .map(|(_, r)| r)
    };
    let main = src
        .records
        .get("")
        .or_else(|| others().min_by_key(|r| rank(&r.state)));
    let mut children = BTreeMap::new();
    for record in others() {
        if !main.is_some_and(|m| std::ptr::eq(m, record)) {
            *children.entry(record.state.clone()).or_insert(0) += 1;
        }
    }
    let process = src.front();
    let harness = crate::harness::name_of(
        main.and_then(|r| r.effective_app.clone().or_else(|| r.app.clone())),
        process,
        &src.title,
    );
    let owner = main
        .and_then(|r| r.owner.as_ref())
        .and_then(|o| o.name.as_deref());
    // Native records always win over an extension's status.
    let fallback = src.fallback.as_ref().filter(|_| src.records.is_empty());
    let source = match main {
        None => fallback.map_or("inferred", |(name, _)| name.as_str()),
        Some(_) if owner == Some("tmux") || process == Some("tmux") => "bridge",
        Some(_) => "native",
    }
    .to_owned();
    let (state, kind, msg, updated_at) = match main {
        Some(r) => (
            r.state.clone(),
            r.kind.clone(),
            r.msg
                .clone()
                .filter(|msg| !msg.is_empty())
                .or_else(|| turn_msg(r, turn)),
            r.updated_at.clone(),
        ),
        None => match fallback {
            Some((_, status)) => (
                status.state.clone(),
                status.kind.clone(),
                status.msg.clone().filter(|msg| !msg.is_empty()),
                None,
            ),
            None => {
                let state = title_state(&src.title).unwrap_or("unknown");
                (state.to_owned(), None, None, None)
            }
        },
    };
    Pane {
        host: host.to_owned(),
        session_id: src.session_id.clone(),
        session: session.to_owned(),
        window_id: src.window_id.clone(),
        tab: tab.to_owned(),
        block_id: src.block_id.clone(),
        pane: src.label.clone(),
        title: src.title.clone(),
        process: src.process.clone(),
        tmux: process == Some("tmux"),
        pid: src.pid,
        harness,
        state,
        kind,
        ask: main.and_then(|root| {
            let ask = src.records.get("ask")?;
            if older(ask, root) {
                return None;
            }
            ask.msg.clone().filter(|msg| !msg.trim().is_empty())
        }),
        msg,
        updated_at,
        source,
        children,
        reported_usage: src
            .records
            .get(USAGE)
            .and_then(|r| r.msg.as_deref())
            .and_then(Usage::from_report),
    }
}

/// The sub-record a hook writes beside an agent's own status in a plain Rex pane, to carry the
/// turn's final message that the agent's own `done` leaves out.
const TURN: &str = "turn";

use crate::harness::usage::{REPORT_ID as USAGE, Usage};

/// The `turn` record's message. A `done` root always takes it: the agent's own `done` lands just
/// after the hook's `turn`, and the hook clears `turn` when the next prompt starts. Any other root
/// takes it only if it is not older, so a stale turn never speaks for a newer state.
fn turn_msg(root: &Record, turn: Option<&Record>) -> Option<String> {
    let turn = turn?;
    if root.state != "done" && older(turn, root) {
        return None;
    }
    turn.msg.clone().filter(|msg| !msg.is_empty())
}

fn older(record: &Record, root: &Record) -> bool {
    let at = |r: &Record| {
        r.updated_at
            .as_deref()
            .and_then(|at| chrono::DateTime::parse_from_rfc3339(at).ok())
    };
    matches!((at(record), at(root)), (Some(record), Some(root)) if record < root)
}

/// Claude Code and the seat status line put a state glyph at the start of the title.
fn glyph(title: &str) -> Option<(&'static str, &str)> {
    if let Some(rest) = title.strip_prefix("✳ ") {
        return Some(("idle", rest));
    }
    let first = title.chars().next()?;
    match first {
        '\u{2800}'..='\u{28FF}' | '◐' | '◑' => {
            let rest = &title[first.len_utf8()..];
            Some(("working", rest.strip_prefix(' ').unwrap_or(rest)))
        }
        _ => None,
    }
}

/// The title after a frame of the working spinner; None for any other glyph, which says something.
/// send.lua reads a tmux seat's title the same way.
fn spinning(title: &str) -> Option<&str> {
    glyph(title)
        .filter(|(state, _)| *state == "working")
        .map(|(_, rest)| rest)
}

pub(crate) fn title_state(title: &str) -> Option<&'static str> {
    glyph(title).map(|(state, _)| state)
}

/// The title without its leading state glyph, for display. The seat status line's other
/// glyphs are dropped too, though they do not set a state.
pub fn bare_title(title: &str) -> &str {
    if let Some((_, rest)) = glyph(title) {
        return rest;
    }
    ["◉ ", "● ", "○ ", "✖ "]
        .iter()
        .find_map(|g| title.strip_prefix(g))
        .unwrap_or(title)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn with_records(records: serde_json::Value) -> Pane {
        let block = parse_block(&serde_json::json!({
            "block_id": "b", "label": "seat", "title": "t", "records": records,
        }))
        .unwrap();
        derive("local", "api", "main", &Source::new("s", "w", block))
    }

    #[test]
    fn a_turn_record_fills_an_empty_msg_and_is_no_child() {
        // Claude's own `done` lands about 40 ms after the hook's `turn`.
        let pane = with_records(serde_json::json!([
            {"state": "done", "app": "claude-code", "updated_at": "2026-01-01T00:00:00.040Z"},
            {"id": "turn", "state": "done", "app": "claude-code", "msg": "Opened PR #31",
             "updated_at": "2026-01-01T00:00:00Z"},
        ]));
        assert_eq!(
            (pane.state.as_str(), pane.msg.as_deref()),
            ("done", Some("Opened PR #31"))
        );
        assert!(pane.children.is_empty(), "{:?}", pane.children);
        let older = with_records(serde_json::json!([
            {"state": "working", "app": "claude-code", "updated_at": "2026-01-01T00:05:00Z"},
            {"id": "turn", "state": "done", "msg": "the last turn", "updated_at": "2026-01-01T00:00:01Z"},
        ]));
        assert_eq!(older.msg, None, "a turn older than the root says nothing");
        let own = with_records(serde_json::json!([
            {"state": "blocked", "msg": "Allow Bash?", "updated_at": "2026-01-01T00:00:00Z"},
            {"id": "turn", "state": "done", "msg": "the last turn", "updated_at": "2026-01-01T00:00:01Z"},
        ]));
        assert_eq!(
            own.msg.as_deref(),
            Some("Allow Bash?"),
            "the root's own msg wins"
        );
        let alone = with_records(serde_json::json!([
            {"id": "turn", "state": "done", "msg": "the last turn"},
        ]));
        assert_eq!(
            alone.source, "inferred",
            "a turn record alone is not the pane's status"
        );
    }

    #[test]
    fn ask_is_metadata_never_a_main_record_or_child_and_an_older_ask_is_ignored() {
        for (state, root, ask, want) in [
            ("blocked", "00", "01", Some("decision")),
            ("blocked", "01", "01", Some("decision")),
            ("blocked", "02", "01", None),
            ("done", "02", "01", None),
        ] {
            let pane = with_records(serde_json::json!([
                {"state": state, "kind": "question", "updated_at": format!("2026-01-01T00:00:{root}Z")},
                {"id": "ask", "state": "blocked", "msg": "decision", "updated_at": format!("2026-01-01T00:00:{ask}Z")}
            ]));
            assert_eq!(pane.ask.as_deref(), want);
            assert_eq!(pane.state, state);
            assert!(pane.children.is_empty());
        }
        let alone = with_records(serde_json::json!([
            {"id": "ask", "state": "blocked", "msg": "decision"}
        ]));
        assert_eq!(
            (alone.state.as_str(), alone.source.as_str(), alone.ask),
            ("unknown", "inferred", None)
        );
        assert!(alone.children.is_empty());
    }

    #[test]
    fn a_usage_record_is_the_panes_reported_usage_and_neither_a_child_nor_its_status() {
        let report = r#"{"v":1,"m":"Opus 5.5","c":7,"t":67910}"#;
        let pane = with_records(serde_json::json!([
            {"state": "working", "app": "claude-code", "updated_at": "2026-01-01T00:00:00Z"},
            {"id": "usage", "state": "done", "app": "claude-code", "msg": report},
        ]));
        assert_eq!(
            (pane.state.as_str(), pane.source.as_str()),
            ("working", "native")
        );
        assert!(pane.children.is_empty(), "{:?}", pane.children);
        assert_eq!(
            pane.reported_usage,
            Some(Usage {
                model: Some("Opus 5.5".into()),
                ctx_pct: Some(7),
                tok: Some(67910),
                ..Usage::default()
            })
        );
        let alone = with_records(serde_json::json!([
            {"id": "usage", "state": "done", "msg": report},
        ]));
        assert_eq!(
            (
                alone.source.as_str(),
                alone.state.as_str(),
                alone.msg.as_deref()
            ),
            ("inferred", "unknown", None),
            "a usage record alone is not the pane's status"
        );
        // Not this version's document, or not a document: nothing, and the status is untouched.
        for msg in [
            "not json",
            r#"{"v":2,"m":"x"}"#,
            r#"{"v":1}"#,
            &"x".repeat(600),
        ] {
            let pane = with_records(serde_json::json!([
                {"state": "idle", "app": "claude-code"},
                {"id": "usage", "state": "done", "msg": msg},
            ]));
            assert_eq!(
                (pane.reported_usage, pane.state.as_str()),
                (None, "idle"),
                "{msg}"
            );
        }
    }

    #[test]
    fn title_glyphs_map_to_states() {
        assert_eq!(title_state("✳ seat-a@demo"), Some("idle"));
        assert_eq!(title_state("⠋ seat-a@demo"), Some("working"));
        assert_eq!(title_state("◑ seat-a@demo"), Some("working"));
        assert_eq!(title_state("✳seat"), None);
        assert_eq!(title_state(""), None);
    }

    #[test]
    fn bare_title_drops_the_glyph_and_its_space() {
        assert_eq!(bare_title("✳ seat-a@demo"), "seat-a@demo");
        assert_eq!(bare_title("⠋ seat-a@demo"), "seat-a@demo");
        assert_eq!(bare_title("◐ seat-a@demo"), "seat-a@demo");
        for g in ["◉", "●", "○", "✖"] {
            assert_eq!(bare_title(&format!("{g} seat-a@demo")), "seat-a@demo");
            assert_eq!(
                title_state(&format!("{g} seat-a@demo")),
                None,
                "no state from {g}"
            );
        }
        assert_eq!(bare_title("✳seat-a"), "✳seat-a");
        assert_eq!(bare_title("Fix the parser"), "Fix the parser");
    }

    #[test]
    fn a_sh_wrapper_around_tmux_is_a_tmux_pane() {
        let pane = |argv0: Option<&str>, title: &str, record: bool| {
            let records = if record {
                serde_json::json!([{ "state": "working", "owner": { "name": "bash" } }])
            } else {
                serde_json::json!([])
            };
            let block = serde_json::json!({
                "block_id": "b", "label": "seat", "title": title, "records": records,
                "process": { "name": "bash", "argv0": argv0, "pid": 310 },
            });
            derive(
                "local",
                "api",
                "main",
                &Source::new("s", "w", parse_block(&block).unwrap()),
            )
        };
        let wrapped = pane(Some("/bin/sh"), "api | gpt-5.1", true);
        assert_eq!(wrapped.source, "bridge");
        assert!(pane(Some("/bin/sh"), "", false).tmux, "with no record too");
        assert_eq!(
            wrapped.harness.as_deref(),
            Some("codex"),
            "the tmux title hint"
        );
        assert!(wrapped.in_tmux());
        assert_eq!(
            wrapped.process.as_deref(),
            Some("bash"),
            "the row keeps Rex's name"
        );
        for argv0 in [Some("-bash"), Some("bash"), Some("-sh"), None] {
            let plain = pane(argv0, "api | gpt-5.1", true);
            assert_eq!(plain.source, "native", "{argv0:?}");
            assert_eq!(plain.harness, None, "{argv0:?}: only a tmux pane");
            assert!(!plain.in_tmux() && !plain.tmux, "{argv0:?}");
        }
    }

    #[test]
    fn seq_rejects_anything_but_a_list_or_empty_object() {
        let parse = |json: &str| serde_json::from_str::<Snapshot>(json).map(|s| s.hosts.len());
        assert_eq!(parse(r#"{"hosts": {}}"#).unwrap(), 0);
        assert_eq!(parse(r#"{"hosts": [{"host": "local"}]}"#).unwrap(), 1);
        assert!(parse(r#"{"hosts": {"a": 1}}"#).is_err());
        assert!(parse(r#"{"hosts": "nope"}"#).is_err());
        assert!(parse(r#"{"hosts": [{"host": 1}]}"#).is_err());
    }
}

/// Today's detection, pinned row by row, so moving it changes no harness, source or state.
#[cfg(test)]
mod corpus {
    use super::*;

    #[test]
    fn derive_matches_the_recorded_corpus() {
        let apps: [Option<(&str, &str)>; 8] = [
            None,
            Some(("app", "claude-code")),
            Some(("app", "codex")),
            Some(("app", "pi")),
            Some(("app", "grok-build")),
            Some(("app", "opencode")),
            Some(("effective_app", "codex")),
            Some(("app", "")),
        ];
        let processes = [
            None,
            Some("claude"),
            Some("codex"),
            Some("pi"),
            Some("2.1.310"),
            Some("2.1"),
            Some("10.20.30"),
            Some("tmux"),
            Some("zsh"),
            Some("node"),
            Some("grok"),
            Some("grok-1.0.70-darwin-arm64"),
            Some("rexboard"),
        ];
        let titles = [
            "",
            "plain",
            "✳ idle seat",
            "⠋ working seat",
            "⣿ busy",
            "◐ half",
            "◑ half",
            "◉ seat",
            "api | gpt-5.1",
            "api | gpt5",
            "env | sort",
            "a b | gpt-5",
            "api | model",
            "api | gpt-5 | x",
        ];
        let owners = [None, Some("tmux")];
        let mut out = String::new();
        for app in apps {
            for process in processes {
                for title in titles {
                    for owner in owners {
                        if owner.is_some() && app.is_none() {
                            continue;
                        }
                        let mut record = serde_json::json!({ "state": "working" });
                        if let Some((key, value)) = app {
                            record[key] = serde_json::json!(value);
                        }
                        if let Some(owner) = owner {
                            record["owner"] = serde_json::json!({ "name": owner });
                        }
                        let records = if app.is_some() || owner.is_some() {
                            serde_json::json!([record])
                        } else {
                            serde_json::json!([])
                        };
                        let mut block = serde_json::json!({
                            "block_id": "b", "label": "seat", "title": title, "records": records,
                        });
                        if let Some(process) = process {
                            block["process"] = serde_json::json!({ "name": process });
                        }
                        let pane = derive(
                            "local",
                            "api",
                            "main",
                            &Source::new("s", "w", parse_block(&block).unwrap()),
                        );
                        out.push_str(&format!(
                            "{app:?} {process:?} {title:?} {owner:?} => {:?} {} {}\n",
                            pane.harness, pane.source, pane.state
                        ));
                    }
                }
            }
        }
        let path = concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/harness/derive.txt"
        );
        if std::env::var_os("UPDATE_HARNESS_CORPUS").is_some() {
            std::fs::write(path, &out).unwrap();
        }
        assert_eq!(out, std::fs::read_to_string(path).expect("the corpus"));
    }
}
