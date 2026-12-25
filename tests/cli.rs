use assert_cmd::Command;
use predicates::prelude::*;

/// A path no test can create, so a command that would reach serve without a `Serve` fails
/// instead of touching the real one.
const NO_SERVE: &str = "/nonexistent/rexboard-tests";

fn bin() -> Command {
    let mut cmd = Command::cargo_bin("rexboard").expect("binary");
    cmd.env("XDG_RUNTIME_DIR", NO_SERVE)
        .env("XDG_STATE_HOME", NO_SERVE)
        .env("XDG_CONFIG_HOME", NO_SERVE)
        .env("TMPDIR", NO_SERVE);
    cmd
}

#[test]
fn version_prints_name() {
    bin()
        .arg("--version")
        .assert()
        .success()
        .stdout(format!("rexboard {}\n", env!("CARGO_PKG_VERSION")));
}

#[test]
fn unknown_flag_with_json_is_usage_json() {
    bin()
        .args(["--nope", "--json"])
        .assert()
        .code(2)
        .stderr(predicate::str::contains("\"code\":\"USAGE\""))
        .stderr(predicate::str::contains("--nope"));
}

#[test]
fn no_command_prints_help_and_exits_2() {
    bin()
        .assert()
        .code(2)
        .stderr(predicate::str::contains("Usage:"));
}

#[test]
fn no_command_with_json_is_usage_json() {
    bin()
        .arg("--json")
        .assert()
        .code(2)
        .stderr(
            "{\"ok\":false,\"error\":{\"code\":\"USAGE\",\"message\":\"a command is required\",\"next_steps\":[\"rexboard --help\"]}}\n",
        );
}

fn fixture(name: &str) -> std::path::PathBuf {
    std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures")
        .join(name)
}

fn ls() -> Command {
    let mut cmd = bin();
    cmd.env("REXBOARD_REX", fixture("fake-rex"))
        .args(["ls", "--direct"]);
    cmd
}

fn ls_json(cmd: &mut Command) -> Vec<serde_json::Value> {
    let out = cmd
        .arg("--json")
        .assert()
        .success()
        .get_output()
        .stdout
        .clone();
    serde_json::from_slice(&out).expect("ls --json prints a JSON array")
}

fn by_block<'a>(panes: &'a [serde_json::Value], block: &str) -> &'a serde_json::Value {
    panes
        .iter()
        .find(|pane| pane["block_id"] == block)
        .unwrap_or_else(|| panic!("no pane {block}"))
}

fn fixture_with_mini(mini: serde_json::Value) -> tempfile::NamedTempFile {
    let mut snapshot: serde_json::Value =
        serde_json::from_slice(&std::fs::read(fixture("snapshot-two-hosts.json")).unwrap())
            .unwrap();
    snapshot["hosts"][1] = mini;
    let file = tempfile::NamedTempFile::new().unwrap();
    std::fs::write(file.path(), snapshot.to_string()).unwrap();
    file
}

#[test]
fn ls_json_lists_panes_from_both_hosts() {
    let log = tempfile::NamedTempFile::new().unwrap();
    let panes = ls_json(ls().env("FAKE_REX_LOG", log.path()));
    let blocks: Vec<_> = panes
        .iter()
        .map(|p| p["block_id"].as_str().unwrap())
        .collect();
    assert_eq!(
        blocks,
        [
            "block:web-seat-b",
            "block:api-claude",
            "block:web-codex",
            "block:web-rig-review",
            "block:api-seat-a",
            "block:web-codex-seat"
        ]
    );
    let codex_seat = by_block(&panes, "block:web-codex-seat");
    assert_eq!(
        codex_seat["harness"], "codex",
        "a Codex title with no record"
    );
    assert_eq!(codex_seat["source"], "inferred");
    assert_eq!(codex_seat["state"], "unknown");
    assert_eq!(codex_seat["group"], "unreported");
    let claude = by_block(&panes, "block:api-claude");
    assert_eq!(claude["host"], "local");
    assert_eq!(claude["session"], "api");
    assert_eq!(claude["tab"], "main");
    assert_eq!(claude["harness"], "claude-code");
    assert_eq!(claude["state"], "done");
    assert_eq!(claude["source"], "native");
    assert_eq!(claude["msg"], "Tests pass");
    assert_eq!(claude["children"], serde_json::json!({ "working": 1 }));
    assert_eq!(by_block(&panes, "block:web-codex")["host"], "mini");
    assert_eq!(by_block(&panes, "block:web-codex")["harness"], "codex");
    let argv = std::fs::read_to_string(log.path()).unwrap();
    assert!(argv.starts_with("do - --json --args "), "{argv}");
}

#[test]
fn ls_marks_title_only_seat_inferred() {
    let panes = ls_json(&mut ls());
    let seat = by_block(&panes, "block:api-seat-a");
    assert_eq!(seat["source"], "inferred");
    assert_eq!(seat["state"], "idle");
    assert_eq!(seat["harness"], "claude-code");
    assert_eq!(seat["updated_at"], serde_json::Value::Null);
    assert!(panes.iter().all(|p| p["block_id"] != "block:api-shell"));
    let all = ls_json(ls().arg("--all"));
    assert_eq!(by_block(&all, "block:api-shell")["state"], "unknown");
}

#[test]
fn ls_marks_tmux_owner_as_bridge() {
    let panes = ls_json(&mut ls());
    let seat = by_block(&panes, "block:web-seat-b");
    assert_eq!(seat["source"], "bridge");
    assert_eq!(seat["state"], "blocked");
    assert_eq!(seat["kind"], "permission");
}

#[test]
fn ls_unreachable_host_warns_and_lists_the_rest() {
    let snapshot =
        fixture_with_mini(serde_json::json!({ "host": "mini", "error": "dial timeout" }));
    let out = ls()
        .env("FAKE_REX_FIXTURE", snapshot.path())
        .assert()
        .success()
        .stderr(predicate::str::contains(
            "warning: mini is unreachable: dial timeout",
        ))
        .get_output()
        .stdout
        .clone();
    let text = String::from_utf8(out).unwrap();
    assert!(text.starts_with("GROUP"), "{text}");
    let done = text.lines().find(|l| l.contains("Tests pass")).unwrap();
    assert!(
        done.contains("api › main ") && !done.contains("shell"),
        "a generic pane label gives way to the tab: {done}"
    );
    assert!(!text.contains("mini"), "{text}");
}

#[test]
fn ls_every_host_down_is_hosts_unreachable() {
    let snapshot = serde_json::json!({ "hosts": [
        { "host": "local", "error": "no server" },
        { "host": "mini", "error": "dial timeout" }
    ]});
    let file = tempfile::NamedTempFile::new().unwrap();
    std::fs::write(file.path(), snapshot.to_string()).unwrap();
    ls().env("FAKE_REX_FIXTURE", file.path())
        .arg("--json")
        .assert()
        .code(2)
        .stderr(predicate::str::contains("\"code\":\"HOSTS_UNREACHABLE\""));
}

#[test]
fn ls_record_without_state_is_a_rex_error() {
    let snapshot = fixture_with_mini(serde_json::json!({ "host": "mini", "sessions": [{
        "session_id": "session:web", "label": "web",
        "windows": [{ "window_id": "window:web", "label": "seats", "blocks": [{
            "block_id": "block:web", "label": "seat-b", "title": "", "process": {},
            "records": [{ "app": "claude-code" }]
        }]}]
    }]}));
    ls().env("FAKE_REX_FIXTURE", snapshot.path())
        .arg("--json")
        .assert()
        .code(1)
        .stderr(predicate::str::contains("\"code\":\"REX\""))
        .stderr(predicate::str::contains("missing field `state`"));
}

#[test]
fn ls_direct_json_keeps_the_raw_model_and_adds_its_alias_only_where_models_has_one() {
    let usage = |model: &str| format!(r#"{{"v":1,"m":"{model}","e":"high","c":4}}"#);
    let block = |id: &str, model: &str| {
        serde_json::json!({ "block_id": id, "label": id, "title": "", "process": { "name": "2.1.0" },
            "records": [
                { "state": "working", "app": "claude-code", "updated_at": "2026-01-01T00:00:00Z" },
                { "id": "usage", "state": "done", "app": "claude-code", "msg": usage(model),
                  "updated_at": "2026-01-01T00:00:01Z" } ] })
    };
    let snapshot = fixture_with_mini(serde_json::json!({ "host": "mini", "sessions": [{
        "session_id": "session:web", "label": "web",
        "windows": [{ "window_id": "window:web", "label": "seats", "blocks": [
            block("block:web-a", "model-x"), block("block:web-b", "model-y")
        ]}]
    }]}));
    let config = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(config.path().join("rexboard")).unwrap();
    std::fs::write(
        config.path().join("rexboard/config.toml"),
        "[models]\nmodel-x = \"nice-x\"\n",
    )
    .unwrap();
    let rows = ls_json(
        ls().env("FAKE_REX_FIXTURE", snapshot.path())
            .env("XDG_CONFIG_HOME", config.path()),
    );
    let usage = |block: &str| by_block(&rows, block)["usage"].clone();
    assert_eq!(
        usage("block:web-a"),
        serde_json::json!({ "model": "model-x", "model_display": "nice-x", "effort": "high", "ctx_pct": 4 })
    );
    assert_eq!(
        usage("block:web-b"),
        serde_json::json!({ "model": "model-y", "effort": "high", "ctx_pct": 4 }),
        "no alias, no model_display"
    );
}

#[test]
fn ls_text_drops_the_title_glyph() {
    ls().assert()
        .success()
        .stdout(predicate::str::is_match(r"api › main › seat-a +seat-a@demo\n").unwrap())
        .stdout(predicate::str::contains("✳").not());
}

#[test]
fn ls_without_rex_errors_with_next_steps() {
    let home = tempfile::tempdir().unwrap();
    bin()
        .args(["ls", "--json", "--direct"])
        .env_remove("REXBOARD_REX")
        .env_remove("REX_BIN_DIR")
        .env("PATH", home.path())
        .env("HOME", home.path())
        .assert()
        .code(1)
        .stderr(predicate::str::contains("\"code\":\"REX_NOT_FOUND\""))
        .stderr(predicate::str::contains("set REXBOARD_REX"));
}

/// Runs `rexboard watch ARGS` against fake-rex until `done` holds for the lines so far, then
/// stops it with SIGTERM. Fails after 30s, so the test never depends on a short time window.
fn watch_until(
    args: &[&str],
    envs: &[(&str, &str)],
    done: impl Fn(&[serde_json::Value]) -> bool,
) -> (Vec<serde_json::Value>, String) {
    use std::io::{BufRead, BufReader, Read};
    let mut child = std::process::Command::new(env!("CARGO_BIN_EXE_rexboard"))
        .arg("watch")
        .args(args)
        .env("REXBOARD_REX", fixture("fake-rex"))
        .env("XDG_RUNTIME_DIR", NO_SERVE)
        .env("XDG_STATE_HOME", NO_SERVE)
        .env("TMPDIR", NO_SERVE)
        .envs(envs.iter().copied())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    let stdout = child.stdout.take().unwrap();
    let mut stderr = child.stderr.take().unwrap();
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        for line in BufReader::new(stdout).lines() {
            if tx.send(line.unwrap()).is_err() {
                break;
            }
        }
    });
    let errors = std::thread::spawn(move || {
        let mut text = String::new();
        stderr.read_to_string(&mut text).unwrap();
        text
    });
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
    let mut lines = Vec::new();
    while !done(&lines) {
        let left = deadline.saturating_duration_since(std::time::Instant::now());
        match rx.recv_timeout(left) {
            Ok(line) => lines.push(serde_json::from_str(&line).expect("watch prints JSON lines")),
            Err(_) => {
                let _ = child.kill();
                panic!("watch did not reach the end marker in 30s; got {lines:#?}");
            }
        }
    }
    unsafe { libc::kill(child.id() as i32, libc::SIGTERM) };
    assert!(child.wait().unwrap().success(), "watch exits 0 on SIGTERM");
    (lines, errors.join().unwrap())
}

fn count(lines: &[serde_json::Value], host: &str, ty: &str) -> usize {
    lines
        .iter()
        .filter(|line| line["host"] == host && line["type"] == ty)
        .count()
}

#[test]
fn watch_raw_merges_two_hosts() {
    let (lines, _) = watch_until(&["--raw"], &[], |lines| {
        count(lines, "local", "tick") == 1 && count(lines, "mini", "tick") == 1
    });
    let of = |host: &str| -> Vec<&str> {
        lines
            .iter()
            .filter(|line| line["host"] == host)
            .map(|line| line["type"].as_str().unwrap())
            .collect()
    };
    let recorded = |name: &str| -> Vec<String> {
        std::fs::read_to_string(fixture(name))
            .unwrap()
            .lines()
            .map(|line| {
                serde_json::from_str::<serde_json::Value>(line).unwrap()["type"].to_string()
            })
            .map(|ty| ty.trim_matches('"').to_owned())
            .collect()
    };
    assert_eq!(of("local"), recorded("observer-studio.ndjson"));
    assert_eq!(of("mini"), recorded("observer-mini.ndjson"));
    let blocked = lines
        .iter()
        .find(|line| line["host"] == "mini" && line["record"]["state"] == "blocked")
        .unwrap();
    assert_eq!(blocked["record"]["kind"], "permission");
    assert_eq!(blocked["session_id"], "session:web-probe");
}

#[test]
fn watch_raw_restarts_observer_after_exit() {
    let log = tempfile::NamedTempFile::new().unwrap();
    let log_path = log.path().to_str().unwrap();
    let (lines, _) = watch_until(
        &["--raw", "--host", "local"],
        &[("FAKE_REX_EXIT_AFTER", "2"), ("FAKE_REX_LOG", log_path)],
        |lines| count(lines, "local", "down") == 2,
    );
    let types: Vec<_> = lines.iter().map(|l| l["type"].as_str().unwrap()).collect();
    assert_eq!(
        types,
        [
            "snapshot",
            "session_created",
            "down",
            "snapshot",
            "session_created",
            "down"
        ]
    );
    assert!(
        lines
            .iter()
            .all(|line| line["host"] == "local" && line["v"] == 1)
    );
    assert_eq!(lines[2]["retry_in_s"], 1);
    assert_eq!(lines[2]["reason"], "observer exited (exit status: 0)");
    assert_eq!(
        lines[5]["retry_in_s"], 2,
        "a short run must not reset the backoff"
    );
    let argv = std::fs::read_to_string(log.path()).unwrap();
    assert_eq!(argv.matches("do - --all --fail-fast").count(), 2, "{argv}");
}

#[test]
fn watch_raw_down_reason_is_observer_stderr() {
    let (lines, _) = watch_until(
        &["--raw", "--host", "local"],
        &[
            ("FAKE_REX_EXIT_AFTER", "1"),
            (
                "FAKE_REX_STDERR",
                "observer.lua:12: attempt to index a nil value",
            ),
        ],
        |lines| count(lines, "local", "down") == 1,
    );
    assert_eq!(
        lines.last().unwrap()["reason"],
        "observer exited (exit status: 1): observer.lua:12: attempt to index a nil value"
    );
}

#[test]
fn watch_raw_passes_unknown_types_through() {
    let (lines, _) = watch_until(
        &["--raw", "--host", "local"],
        &[(
            "FAKE_REX_APPEND",
            r#"{"v":1,"type":"bell","session_id":"session:api"}"#,
        )],
        |lines| count(lines, "local", "bell") == 1,
    );
    assert_eq!(
        *lines.last().unwrap(),
        serde_json::json!({ "v": 1, "type": "bell", "session_id": "session:api", "host": "local" })
    );
}

#[test]
fn watch_raw_restarts_a_host_after_an_unreadable_line() {
    // Shape Rex sent for a detached block (window_id null) before the observer filtered them.
    let bad = r#"{"v":1,"type":"block_created","session_id":"session:api","block":{"block_id":"block:api-detached"}}"#;
    let (lines, errors) = watch_until(
        &["--raw", "--host", "local"],
        &[("FAKE_REX_APPEND", bad)],
        |lines| count(lines, "local", "snapshot") == 2,
    );
    let down = lines.iter().find(|line| line["type"] == "down").unwrap();
    assert!(
        down["reason"]
            .as_str()
            .unwrap()
            .contains("missing field `window_id`"),
        "{down}"
    );
    assert!(
        errors.contains("warning: local: unexpected observer line from Rex 0.0.1792787366-g623b2d: missing field `window_id`; restarting its observer: {\"v\":1,\"type\":\"block_created\""),
        "{errors}"
    );
    assert!(!errors.contains("will not restart"), "{errors}");
}

#[test]
fn watch_without_raw_is_usage() {
    bin()
        .env("REXBOARD_REX", fixture("fake-rex"))
        .arg("watch")
        .assert()
        .code(2)
        .stderr(predicate::str::contains("watch needs --json or --raw"));
}

#[test]
fn ls_json_adds_board_fields() {
    let panes = ls_json(&mut ls());
    let claude = by_block(&panes, "block:api-claude");
    assert_eq!(claude["since"], "2026-01-01T10:00:00.000Z");
    assert_eq!(claude["since_estimated"], false);
    assert_eq!(claude["seen"], false);
    assert_eq!(claude["stale"], false);
    assert_eq!(claude["group"], "needs_you");
    assert_eq!(claude["last_turn"], serde_json::Value::Null);
    let codex = by_block(&panes, "block:web-codex");
    assert_eq!(
        codex["since_estimated"], true,
        "a seeded working row is a guess"
    );
    assert_eq!(codex["turn_started"], "2026-01-01T10:02:00.000Z");
    assert_eq!(by_block(&panes, "block:api-seat-a")["group"], "unreported");
    assert_eq!(codex["process"], "codex");
    assert_eq!(claude["ext"], serde_json::json!({}), "no extension enabled");
    assert_eq!(claude["usage"], serde_json::Value::Null, "no usage file");
    assert_eq!(by_block(&panes, "block:api-seat-a")["tmux"], true);
    assert_eq!(codex["tmux"], false);
    assert_eq!(claude["marked"], false, "no [[mark]] rule");
    assert_eq!(claude["marked_by"], serde_json::json!([]));
    assert_eq!(claude["view_group"], serde_json::Value::Null, "no --view");
    assert!(panes.iter().all(|p| p["ask"].is_null()));
    assert!(panes.iter().all(|p| p.as_object().unwrap().len() == 34));
}

/// A status line for the fixture's idle seat on `host`, sent after the recorded stream ends.
fn seat_done(session: &str, block: &str) -> String {
    serde_json::json!({ "v": 1, "type": "status", "session_id": session, "block_id": block,
        "record_id": "", "record": { "state": "done", "app": "claude-code",
        "updated_at": "2026-01-01T00:00:00Z" } })
    .to_string()
}

fn rows_where(prints: &[serde_json::Value], block: &str, state: &str) -> bool {
    prints.last().is_some_and(|rows| {
        rows.as_array()
            .unwrap()
            .iter()
            .any(|row| row["block_id"] == block && row["state"] == state)
    })
}

#[test]
fn watch_json_prints_debounced_rows() {
    let marker = seat_done("session:web", "block:web-seat-b");
    let (prints, _) = watch_until(
        &["--json", "--direct", "--host", "mini"],
        &[("FAKE_REX_APPEND_mini", &marker)],
        |prints| rows_where(prints, "block:web-seat-b", "done"),
    );
    assert!(!prints.is_empty());
    let last = prints.last().unwrap().as_array().unwrap();
    assert_eq!(
        last.len(),
        1,
        "the probe pane closed, only the seat is left"
    );
    assert_eq!(last[0]["host"], "mini");
    assert_eq!(last[0]["group"], "needs_you");
    assert_eq!(last[0]["source"], "bridge");
    assert!(
        last[0]
            .get("view_group")
            .is_some_and(serde_json::Value::is_null),
        "watch shares the row but takes no --view: view_group is there and null"
    );
}

#[test]
fn watch_json_restarts_a_host_that_sends_a_bad_record() {
    let bad = r#"{"v":1,"type":"status","session_id":"session:web","block_id":"block:web-seat-b","record_id":"","record":{"app":"x"}}"#;
    let marker = seat_done("session:api", "block:api-seat-a");
    let log = tempfile::NamedTempFile::new().unwrap();
    let mini_starts = || {
        std::fs::read_to_string(log.path())
            .unwrap()
            .matches("-S mini do - --all")
            .count()
    };
    let (_, errors) = watch_until(
        &["--json", "--direct"],
        &[
            ("FAKE_REX_APPEND_mini", bad),
            ("FAKE_REX_APPEND_studio", &marker),
            ("FAKE_REX_LOG", log.path().to_str().unwrap()),
        ],
        |prints| mini_starts() >= 2 && rows_where(prints, "block:api-seat-a", "done"),
    );
    assert!(
        errors.contains(
            "warning: mini: unexpected pane shape from Rex 0.0.1792787366-g623b2d: missing field `state`; restarting its observer: {"
        ),
        "{errors}"
    );
    assert!(!errors.contains("will not restart"), "{errors}");
}

#[test]
fn ls_warns_on_unreadable_updated_at() {
    let mut snapshot: serde_json::Value =
        serde_json::from_slice(&std::fs::read(fixture("snapshot-two-hosts.json")).unwrap())
            .unwrap();
    snapshot["hosts"][1]["sessions"][0]["windows"][0]["blocks"][0]["records"][0]["updated_at"] =
        "yesterday".into();
    let file = tempfile::NamedTempFile::new().unwrap();
    std::fs::write(file.path(), snapshot.to_string()).unwrap();
    let out = ls()
        .env("FAKE_REX_FIXTURE", file.path())
        .arg("--json")
        .assert()
        .success()
        .stderr(predicate::str::contains(
            r#"warning: mini: updated_at "yesterday" is not RFC 3339 (Rex version unknown); time in state is estimated"#,
        ))
        .get_output()
        .stdout
        .clone();
    let panes: Vec<serde_json::Value> = serde_json::from_slice(&out).unwrap();
    assert_eq!(
        by_block(&panes, "block:web-seat-b")["since_estimated"],
        true
    );
}

#[test]
fn ls_text_shows_group_and_estimated_age() {
    ls().assert()
        .success()
        .stdout(predicate::str::starts_with("GROUP"))
        .stdout(predicate::str::is_match(r"\nworking +working +≥\d+d\d+h +codex").unwrap());
}

/// A serve with its own runtime and state dirs, stopped when the test ends.
struct Serve {
    dir: tempfile::TempDir,
    log: std::path::PathBuf,
}

impl Serve {
    fn new() -> Self {
        let dir = tempfile::Builder::new().prefix("rb").tempdir().unwrap();
        std::fs::create_dir(dir.path().join("run")).unwrap();
        let log = dir.path().join("fake-rex.log");
        let serve = Self { dir, log };
        assert!(
            serve.socket().as_os_str().len() <= 103,
            "temp socket path too long"
        );
        serve
    }

    fn envs(&self) -> Vec<(&'static str, String)> {
        let path = |p: std::path::PathBuf| p.to_str().unwrap().to_owned();
        vec![
            ("XDG_STATE_HOME", path(self.dir.path().join("state"))),
            ("XDG_CONFIG_HOME", path(self.dir.path().join("config"))),
            ("TMPDIR", path(self.dir.path().to_owned())),
            ("REXBOARD_REX", path(fixture("fake-rex"))),
            ("FAKE_REX_LOG", path(self.log.clone())),
            // A usage report would go to the pane the tests were started from.
            ("REXBOARD_NO_USAGE_REPORT", "1".to_owned()),
        ]
    }

    fn cmd(&self) -> Command {
        let mut cmd = Command::cargo_bin("rexboard").unwrap();
        cmd.env_remove("XDG_RUNTIME_DIR").envs(self.envs());
        cmd
    }

    fn socket(&self) -> std::path::PathBuf {
        self.file("serve.sock")
    }

    fn config(&self, toml: &str) {
        let dir = self.dir.path().join("config/rexboard");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("config.toml"), toml).unwrap();
    }

    fn log_lines(&self) -> Vec<String> {
        std::fs::read_to_string(&self.log)
            .unwrap_or_default()
            .lines()
            .map(str::to_owned)
            .collect()
    }

    /// The args of each jump script run, from the fake-rex log.
    fn jumps(&self) -> Vec<serde_json::Value> {
        self.log_lines()
            .iter()
            .filter_map(|line| line.strip_prefix("do - --json --args "))
            .filter_map(|args| serde_json::from_str::<serde_json::Value>(args).ok())
            .filter(|args| args.get("block_id").is_some())
            .collect()
    }

    fn file(&self, name: &str) -> std::path::PathBuf {
        self.dir.path().join("state/rexboard").join(name)
    }

    fn pid(&self) -> i64 {
        let text = std::fs::read_to_string(self.file("serve.lock")).unwrap();
        serde_json::from_str::<serde_json::Value>(&text).unwrap()["pid"]
            .as_i64()
            .unwrap()
    }

    fn observer_starts(&self) -> usize {
        std::fs::read_to_string(&self.log)
            .unwrap_or_default()
            .matches("do - --all --fail-fast")
            .count()
    }

    /// `ls --json`. While a just-started serve has no host up yet, `ls` says `every host is
    /// unreachable: local (starting)`, which under load can outlast its own wait; the callers poll
    /// for rows, so that state is waited out (30 s at most) and any other failure ends the test.
    fn rows(&self, extra: &[&str]) -> Vec<serde_json::Value> {
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
        loop {
            let out = self
                .cmd()
                .args(["ls", "--json"])
                .args(extra)
                .output()
                .unwrap();
            if out.status.success() {
                return serde_json::from_slice(&out.stdout).unwrap();
            }
            let said = String::from_utf8_lossy(&out.stderr);
            assert!(
                said.contains("(starting)") && std::time::Instant::now() < deadline,
                "ls failed: {said}"
            );
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
    }
}

impl Drop for Serve {
    /// Stops until serve.lock stays free for 200ms: a spare serve that a racing command started
    /// can take the lock after the first stop.
    fn drop(&mut self) {
        let lock = self.file("serve.lock");
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        while std::time::Instant::now() < deadline {
            let _ = self.cmd().args(["serve", "--stop"]).ok();
            let free_since = std::time::Instant::now();
            while !held(&lock) {
                if free_since.elapsed() >= std::time::Duration::from_millis(200) {
                    return;
                }
                std::thread::sleep(std::time::Duration::from_millis(20));
            }
        }
    }
}

/// Whether something holds the flock on `path`, as rexboard's own probe asks.
fn held(path: &std::path::Path) -> bool {
    use std::os::fd::AsRawFd;
    let Ok(file) = std::fs::File::open(path) else {
        return false;
    };
    let rc = unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_SH | libc::LOCK_NB) };
    rc != 0
}

/// Polls `check` every 20ms for up to 30s. What it waits for (serve starting, an extension's run
/// on its 4s interval, a process answering) takes as long as the machine lets it, and under load
/// 10s was the first budget to run out: a loaded suite failed with "timed out waiting for the
/// first good run" with nothing wrong. A passing wait never uses the rest of the budget.
fn eventually(what: &str, check: impl Fn() -> bool) {
    eventually_within(what, 30, check);
}

fn eventually_within(what: &str, secs: u64, check: impl Fn() -> bool) {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(secs);
    while !check() {
        assert!(
            std::time::Instant::now() < deadline,
            "timed out waiting for {what}"
        );
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
}

fn row<'a>(rows: &'a [serde_json::Value], key: &str) -> &'a serde_json::Value {
    rows.iter()
        .find(|row| row["key"] == key)
        .unwrap_or_else(|| panic!("no row {key} in {rows:#?}"))
}

/// A mini observer stream whose snapshot holds an unseen done pane and a quiet seat.
fn mini_with_done(serve: &Serve) -> String {
    let snapshot = serde_json::json!({ "v": 1, "type": "snapshot", "rex_version": "0.0.1-test",
        "sessions": [{ "session_id": "session:web", "label": "web", "windows": [{
            "window_id": "window:web", "label": "main", "blocks": [
                { "block_id": "block:web-done", "label": "shell", "title": "", "process": {},
                  "records": [{ "state": "done", "app": "claude-code", "msg": "Tests pass",
                                "updated_at": "2026-01-01T00:00:00Z" }] },
                { "block_id": "block:web-quiet", "label": "seat-q", "title": "✳ seat-q@demo",
                  "process": { "name": "tmux" }, "records": {} }
            ] }] }] });
    let path = serve.dir.path().join("observer-mini.ndjson");
    std::fs::write(&path, format!("{snapshot}\n")).unwrap();
    path.to_str().unwrap().to_owned()
}

#[test]
fn serve_is_found_from_any_tmpdir() {
    let serve = Serve::new();
    let ls = |tmp: &str| {
        let dir = serve.dir.path().join(tmp);
        std::fs::create_dir_all(&dir).unwrap();
        let out = serve
            .cmd()
            .env("TMPDIR", &dir)
            .args(["ls", "--json"])
            .assert()
            .success()
            .get_output()
            .stdout
            .clone();
        serde_json::from_slice::<Vec<serde_json::Value>>(&out).unwrap()
    };
    assert!(!ls("tmp-a").is_empty());
    let pid = serve.pid();
    assert!(
        !ls("tmp-b").is_empty(),
        "a caller with another TMPDIR gets rows"
    );
    assert_eq!(serve.pid(), pid, "and reaches the same serve");
    assert!(serve.socket().exists(), "the socket sits beside serve.lock");
    assert_eq!(
        serve.observer_starts(),
        2,
        "no second serve started observers"
    );
}

#[test]
fn a_dead_serve_leaves_nothing_that_stops_the_next() {
    let serve = Serve::new();
    std::fs::create_dir_all(serve.file("")).unwrap();
    let record = serde_json::json!({ "pid": 999_999, "rex": fixture("fake-rex"), "children": [] });
    std::fs::write(serve.file("serve.lock"), record.to_string()).unwrap();
    drop(std::os::unix::net::UnixListener::bind(serve.socket()).unwrap());
    assert!(serve.socket().exists(), "a socket nobody listens on");
    assert!(!serve.rows(&[]).is_empty());
    assert_ne!(serve.pid(), 999_999, "a new serve took the lock");
}

/// A process that holds serve.lock, as a serve would, with no socket: an older build's serve
/// listening elsewhere, or a stuck one. It runs under `sh`, which reaps it, so like a real serve
/// it is not the test's child. Returns `sh` and the holder's pid.
fn hold_lock(serve: &Serve) -> (std::process::Child, i32) {
    std::fs::create_dir_all(serve.file("")).unwrap();
    let lock = serve.file("serve.lock");
    let perl = r#"use Fcntl ':flock'; open F, '>>', $ARGV[0] or die; flock F, LOCK_EX or die; $| = 1; print "$$\n"; sleep 30"#;
    let mut sh = std::process::Command::new("sh")
        .args(["-c", r#"perl -e "$1" "$0" & wait"#])
        .arg(&lock)
        .arg(perl)
        .stdout(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    let mut line = String::new();
    std::io::BufRead::read_line(
        &mut std::io::BufReader::new(sh.stdout.take().unwrap()),
        &mut line,
    )
    .unwrap();
    let pid: i32 = line.trim().parse().unwrap();
    let record = serde_json::json!({ "pid": pid, "rex": fixture("fake-rex"), "children": [] });
    std::fs::write(&lock, record.to_string()).unwrap();
    (sh, pid)
}

#[test]
fn a_lock_held_by_another_program_is_left_alone() {
    let serve = Serve::new();
    let (mut sh, pid) = hold_lock(&serve);
    let out = serve
        .cmd()
        .args(["ls", "--json"])
        .assert()
        .failure()
        .get_output()
        .stderr
        .clone();
    let text = String::from_utf8_lossy(&out);
    let alive = unsafe { libc::kill(pid, 0) } == 0;
    unsafe { libc::kill(pid, libc::SIGTERM) };
    sh.wait().unwrap();
    assert!(alive, "the holder was not signalled");
    assert!(
        text.contains(&format!(
            "serve.lock names pid {pid}, which does not answer and is not rexboard, so it was left alone"
        )),
        "{text}"
    );
    assert!(text.contains("kill <the pid lsof shows>"), "{text}");
    assert!(!text.contains("restarted serve"), "{text}");
    assert_eq!(serve.observer_starts(), 0, "no second serve was started");
}

/// The lines `rexboard ls --json` printed on stderr, and its rows.
fn ls_with_stderr(cmd: &mut Command) -> (String, Vec<serde_json::Value>) {
    let out = cmd
        .args(["ls", "--json"])
        .assert()
        .success()
        .get_output()
        .clone();
    (
        String::from_utf8_lossy(&out.stderr).into_owned(),
        serde_json::from_slice(&out.stdout).unwrap(),
    )
}

#[test]
fn a_rexboard_serve_that_does_not_answer_is_replaced_once() {
    let serve = Serve::new();
    serve.rows(&[]);
    let old = serve.pid();
    // Still serve, still holding the lock, but nobody can reach it, as after an upgrade that
    // moved the socket.
    std::fs::remove_file(serve.socket()).unwrap();
    let (said, rows) = ls_with_stderr(&mut serve.cmd());
    assert!(!rows.is_empty());
    assert!(
        said.contains(&format!("restarted serve (pid {old} did not answer) -> ")),
        "{said}"
    );
    assert_ne!(
        unsafe { libc::kill(old as i32, 0) },
        0,
        "serve {old} is gone"
    );
    assert_ne!(serve.pid(), old, "a new serve holds the lock");
    let log = std::fs::read_to_string(serve.file("serve.log")).unwrap();
    assert_eq!(log.matches("restarted serve").count(), 1, "{log}");
    let (said, _) = ls_with_stderr(&mut serve.cmd());
    assert!(!said.contains("restarted"), "only once: {said}");
}

/// Runs `ls --json` 12 times at once; the stderr of each one that failed.
fn twelve_at_once(serve: &Serve) -> Vec<String> {
    let clients: Vec<_> = (0..12)
        .map(|_| {
            std::process::Command::new(assert_cmd::cargo::cargo_bin("rexboard"))
                .env_remove("XDG_RUNTIME_DIR")
                .envs(serve.envs())
                .args(["ls", "--json"])
                .stdout(std::process::Stdio::piped())
                .stderr(std::process::Stdio::piped())
                .spawn()
                .unwrap()
        })
        .collect();
    clients
        .into_iter()
        .map(|client| client.wait_with_output().unwrap())
        .filter(|out| !out.status.success())
        .map(|out| String::from_utf8_lossy(&out.stderr).into_owned())
        .collect()
}

fn restarts(serve: &Serve) -> usize {
    std::fs::read_to_string(serve.file("serve.log"))
        .unwrap_or_default()
        .matches("restarted serve")
        .count()
}

#[test]
fn many_commands_at_once_heal_a_silent_serve_once_and_all_get_rows() {
    let serve = Serve::new();
    serve.rows(&[]);
    std::fs::remove_file(serve.socket()).unwrap();
    let failed = twelve_at_once(&serve);
    assert!(failed.is_empty(), "every command got rows: {failed:#?}");
    assert_eq!(restarts(&serve), 1, "one restart");
}

#[test]
fn many_commands_at_once_replace_an_older_serve_once() {
    let serve = Serve::new();
    serve
        .cmd()
        .env("REXBOARD_TEST_VERSION", "0.0.1")
        .arg("serve")
        .assert()
        .success();
    let failed = twelve_at_once(&serve);
    assert!(failed.is_empty(), "every command got rows: {failed:#?}");
    assert_eq!(restarts(&serve), 1, "one restart");
}

#[test]
fn an_older_serve_is_restarted_once_and_a_newer_one_is_kept() {
    let serve = Serve::new();
    serve
        .cmd()
        .env("REXBOARD_TEST_VERSION", "0.0.1")
        .arg("serve")
        .assert()
        .success();
    let old = serve.pid();
    let (said, rows) = ls_with_stderr(&mut serve.cmd());
    assert!(!rows.is_empty());
    let mine = env!("CARGO_PKG_VERSION");
    assert!(
        said.contains(&format!("restarted serve 0.0.1 -> {mine}")),
        "{said}"
    );
    assert_ne!(serve.pid(), old, "a new serve holds the lock");
    let (said, _) = ls_with_stderr(&mut serve.cmd());
    assert!(
        !said.contains("restarted"),
        "the same version stays: {said}"
    );

    let newer = Serve::new();
    newer
        .cmd()
        .env("REXBOARD_TEST_VERSION", "99.0.0")
        .arg("serve")
        .assert()
        .success();
    let kept = newer.pid();
    let (said, _) = ls_with_stderr(&mut newer.cmd());
    assert!(!said.contains("restarted"), "a newer serve is kept: {said}");
    assert_eq!(newer.pid(), kept);
}

#[cfg(target_os = "macos")]
#[test]
fn serve_stop_finds_a_serve_whose_binary_was_deleted() {
    let serve = Serve::new();
    let bin_dir = tempfile::tempdir().unwrap();
    let copy = bin_dir.path().join("rexboard");
    std::fs::copy(assert_cmd::cargo::cargo_bin("rexboard"), &copy).unwrap();
    // Under sh, which reaps it, so like a real serve it is not the test's child.
    let mut sh = std::process::Command::new("sh")
        .args(["-c", r#""$0" serve --foreground >/dev/null 2>&1 & wait"#])
        .arg(&copy)
        .env_remove("XDG_RUNTIME_DIR")
        .envs(serve.envs())
        .spawn()
        .unwrap();
    // Answering, not just a socket file: serve binds the socket, then sets its mode, then starts
    // accepting, and a socket removed in between fails its chmod and ends serve with ENOENT.
    eventually("the copied serve answers", || {
        use std::io::{BufRead, Write};
        std::os::unix::net::UnixStream::connect(serve.socket())
            .and_then(|mut stream| {
                stream.set_read_timeout(Some(std::time::Duration::from_secs(5)))?;
                stream.write_all(b"{\"cmd\":\"rows\"}\n")?;
                let mut line = String::new();
                std::io::BufReader::new(stream).read_line(&mut line)?;
                Ok(!line.is_empty())
            })
            .unwrap_or(false)
    });
    let pid = serve.pid();
    // A failed assertion must not leave the copied serve running and cargo test waiting on sh.
    struct Kill(i64);
    impl Drop for Kill {
        fn drop(&mut self) {
            unsafe { libc::kill(self.0 as i32, libc::SIGKILL) };
        }
    }
    let _kill = Kill(pid);
    std::fs::remove_file(&copy).unwrap();
    std::fs::remove_file(serve.socket()).unwrap();
    serve
        .cmd()
        .args(["serve", "--stop"])
        .assert()
        .success()
        .stdout("serve stopped\n");
    sh.wait().unwrap();
    assert_ne!(
        unsafe { libc::kill(pid as i32, 0) },
        0,
        "serve {pid} is gone"
    );
}

#[test]
fn serve_stop_ends_a_serve_that_holds_the_lock_but_does_not_answer() {
    let serve = Serve::new();
    serve.rows(&[]);
    let pid = serve.pid();
    // Still serve, still holding the lock, but nobody can reach it.
    std::fs::remove_file(serve.socket()).unwrap();
    serve
        .cmd()
        .args(["serve", "--stop"])
        .assert()
        .success()
        .stdout("serve stopped\n");
    assert_ne!(
        unsafe { libc::kill(pid as i32, 0) },
        0,
        "serve {pid} is gone"
    );
}

#[test]
fn serve_stop_signals_nothing_when_the_lock_names_another_program() {
    let serve = Serve::new();
    let (mut sh, pid) = hold_lock(&serve);
    let out = serve
        .cmd()
        .args(["serve", "--stop"])
        .assert()
        .failure()
        .get_output()
        .stderr
        .clone();
    let text = String::from_utf8_lossy(&out);
    let alive = unsafe { libc::kill(pid, 0) } == 0;
    unsafe { libc::kill(pid, libc::SIGTERM) };
    sh.wait().unwrap();
    assert!(alive, "the holder was not signalled");
    assert!(
        text.contains(&format!(
            "serve.lock names pid {pid}, which does not answer and is not rexboard, so it was left alone"
        )) && !text.contains("retry"),
        "the same refusal as any command's: {text}"
    );
}

#[test]
fn xdg_runtime_dir_does_not_split_callers() {
    let serve = Serve::new();
    let run = serve.dir.path().join("run");
    let ls = |cmd: &mut Command| {
        let out = cmd
            .args(["ls", "--json"])
            .assert()
            .success()
            .get_output()
            .stdout
            .clone();
        serde_json::from_slice::<Vec<serde_json::Value>>(&out).unwrap()
    };
    assert!(!ls(serve.cmd().env("XDG_RUNTIME_DIR", &run)).is_empty());
    let pid = serve.pid();
    assert!(
        !ls(&mut serve.cmd()).is_empty(),
        "a caller without XDG_RUNTIME_DIR gets rows"
    );
    assert_eq!(serve.pid(), pid, "from the same serve");
    assert!(
        !run.join("rexboard.sock").exists(),
        "XDG_RUNTIME_DIR is not used"
    );
}

#[test]
fn serve_autostarts_and_answers_rows() {
    let serve = Serve::new();
    assert!(!serve.socket().exists());
    let rows = serve.rows(&[]);
    assert_eq!(row(&rows, "local/block:api-seat-a")["host"], "local");
    assert_eq!(row(&rows, "mini/block:web-seat-b")["host"], "mini");
    let pid = serve.pid();
    assert_eq!(serve.observer_starts(), 2, "one observer per host");
    serve.rows(&["--host", "mini"]);
    assert_eq!(serve.pid(), pid, "the second ls reuses serve");
    assert_eq!(serve.observer_starts(), 2, "and starts no new observers");
}

#[test]
fn serve_persists_seen_across_restart() {
    let serve = Serve::new();
    let observer = mini_with_done(&serve);
    let with_mini = |cmd: &mut Command| {
        cmd.env("FAKE_REX_OBSERVER_mini", &observer);
    };
    let mut ls = serve.cmd();
    with_mini(&mut ls);
    let first: Vec<serde_json::Value> = serde_json::from_slice(
        &ls.args(["ls", "--json"])
            .assert()
            .success()
            .get_output()
            .stdout,
    )
    .unwrap();
    let done = row(&first, "mini/block:web-done");
    assert_eq!(done["seen"], false);
    let quiet_since = row(&first, "mini/block:web-quiet")["since"].clone();
    let first_pid = serve.pid();
    serve
        .cmd()
        .args(["seen", "mini/block:web-done"])
        .assert()
        .success()
        .stdout("seen mini/block:web-done\n");
    serve
        .cmd()
        .args(["serve", "--stop"])
        .assert()
        .success()
        .stdout("serve stopped\n");
    let state = std::fs::read_to_string(serve.file("state.json")).unwrap();
    assert!(state.contains(r#""mini/block:web-done":{"#), "{state}");
    let mut again = serve.cmd();
    with_mini(&mut again);
    let second: Vec<serde_json::Value> = serde_json::from_slice(
        &again
            .args(["ls", "--json"])
            .assert()
            .success()
            .get_output()
            .stdout,
    )
    .unwrap();
    assert_ne!(serve.pid(), first_pid, "a new serve answered");
    let done = row(&second, "mini/block:web-done");
    assert_eq!(done["seen"], true, "seen survives the restart");
    assert_eq!(done["since"], "2026-01-01T00:00:00.000Z");
    assert_eq!(
        row(&second, "mini/block:web-quiet")["since"],
        quiet_since,
        "an unchanged pane keeps its since"
    );
}

/// Ends serve, lets `edit` change what it saved, and returns the row of `mini`'s one pane, done
/// with `msg` at `at`, as a new serve shows it.
fn done_after_a_restart(
    serve: &Serve,
    (msg, at): (&str, &str),
    edit: impl Fn(&mut serde_json::Value),
) -> serde_json::Value {
    serve.cmd().args(["serve", "--stop"]).assert().success();
    if let Ok(text) = std::fs::read_to_string(serve.file("state.json")) {
        assert!(!text.contains("pass"), "no message in state.json: {text}");
        let mut state = serde_json::from_str(&text).unwrap();
        edit(&mut state);
        std::fs::write(serve.file("state.json"), state.to_string()).unwrap();
    }
    let snapshot = serde_json::json!({ "v": 1, "type": "snapshot", "rex_version": "0.0.1-test",
        "sessions": [{ "session_id": "session:web", "label": "web", "windows": [{
            "window_id": "window:web", "label": "main", "blocks": [
                { "block_id": "block:web-done", "label": "seat-a", "title": "", "process": {},
                  "records": [{ "state": "done", "app": "claude-code", "msg": msg,
                                "updated_at": at }] }] }] }] });
    let observer = serve.dir.path().join("observer-mini.ndjson");
    std::fs::write(&observer, format!("{snapshot}\n")).unwrap();
    let out = serve
        .cmd()
        .env("FAKE_REX_OBSERVER_mini", &observer)
        .args(["ls", "--json"])
        .assert()
        .success();
    let rows: Vec<serde_json::Value> = serde_json::from_slice(&out.get_output().stdout).unwrap();
    row(&rows, "mini/block:web-done").clone()
}

#[test]
fn a_result_that_came_while_serve_was_down_is_unseen() {
    let serve = Serve::new();
    let first = ("Tests pass", "2026-01-01T00:00:00Z");
    let second = ("Docs pass", "2026-01-01T00:05:00Z");
    let keep = |_: &mut serde_json::Value| {};
    let mark = || {
        serve
            .cmd()
            .args(["seen", "mini/block:web-done"])
            .assert()
            .success();
    };
    done_after_a_restart(&serve, first, keep);
    mark();
    let same = done_after_a_restart(&serve, first, keep);
    assert_eq!(same["seen"], true, "the same result was dealt with");
    let new = done_after_a_restart(&serve, second, keep);
    assert_eq!(new["seen"], false);
    assert_eq!(new["group"], "needs_you");
    assert_eq!(new["since"], "2026-01-01T00:05:00.000Z", "its own age");

    mark();
    let third = ("Lint pass", "2026-01-01T00:09:00Z");
    let upgraded = done_after_a_restart(&serve, third, |state| {
        let pane = state["panes"]["mini/block:web-done"]
            .as_object_mut()
            .unwrap();
        pane.remove("report").expect("this version's own field");
    });
    assert_eq!(
        upgraded["seen"], true,
        "a state.json from an older version brings back nothing"
    );
}

#[test]
fn serve_refuses_second_instance() {
    let serve = Serve::new();
    serve
        .cmd()
        .arg("serve")
        .assert()
        .success()
        .stdout(predicate::str::starts_with("serve started"));
    serve
        .cmd()
        .args(["serve", "--foreground", "--json"])
        .assert()
        .code(1)
        .stderr(predicate::str::contains("\"code\":\"SERVE_RUNNING\""));
    serve
        .cmd()
        .arg("serve")
        .assert()
        .success()
        .stdout(predicate::str::starts_with("serve is already running"));
}

#[test]
fn seen_command_marks_row_and_subscribers_see_it() {
    let serve = Serve::new();
    let observer = mini_with_done(&serve);
    let mut envs: Vec<(&str, String)> = serve.envs();
    envs.push(("FAKE_REX_OBSERVER_mini", observer));
    let envs: Vec<(&str, &str)> = envs.iter().map(|(k, v)| (*k, v.as_str())).collect();
    let marked = std::cell::Cell::new(false);
    let seen_of = |prints: &[serde_json::Value]| -> Option<bool> {
        prints
            .last()?
            .as_array()?
            .iter()
            .find(|r| r["key"] == "mini/block:web-done")?["seen"]
            .as_bool()
    };
    let (prints, _) = watch_until(&["--json"], &envs, |prints| match seen_of(prints) {
        Some(false) if !marked.get() => {
            serve
                .cmd()
                .args(["seen", "mini/block:web-done"])
                .assert()
                .success();
            marked.set(true);
            false
        }
        Some(true) => true,
        _ => false,
    });
    assert!(marked.get());
    assert_eq!(seen_of(&prints), Some(true));
    serve
        .cmd()
        .args(["seen", "mini/block:nope", "--json"])
        .assert()
        .code(1)
        .stderr(predicate::str::contains("\"code\":\"NOT_FOUND\""));
}

#[test]
fn serve_cleans_stale_socket() {
    let serve = Serve::new();
    std::fs::create_dir_all(serve.file("")).unwrap();
    drop(std::os::unix::net::UnixListener::bind(serve.socket()).unwrap());
    assert!(serve.socket().exists(), "a socket file nobody listens on");
    let rows = serve.rows(&[]);
    assert!(!rows.is_empty());
}

#[test]
fn serve_next_cycles_through_needs_you() {
    use std::io::{BufRead, BufReader, Write};
    let serve = Serve::new();
    let observer = mini_with_done(&serve);
    let mut ls = serve.cmd();
    ls.env("FAKE_REX_OBSERVER_mini", &observer)
        .args(["ls", "--json"])
        .assert()
        .success();
    let ask = |request: serde_json::Value| -> serde_json::Value {
        let mut stream = std::os::unix::net::UnixStream::connect(serve.socket()).unwrap();
        writeln!(stream, "{request}").unwrap();
        let mut line = String::new();
        BufReader::new(stream).read_line(&mut line).unwrap();
        serde_json::from_str(&line).unwrap()
    };
    let first = ask(serde_json::json!({ "cmd": "next" }));
    assert_eq!(first["row"]["key"], "mini/block:web-done");
    let again = ask(serde_json::json!({ "cmd": "next", "after": "mini/block:web-done" }));
    assert_eq!(
        again["row"]["key"], "mini/block:web-done",
        "one pane wraps to itself"
    );
    ask(serde_json::json!({ "cmd": "seen", "key": "mini/block:web-done" }));
    let none = ask(serde_json::json!({ "cmd": "next" }));
    assert_eq!(none["error"]["code"], "NOBODY_NEEDS_YOU");
    let bad = ask(serde_json::json!({ "cmd": "dance" }));
    assert_eq!(bad["error"]["code"], "USAGE");
}

#[test]
fn serve_restarts_a_host_that_sends_a_bad_record() {
    let serve = Serve::new();
    let bad = r#"{"v":1,"type":"status","session_id":"session:web","block_id":"block:web-seat-b","record_id":"","record":{"app":"x"}}"#;
    serve
        .cmd()
        .env("FAKE_REX_APPEND_mini", bad)
        .args(["ls", "--json"])
        .assert()
        .success();
    eventually("a second mini observer", || serve.observer_starts() >= 3);
    let log = std::fs::read_to_string(serve.file("serve.log")).unwrap();
    assert!(
        log.contains("warning: mini: unexpected pane shape from Rex 0.0.1792787366-g623b2d: missing field `state`; restarting its observer: {"),
        "{log}"
    );
    assert!(!log.contains("will not restart"), "{log}");
}

#[test]
fn a_subscriber_hears_that_a_host_without_panes_went_down() {
    use std::io::{BufRead, Write};
    let serve = Serve::new();
    let empty = serve.dir.path().join("observer-empty.ndjson");
    std::fs::write(
        &empty,
        "{\"v\":1,\"type\":\"snapshot\",\"rex_version\":\"0.0.1-test\",\"sessions\":[]}\n",
    )
    .unwrap();
    let mut ls = serve.cmd();
    ls.env("FAKE_REX_OBSERVER_mini", &empty);
    ls.args(["ls", "--json"]).assert().success();

    let mut stream = std::os::unix::net::UnixStream::connect(serve.socket()).unwrap();
    stream.write_all(b"{\"cmd\":\"subscribe\"}\n").unwrap();
    stream
        .set_read_timeout(Some(std::time::Duration::from_secs(30)))
        .unwrap();
    let mut lines = std::io::BufReader::new(stream).lines();
    let mut hears = |state: &str| {
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
        while std::time::Instant::now() < deadline {
            let line: serde_json::Value =
                serde_json::from_str(&lines.next().unwrap().unwrap()).unwrap();
            if line["hosts"]["mini"] == state {
                return;
            }
        }
        panic!("mini was never sent as {state}");
    };
    hears("up");
    let recorded = || {
        let record = std::fs::read_to_string(serve.file("serve.lock")).ok()?;
        let record: serde_json::Value = serde_json::from_str(&record).ok()?;
        i32::try_from(record["children"][1].as_i64()?).ok()
    };
    // serve records its observers once a second.
    let observer_after = |old: i32| {
        let found = std::cell::Cell::new(old);
        eventually("mini's observer in serve.lock", || {
            found.set(recorded().unwrap_or(old));
            found.get() != old
        });
        found.get()
    };
    let first = observer_after(0);
    unsafe { libc::kill(-first, libc::SIGTERM) };
    // Down for 2 s the second time, longer than the second between two checks.
    unsafe { libc::kill(-observer_after(first), libc::SIGTERM) };
    hears("down");
    hears("up");
}

#[test]
fn serve_sweep_skips_a_pid_that_is_not_its_observer() {
    let serve = Serve::new();
    let mut bystander = std::process::Command::new("sleep")
        .arg("30")
        .spawn()
        .unwrap();
    std::fs::create_dir_all(serve.file("")).unwrap();
    let record = serde_json::json!({ "pid": 999_999, "rex": fixture("fake-rex"),
        "children": [bystander.id()] });
    std::fs::write(serve.file("serve.lock"), record.to_string()).unwrap();
    serve.rows(&[]);
    let log = serve.file("serve.log");
    eventually("the sweep line in serve.log", || {
        std::fs::read_to_string(&log)
            .unwrap_or_default()
            .contains("sweep: skipped pid")
    });
    assert!(
        bystander.try_wait().unwrap().is_none(),
        "the bystander is still running"
    );
    bystander.kill().unwrap();
    bystander.wait().unwrap();
}

#[test]
fn serve_subscriber_gets_rows_as_soon_as_hosts_report() {
    let serve = Serve::new();
    let mut envs = serve.envs();
    // A wall-clock budget counted process starts, which a loaded machine stretches past the
    // fallback without serve waiting for it. With the fallback out of reach, rows arriving at
    // all (watch_until gives up after 30s) means they came from the hosts' reports.
    envs.push(("REXBOARD_TEST_READY_WITHIN_SECS", "600".to_owned()));
    let envs: Vec<(&str, &str)> = envs.iter().map(|(k, v)| (*k, v.as_str())).collect();
    let (prints, _) = watch_until(&["--json"], &envs, |prints| !prints.is_empty());
    assert!(!prints[0].as_array().unwrap().is_empty());
}

#[test]
fn serve_keeps_memory_of_a_host_that_stays_silent_for_a_run() {
    let serve = Serve::new();
    let observer = mini_with_done(&serve);
    let silent = serve.dir.path().join("silent.ndjson");
    std::fs::write(&silent, "").unwrap();
    let run = |mini: &str| -> Vec<serde_json::Value> {
        let out = serve
            .cmd()
            .env("FAKE_REX_OBSERVER_mini", mini)
            .args(["ls", "--json"])
            .assert()
            .success()
            .get_output()
            .stdout
            .clone();
        serde_json::from_slice(&out).unwrap()
    };
    run(&observer);
    serve
        .cmd()
        .args(["seen", "mini/block:web-done"])
        .assert()
        .success();
    serve.cmd().args(["serve", "--stop"]).assert().success();
    let quiet = run(silent.to_str().unwrap());
    assert!(
        quiet.iter().all(|row| row["host"] != "mini"),
        "mini sent nothing this run"
    );
    serve.cmd().args(["serve", "--stop"]).assert().success();
    let state = std::fs::read_to_string(serve.file("state.json")).unwrap();
    assert!(state.contains(r#""mini/block:web-done":{"#), "{state}");
    let back = run(&observer);
    assert_eq!(
        row(&back, "mini/block:web-done")["seen"],
        true,
        "seen survives a silent run"
    );
}

#[test]
fn seen_without_a_host_is_usage() {
    bin()
        .args(["seen", "block:abc", "--json"])
        .assert()
        .code(2)
        .stderr(predicate::str::contains("KEY must be HOST/BLOCK_ID"));
}

#[test]
fn ls_text_squeezes_long_labels_and_dates_only_reported_rows() {
    let out = ls().assert().success().get_output().stdout.clone();
    let text = String::from_utf8(out).unwrap();
    assert!(
        text.contains("web › 2-openrig:ri…89abcdef#l2 › seat-r"),
        "a long tab label is squeezed in the middle:\n{text}"
    );
    let seat = text.lines().find(|l| l.contains("seat-a@demo")).unwrap();
    assert!(
        seat.contains("unreported  idle     -  "),
        "no record, no age: {seat}"
    );
    let panes = ls_json(&mut ls());
    let review = by_block(&panes, "block:web-rig-review");
    assert_eq!(
        review["tab"], "2-openrig:rig:demo-team#0123456789abcdef#l2",
        "--json keeps the full label"
    );
    let seat = by_block(&panes, "block:api-seat-a");
    assert_eq!(
        seat["since_estimated"], true,
        "no record: since is a guess, as docs/cli.md says"
    );
}

/// Runs `rexboard board` on a fresh pty, sends `signal` (if any) once the
/// board is on the alternate screen, and returns everything it wrote plus how it exited.
fn board_under_pty(
    signal: Option<libc::c_int>,
    hang_up: bool,
) -> (String, std::process::ExitStatus) {
    let ran = on_pty(&["board"], None, &[], &[], signal, hang_up);
    (ran.out, ran.status)
}

/// What a run on a pty wrote, how it exited, and whether it was still running 2.5 s after the
/// last key sent (`alive`; always true without keys).
struct Ran {
    out: String,
    status: std::process::ExitStatus,
    alive: bool,
}

/// Runs `rexboard ARGS` on a fresh pty, against `serve`'s rows when there is one, until it is on
/// the alternate screen and has drawn every `expect` (or has exited with them said), then types
/// each of `send` and, if it is still running, sends `signal` (if any).
fn on_pty(
    args: &[&str],
    serve: Option<&Serve>,
    expect: &[&str],
    send: &[&str],
    signal: Option<libc::c_int>,
    hang_up: bool,
) -> Ran {
    on_pty_env(args, serve, expect, send, signal, hang_up, &[], &|| {})
}

/// `on_pty` with more of the child's environment, and `during`, run once it has drawn and before
/// anything is typed or sent to it.
#[allow(clippy::too_many_arguments)]
fn on_pty_env(
    args: &[&str],
    serve: Option<&Serve>,
    expect: &[&str],
    send: &[&str],
    signal: Option<libc::c_int>,
    hang_up: bool,
    env: &[(&str, &str)],
    during: &dyn Fn(),
) -> Ran {
    use std::io::{Read, Write};
    use std::os::fd::FromRawFd;
    let size = libc::winsize {
        ws_row: 24,
        ws_col: 80,
        ws_xpixel: 0,
        ws_ypixel: 0,
    };
    // Both ends close-on-exec from the start. openpty sets it in a second step, and a child
    // that another test spawned in between kept the master open, so closing it hung nothing up.
    let master = unsafe {
        libc::open(
            c"/dev/ptmx".as_ptr(),
            libc::O_RDWR | libc::O_NOCTTY | libc::O_CLOEXEC,
        )
    };
    assert!(master >= 0, "no pty");
    assert_eq!(unsafe { libc::grantpt(master) }, 0, "grantpt");
    assert_eq!(unsafe { libc::unlockpt(master) }, 0, "unlockpt");
    let name = {
        // ptsname returns a static buffer that parallel tests would share.
        static PTSNAME: std::sync::Mutex<()> = std::sync::Mutex::new(());
        let _guard = PTSNAME
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        unsafe { std::ffi::CStr::from_ptr(libc::ptsname(master)) }.to_owned()
    };
    let slave = unsafe {
        libc::open(
            name.as_ptr(),
            libc::O_RDWR | libc::O_NOCTTY | libc::O_CLOEXEC,
        )
    };
    assert!(slave >= 0, "no pty slave");
    assert_eq!(
        unsafe { libc::ioctl(slave, libc::TIOCSWINSZ, &raw const size) },
        0
    );
    let stdio = || unsafe {
        std::process::Stdio::from_raw_fd(libc::fcntl(slave, libc::F_DUPFD_CLOEXEC, 0))
    };
    // No setsid or controlling tty: crossterm reads a tty stdin, and a pre_exec fork from the
    // busy parallel suite got the child SIGKILLed in about a third of runs.
    let mut cmd = std::process::Command::new(env!("CARGO_BIN_EXE_rexboard"));
    cmd.args(args)
        .env("REXBOARD_REX", fixture("fake-rex"))
        .env("XDG_RUNTIME_DIR", NO_SERVE)
        .env("XDG_STATE_HOME", NO_SERVE)
        .env("TMPDIR", NO_SERVE)
        .env("TERM", "xterm-256color")
        .stdin(stdio())
        .stdout(stdio())
        .stderr(stdio());
    if let Some(serve) = serve {
        cmd.env_remove("XDG_RUNTIME_DIR").envs(serve.envs());
        cmd.env(
            "FAKE_REX_OBSERVER_studio",
            serve.dir.path().join("observer-studio-quiet.ndjson"),
        )
        .env(
            "FAKE_REX_OBSERVER_mini",
            serve.dir.path().join("observer-mini-needing.ndjson"),
        )
        .env_remove("REX_BLOCK")
        .env_remove("REX_CLIENT");
    }
    cmd.envs(env.iter().copied());
    let mut child = cmd.spawn().unwrap();
    unsafe { libc::close(slave) };
    let seen = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    let close = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let (sink, closing) = (seen.clone(), close.clone());
    unsafe { libc::fcntl(master, libc::F_SETFL, libc::O_NONBLOCK) };
    let reader = std::thread::spawn(move || {
        // Owns the master: dropping it on `close` hangs up the terminal, as a closed window does.
        let mut file = unsafe { std::fs::File::from_raw_fd(master) };
        let mut chunk = [0; 4096];
        while !closing.load(std::sync::atomic::Ordering::SeqCst) {
            match file.read(&mut chunk) {
                Ok(0) => break,
                Ok(n) => sink.lock().unwrap().extend_from_slice(&chunk[..n]),
                Err(err) if err.kind() == std::io::ErrorKind::WouldBlock => {
                    std::thread::sleep(std::time::Duration::from_millis(10));
                }
                Err(_) => break,
            }
        }
    });
    let text = || String::from_utf8_lossy(&seen.lock().unwrap()).into_owned();
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    let drawn =
        || text().contains("\x1b[?1049h") && expect.iter().all(|want| text().contains(want));
    while !drawn() {
        let exited = child.try_wait().unwrap();
        if std::time::Instant::now() >= deadline || exited.is_some() {
            if let Some(status) = exited {
                // It said what it had to and left: its last bytes may still be on their way.
                let said = std::time::Instant::now() + std::time::Duration::from_secs(5);
                while !expect.iter().all(|want| text().contains(want))
                    && std::time::Instant::now() < said
                {
                    std::thread::sleep(std::time::Duration::from_millis(20));
                }
                return Ran {
                    out: text(),
                    status,
                    alive: false,
                };
            }
            let _ = child.kill();
            panic!(
                "no alternate screen in 10s with {expect:?}; output {:?}",
                text()
            );
        }
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    during();
    let mut alive = true;
    if !send.is_empty() {
        let mut writer =
            unsafe { std::fs::File::from_raw_fd(libc::fcntl(master, libc::F_DUPFD_CLOEXEC, 0)) };
        std::thread::sleep(std::time::Duration::from_millis(400));
        for keys in send {
            writer.write_all(keys.as_bytes()).unwrap();
            std::thread::sleep(std::time::Duration::from_millis(150));
        }
        drop(writer);
        let until = std::time::Instant::now() + std::time::Duration::from_millis(2500);
        while std::time::Instant::now() < until && child.try_wait().unwrap().is_none() {
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        if let Some(status) = child.try_wait().unwrap() {
            std::thread::sleep(std::time::Duration::from_millis(300));
            return Ran {
                out: text(),
                status,
                alive: false,
            };
        }
        alive = true;
    }
    if hang_up {
        close.store(true, std::sync::atomic::Ordering::SeqCst);
        reader.join().unwrap();
    }
    if let Some(signal) = signal {
        unsafe { libc::kill(child.id() as i32, signal) };
    }
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    let status = loop {
        if let Some(status) = child.try_wait().unwrap() {
            break status;
        }
        if std::time::Instant::now() >= deadline {
            let _ = child.kill();
            panic!("board did not exit within 5s of signal {signal:?} (hang up: {hang_up})");
        }
        std::thread::sleep(std::time::Duration::from_millis(20));
    };
    if !hang_up {
        // The cursor is shown by a write after the one that leaves the alternate screen.
        eventually("the restore sequence", || {
            let out = text();
            out.rfind("\x1b[?1049l")
                .is_some_and(|left| out[left..].contains("\x1b[?25h"))
        });
    }
    Ran {
        out: text(),
        status,
        alive,
    }
}

#[test]
fn board_restores_the_terminal_on_sigterm_and_sighup() {
    for signal in [libc::SIGTERM, libc::SIGHUP] {
        let (out, status) = board_under_pty(Some(signal), false);
        assert!(status.success(), "signal {signal}: {status:?}");
        let entered = out.find("\x1b[?1049h").unwrap();
        let left = out.rfind("\x1b[?1049l").unwrap();
        assert!(
            left > entered,
            "the alternate screen is left after it was entered"
        );
        assert!(
            out[left..].contains("\x1b[?25h"),
            "the cursor is shown again"
        );
    }
}

#[test]
fn ls_does_not_suspect_a_seat_under_tmux_by_its_title() {
    // tmux owns the title and keeps the idle glyph while the agent works.
    let panes = ls_json(&mut ls());
    let seat = by_block(&panes, "block:web-rig-review");
    assert_eq!(seat["state"], "working");
    assert_eq!(seat["suspect"], false, "{seat}");
    assert_eq!(seat["group"], "working");
    let out = ls().assert().success().get_output().stdout.clone();
    let text = String::from_utf8(out).unwrap();
    let line = text.lines().find(|l| l.contains("seat-r")).unwrap();
    assert!(!line.contains("idle?"), "{line}");
}

const MARK_SEAT_OLD: &str = "[[mark]]\nblock = \"seat-old\"\n";

#[test]
fn board_and_pick_open_narrowed_by_status_filter_and_view() {
    let serve = needing_with(MARK_SEAT_OLD);
    for command in ["board", "pick"] {
        let out = on_pty(
            &[command, "--status", "marked"],
            Some(&serve),
            &["only marked", "seat-old"],
            &[],
            Some(libc::SIGTERM),
            false,
        )
        .out;
        assert!(
            !out.contains("seat-new") && !out.contains("seat-done"),
            "{command} --status marked shows the marked row only: {out:?}"
        );
        let out = on_pty(
            &[
                command, "--filter", "mark:", "--filter", "web", "--view", "table",
            ],
            Some(&serve),
            &["/mark: web", "view: table", "seat-old"],
            &[],
            Some(libc::SIGTERM),
            false,
        )
        .out;
        assert!(!out.contains("seat-new"), "{command} --filter: {out:?}");
    }
}

fn board_json_path(serve: &Serve) -> std::path::PathBuf {
    serve.dir.path().join("state/rexboard/board.json")
}

fn board_json_now(serve: &Serve) -> serde_json::Value {
    serde_json::from_slice(&std::fs::read(board_json_path(serve)).unwrap()).unwrap()
}

fn keep_board_json(serve: &Serve, text: &str) {
    let path = board_json_path(serve);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, text).unwrap();
}

#[test]
fn the_next_board_and_popup_open_with_the_view_sort_status_and_filter_left() {
    for command in [&["board"][..], &["board", "--once"]] {
        let serve = needing();
        let first = on_pty(
            command,
            Some(&serve),
            &["seat-old"],
            &[":", "table\r", "o", "a", "f", "p", "/", "seat-new", "\r"],
            Some(libc::SIGTERM),
            false,
        );
        assert!(first.alive, "{command:?}: {:?}", first.out);
        let kept = board_json_now(&serve);
        assert_eq!(kept["view"], "table", "{command:?}: {kept}");
        assert_eq!(
            kept["sort"],
            serde_json::json!({"key": "builtin:a", "descending": true}),
            "{command:?}: {kept}"
        );
        assert_eq!(kept["status"], "permission", "{command:?}: {kept}");
        assert_eq!(kept["filter"], "seat-new", "{command:?}: {kept}");
        assert!(!serve.dir.path().join("state/rexboard/pick.json").exists());

        let next = on_pty(
            command,
            Some(&serve),
            &["view: table", "only permission", "/seat-new", "seat-new"],
            &[],
            Some(libc::SIGTERM),
            false,
        );
        assert!(
            !next.out.contains("seat-old") && !next.out.contains("seat-done"),
            "{command:?}: {:?}",
            next.out
        );
        assert_eq!(board_json_now(&serve), kept, "opening saves nothing");
    }
}

#[test]
fn a_clear_is_saved_and_only_what_changed_is_written() {
    let serve = needing();
    keep_board_json(
        &serve,
        r#"{"view":"table","status":"permission","filter":"seat-new","future":7}"#,
    );
    let ran = on_pty(
        &["board"],
        Some(&serve),
        &["only permission"],
        &["\x1b"],
        Some(libc::SIGTERM),
        false,
    );
    assert!(ran.alive, "{:?}", ran.out);
    assert_eq!(
        board_json_now(&serve),
        serde_json::json!({"view": "table", "future": 7}),
        "esc cleared the status and the filter, and kept the rest"
    );
    let ran = on_pty(
        &["board", "--once"],
        Some(&serve),
        &["view: table"],
        &["f", "p", "f", "f"],
        Some(libc::SIGTERM),
        false,
    );
    assert!(ran.alive, "{:?}", ran.out);
    assert_eq!(
        board_json_now(&serve),
        serde_json::json!({"view": "table", "future": 7}),
        "a status set and cleared again leaves the file as it was"
    );
}

#[test]
fn launch_flags_win_and_are_not_saved_until_the_user_changes_something() {
    let serve = needing();
    keep_board_json(&serve, r#"{"status":"permission"}"#);
    let flags = ["board", "--status", "done", "--view", "harness"];
    let ran = on_pty(
        &flags,
        Some(&serve),
        &["view: harness", "only done"],
        &[],
        Some(libc::SIGTERM),
        false,
    );
    assert!(!ran.out.contains("only permission"), "{:?}", ran.out);
    assert_eq!(
        board_json_now(&serve),
        serde_json::json!({"status": "permission"}),
        "a flag saves nothing"
    );
    let ran = on_pty(
        &flags,
        Some(&serve),
        &["only done"],
        &["o", "a"],
        Some(libc::SIGTERM),
        false,
    );
    assert!(ran.alive, "{:?}", ran.out);
    assert_eq!(
        board_json_now(&serve),
        serde_json::json!({"status": "permission", "sort": {"key": "builtin:a", "descending": true}}),
        "the sort the user changed is saved, not the flags"
    );
}

#[test]
fn the_next_board_and_popup_open_on_the_kept_groups_and_pick_does_not() {
    let serve = needing();
    let first = on_pty(
        &["board"],
        Some(&serve),
        &["seat-old"],
        &[":", "session\r", "+", "f", "+"],
        Some(libc::SIGTERM),
        false,
    );
    assert!(first.alive, "{:?}", first.out);
    let kept = board_json_now(&serve);
    assert_eq!(
        kept["keep"],
        serde_json::json!({"session": ["web@mini"]}),
        "{kept}"
    );
    assert_eq!(kept["only_kept"], true, "{kept}");
    for command in [&["board"][..], &["board", "--once"]] {
        let next = on_pty(
            command,
            Some(&serve),
            &["only 1 session", "seat-old"],
            &[],
            Some(libc::SIGTERM),
            false,
        );
        assert!(next.alive, "{command:?}: {:?}", next.out);
        assert_eq!(board_json_now(&serve), kept, "opening saves nothing");
    }
    let pick = on_pty(
        &["pick"],
        Some(&serve),
        &["seat-old"],
        &["+"],
        Some(libc::SIGTERM),
        false,
    );
    assert!(!pick.out.contains("only 1 session"), "{:?}", pick.out);
    assert_eq!(
        board_json_now(&serve),
        kept,
        "pick never reads or writes board.json"
    );
    assert!(!serve.dir.path().join("state/rexboard/pick.json").exists());
}

#[test]
fn keep_flags_open_the_board_and_pick_narrowed_and_save_nothing() {
    let serve = needing();
    for command in ["board", "pick"] {
        let ran = on_pty(
            &[command, "--keep", "host=nope"],
            Some(&serve),
            &["only 1 host"],
            &[],
            Some(libc::SIGTERM),
            false,
        );
        assert!(ran.alive, "{command}: {:?}", ran.out);
        let ran = on_pty(
            &[command, "--keep", "host=mini"],
            Some(&serve),
            &["only 1 host", "seat-old"],
            &[],
            Some(libc::SIGTERM),
            false,
        );
        assert!(ran.alive, "{command}: {:?}", ran.out);
    }
    assert!(!board_json_path(&serve).exists(), "a flag saves nothing");
    assert!(!serve.dir.path().join("state/rexboard/pick.json").exists());
}

#[test]
fn a_keep_flag_run_leaves_the_saved_kept_groups_alone_and_saves_the_rest() {
    let serve = needing();
    keep_board_json(&serve, r#"{"keep":{"host":["studio"]},"only_kept":true}"#);
    let before = board_json_now(&serve);
    let ran = on_pty(
        &["board", "--keep", "host=mini"],
        Some(&serve),
        &["only 1 host", "seat-old"],
        &["+", "f", "p"],
        Some(libc::SIGTERM),
        false,
    );
    assert!(ran.alive, "{:?}", ran.out);
    let after = board_json_now(&serve);
    assert_eq!(
        after["status"], "permission",
        "the status is saved: {after}"
    );
    assert_eq!(after["keep"], before["keep"], "{after}");
    assert_eq!(after["only_kept"], before["only_kept"], "{after}");
}

#[test]
fn board_and_pick_keep_takes_a_printed_name_too() {
    let serve = needing();
    for command in ["board", "pick"] {
        let ran = on_pty(
            &[
                command,
                "--keep",
                "session=WEB",
                "--keep",
                "status=needs_you",
            ],
            Some(&serve),
            &["only 1 status, 1 session", "seat-old"],
            &[],
            Some(libc::SIGTERM),
            false,
        );
        assert!(ran.alive, "{command}: {:?}", ran.out);
    }
}

/// `ls --json` with these args on `needing()`'s serve, the keys it lists.
fn needing_listed(serve: &Serve, args: &[&str]) -> Vec<String> {
    let out = serve
        .needing_cmd()
        .args(["ls", "--json"])
        .args(args)
        .assert()
        .success()
        .get_output()
        .stdout
        .clone();
    let rows: Vec<serde_json::Value> = serde_json::from_slice(&out).unwrap();
    keys(&rows).into_iter().map(str::to_owned).collect()
}

#[test]
fn keep_ignores_case_and_takes_a_session_with_no_host_and_spaces_round_the_at() {
    let shared = shared_session_serve();
    let list = |args: &[&str]| -> Vec<String> {
        let rows = shared.rows(&[&["--view", "session"], args].concat());
        keys(&rows).into_iter().map(str::to_owned).collect()
    };
    let mini = ["mini/block:api-m1", "mini/block:api-m2"];
    assert_eq!(list(&["--keep", "session=API@MINI"]), mini);
    assert_eq!(list(&["--keep", "session=Api@Mini"]), mini);
    assert_eq!(
        list(&["--keep", "host=MINI"]),
        list(&["--keep", "host=mini"])
    );
    assert_eq!(
        list(&["--keep", "session=api"]),
        [SEAT, mini[0], mini[1]],
        "api is on two hosts, and no @HOST keeps both"
    );
    assert_eq!(
        list(&["--keep", "session=API"]),
        list(&["--keep", "session=api"])
    );
    assert_eq!(list(&["--keep", "session=API @MINI"]), mini);
    assert_eq!(list(&["--keep", "session=api @ mini"]), mini);
    assert_eq!(
        list(&["--keep", "session=api", "--keep", "host=mini"]),
        mini,
        "a session on every host still and-s with another grouping"
    );
    assert_eq!(list(&["--keep", "session=-"]), ["mini/block:none-o"]);

    let serve = needing();
    let web = [
        "mini/block:seat-old",
        "mini/block:seat-new",
        "mini/block:seat-done",
    ];
    let sorted = |mut keys: Vec<String>| {
        keys.sort();
        keys
    };
    let want = sorted(web.map(str::to_owned).to_vec());
    assert_eq!(
        sorted(needing_listed(&serve, &["--keep", "session=web"])),
        want
    );
    assert_eq!(
        sorted(needing_listed(&serve, &["--keep", "session=WEB@mini"])),
        want
    );
    assert_eq!(
        sorted(needing_listed(&serve, &["--keep", "session=web@studio"])),
        Vec::<String>::new(),
        "a host with no such session still keeps nothing"
    );
    serve
        .needing_cmd()
        .args(["ls", "--keep", "session=nope"])
        .assert()
        .success()
        .stderr(predicate::str::contains(
            "no rows in that group (SESSION@HOST)",
        ));
}

#[test]
fn keep_takes_a_status_as_ls_json_names_it_and_as_the_header_does() {
    let serve = needing();
    let json_name = needing_listed(&serve, &["--keep", "status=needs_you"]);
    assert_eq!(
        json_name.len(),
        3,
        "an unseen done row needs you too: {json_name:?}"
    );
    assert_eq!(
        needing_listed(&serve, &["--keep", "status=needs you"]),
        json_name
    );
    assert_eq!(
        needing_listed(&serve, &["--keep", "status=NEEDS_YOU"]),
        json_name
    );
    assert_eq!(
        needing_listed(&serve, &["--keep", "status=Needs You"]),
        json_name
    );
    let rows = serve.needing_rows();
    for row in &rows {
        let kept = json_name.contains(&row["key"].as_str().unwrap().to_owned());
        assert_eq!(kept, row["group"] == "needs_you", "{row}");
    }
    assert_eq!(
        needing_listed(&serve, &["--keep", "status=quiet"]),
        Vec::<String>::new()
    );
}

#[test]
fn ls_keep_lists_only_those_groups_and_a_bad_grouping_is_usage() {
    let serve = shared_session_serve();
    let list = |args: &[&str]| -> Vec<String> {
        let rows = serve.rows(&[&["--view", "session"], args].concat());
        keys(&rows).into_iter().map(str::to_owned).collect()
    };
    assert_eq!(
        list(&["--keep", "session=api@mini"]),
        ["mini/block:api-m1", "mini/block:api-m2"]
    );
    assert_eq!(
        list(&["--keep", "session=api@mini", "--keep", "session=api@local"]),
        [SEAT, "mini/block:api-m1", "mini/block:api-m2"],
        "groups of one grouping are or-ed, in the view's order"
    );
    assert_eq!(
        list(&["--keep", "session=api@local", "--keep", "host=mini"]),
        Vec::<String>::new(),
        "groups of two groupings are and-ed"
    );
    assert_eq!(
        list(&["--keep", "host=mini", "--keep", "session=-"]),
        ["mini/block:none-o"]
    );
    assert_eq!(
        keys(&serve.rows(&["--keep", "host=mini"])).len(),
        3,
        "without --view too, and --json gains no field"
    );
    let flag = |args: &[&str], said: &str| {
        serve
            .cmd()
            .args(["--json", "ls"])
            .args(args)
            .assert()
            .code(2)
            .stderr(
                predicate::str::contains("\"code\":\"USAGE\"").and(predicate::str::contains(said)),
            );
    };
    flag(
        &["--keep", "nope=x"],
        "no grouping named nope; groupings: status, harness, host, session",
    );
    flag(&["--keep", "table=x"], "no grouping named table");
    flag(&["--keep", "session"], "write GROUPING=GROUP");
    flag(&["--keep", "session="], "write GROUPING=GROUP");
    serve
        .cmd()
        .args(["ls", "--direct", "--keep", "host=mini"])
        .assert()
        .code(2);
}

#[test]
fn a_bad_board_json_gives_the_defaults_with_one_message_and_the_next_change_still_saves() {
    let serve = needing();
    keep_board_json(&serve, "{not json");
    let ran = on_pty(
        &["board"],
        Some(&serve),
        &["board.json is not valid JSON", "seat-new"],
        &["f", "p"],
        Some(libc::SIGTERM),
        false,
    );
    assert!(ran.alive, "{:?}", ran.out);
    assert!(
        ran.out.contains("seat-done"),
        "the defaults show every row: {:?}",
        ran.out
    );
    assert_eq!(
        board_json_now(&serve),
        serde_json::json!({"status": "permission"})
    );
    let again = on_pty(
        &["board"],
        Some(&serve),
        &["only permission"],
        &[],
        Some(libc::SIGTERM),
        false,
    );
    assert!(!again.out.contains("board.json is"), "{:?}", again.out);
}

#[test]
fn board_opens_on_a_built_in_view_with_no_serve_to_ask() {
    let ran = on_pty(
        &["board", "--view", "table"],
        None,
        &["view: table"],
        &[],
        Some(libc::SIGTERM),
        false,
    );
    assert!(ran.status.success(), "{:?}: {:?}", ran.status, ran.out);
}

#[test]
fn board_once_and_pick_refuse_a_bad_view_or_status_with_usage_before_the_terminal_check() {
    let serve = needing();
    for command in [&["board"][..], &["board", "--once"], &["pick"]] {
        for (args, said) in [
            (
                ["--view", "nope"],
                "no view named nope; views: status, table, harness, host, session",
            ),
            (
                ["--status", "x"],
                "no status named x; statuses: working, done",
            ),
            (
                ["--keep", "nope=x"],
                "no grouping named nope; groupings: status, harness, host, session",
            ),
        ] {
            serve
                .cmd()
                .arg("--json")
                .args(command)
                .args(args)
                .assert()
                .code(2)
                .stderr(
                    predicate::str::contains("\"code\":\"USAGE\"")
                        .and(predicate::str::contains(said)),
                );
        }
    }
}

/// `board --once` on a pty over `serve`'s rows, with `send` typed once the rows are drawn.
fn once_with(serve: &Serve, args: &[&str], send: &[&str]) -> Ran {
    let mut argv = vec!["board", "--once"];
    argv.extend(args);
    on_pty(
        &argv,
        Some(serve),
        &["seat-old"],
        send,
        Some(libc::SIGTERM),
        false,
    )
}

fn last_jump(serve: &Serve) -> Option<String> {
    let jumps = serve.jumps();
    jumps
        .last()
        .map(|j| j["block_id"].as_str().unwrap().to_owned())
}

#[test]
fn board_once_exits_0_after_each_jump_key_lands() {
    let mark_new = "[[mark]]\nblock = \"seat-new\"\n";
    let jump_digits = |serve: &Serve| {
        let dir = serve.dir.path().join("state/rexboard");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("tui.json"), r#"{"digits": "jump"}"#).unwrap();
    };
    for (what, config, send, want) in [
        ("enter", "", vec!["\r"], "block:seat-old"),
        ("'", mark_new, vec!["'"], "block:seat-new"),
        ("g and a digit", "", vec!["g", "2"], "block:seat-new"),
        ("a digit under jump", "", vec!["2"], "block:seat-new"),
        ("-", "", vec!["-"], "block:seat-new"),
    ] {
        let serve = needing_with(config);
        if what == "a digit under jump" {
            jump_digits(&serve);
        }
        if what == "-" {
            for target in ["mini/block:seat-new", "mini/block:seat-done"] {
                serve
                    .needing_cmd()
                    .args(["jump", target])
                    .assert()
                    .success();
            }
        }
        let before = serve.jumps().len();
        let ran = once_with(&serve, &[], &send);
        assert!(!ran.alive, "{what}: still running: {:?}", ran.out);
        assert_eq!(ran.status.code(), Some(0), "{what}: {:?}", ran.out);
        assert_eq!(serve.jumps().len(), before + 1, "{what}: one jump");
        assert_eq!(last_jump(&serve).as_deref(), Some(want), "{what}");
        assert!(ran.out.contains("jumped to"), "{what}: {:?}", ran.out);
    }
}

/// `board --once` over `serve`'s rows with the app slow to answer: `replies` are what the app
/// does at each ask (the last one repeating), `wait_ms` how long the jump keeps asking.
fn once_slow(
    serve: &Serve,
    replies: &[&str],
    wait_ms: &str,
    expect: &[&str],
    send: &[&str],
) -> Ran {
    let seq = serve.dir.path().join("jump-seq");
    std::fs::write(&seq, replies.join("\n") + "\n").unwrap();
    let mut want = vec!["seat-old"];
    want.extend(expect);
    on_pty_env(
        &["board", "--once"],
        Some(serve),
        &want,
        send,
        Some(libc::SIGTERM),
        false,
        &[
            ("FAKE_REX_JUMP_SEQ", seq.to_str().unwrap()),
            ("FAKE_REX_JUMP_REPLY", replies.last().unwrap()),
            ("REXBOARD_TEST_JUMP_WAIT_MS", wait_ms),
        ],
        &|| {},
    )
}

#[test]
fn board_once_waits_for_a_slow_app_and_exits_0_when_it_answers() {
    let serve = needing();
    let ran = once_slow(
        &serve,
        &[SELECT_TIMEOUT, SELECT_TIMEOUT, r#"{"ok":true}"#],
        "20000",
        &[],
        &["\r"],
    );
    assert!(!ran.alive, "{:?}", ran.out);
    assert_eq!(ran.status.code(), Some(0), "{:?}", ran.out);
    assert!(ran.out.contains("jumped to"), "{:?}", ran.out);
    assert_eq!(
        row(&serve.needing_rows(), "mini/block:seat-old")["seen"],
        true
    );
}

#[test]
fn board_once_and_pick_give_up_a_jump_in_flight_on_q_and_esc_and_nothing_lands_late() {
    for (args, key) in [
        (vec!["board", "--once"], "q"),
        (vec!["board", "--once"], "\x1b"),
        (vec!["pick"], "\x1b"),
    ] {
        let serve = needing();
        let ran = on_pty_env(
            &args,
            Some(&serve),
            &["seat-old"],
            &["\r", key],
            Some(libc::SIGTERM),
            false,
            &[("FAKE_REX_JUMP_SLEEP", "2")],
            &|| {},
        );
        let what = format!("{args:?} {key:?}: {:?}", ran.out);
        assert!(!ran.alive, "{what}");
        assert_eq!(ran.status.code(), Some(1), "{what}");
        std::thread::sleep(std::time::Duration::from_millis(2600));
        assert!(
            !serve.log_lines().iter().any(|line| line == "landed"),
            "the jump was stopped, not left to switch the pane after the popup closed: {what}"
        );
        assert_eq!(
            row(&serve.needing_rows(), "mini/block:seat-old")["seen"],
            false,
            "{what}"
        );
    }
}

#[test]
fn board_once_exits_1_when_esc_stops_the_wait_and_when_the_wait_runs_out() {
    let serve = needing();
    let ran = once_slow(&serve, &[SELECT_TIMEOUT], "20000", &[], &["\r"]);
    assert!(ran.alive, "still waiting: {:?}", ran.out);
    let serve = needing();
    let ran = once_slow(
        &serve,
        &[SELECT_TIMEOUT],
        "20000",
        &[],
        &["\r", "j", "j", "\x1b"],
    );
    assert!(!ran.alive, "{:?}", ran.out);
    assert_eq!(ran.status.code(), Some(1), "{:?}", ran.out);
    assert_eq!(
        row(&serve.needing_rows(), "mini/block:seat-old")["seen"],
        false,
        "a jump given up marks nothing seen"
    );
    let serve = needing();
    let ran = once_slow(&serve, &[SELECT_TIMEOUT], "1000", &[], &["\r"]);
    assert_eq!(ran.status.code(), Some(1), "{:?}", ran.out);
    assert_eq!(
        row(&serve.needing_rows(), "mini/block:seat-old")["seen"],
        false
    );
}

#[test]
fn board_once_exits_1_on_q_and_on_esc_but_esc_first_closes_a_layer() {
    let serve = needing_with(MARK_SEAT_OLD);
    for (what, args, send, alive) in [
        ("q", vec![], vec!["q"], false),
        ("esc", vec![], vec!["\x1b"], false),
        (
            "esc leaves a --status",
            vec!["--status", "marked"],
            vec!["\x1b"],
            false,
        ),
        (
            "esc leaves a --filter",
            vec!["--filter", "web"],
            vec!["\x1b"],
            false,
        ),
        ("esc closes the ? table", vec![], vec!["?", "\x1b"], true),
        ("then leaves", vec![], vec!["?", "\x1b", "\x1b"], false),
        ("esc closes a / prompt", vec![], vec!["/", "\x1b"], true),
        ("esc drops a waiting f", vec![], vec!["f", "\x1b"], true),
    ] {
        let ran = once_with(&serve, &args, &send);
        assert_eq!(ran.alive, alive, "{what}: {:?}", ran.out);
        if !alive {
            assert_eq!(ran.status.code(), Some(1), "{what}: {:?}", ran.out);
        }
    }
    assert!(serve.jumps().is_empty(), "nothing jumped");
}

#[test]
fn board_once_stays_for_answer_close_and_actions() {
    let serve = needing();
    for (what, send) in [
        ("answer", vec!["a"]),
        ("close", vec!["d", "d"]),
        ("actions", vec!["x"]),
        ("back with no previous jump", vec!["-"]),
    ] {
        let ran = once_with(&serve, &[], &send);
        assert!(ran.alive, "{what} left the board: {:?}", ran.out);
    }
    assert!(serve.jumps().is_empty(), "nothing jumped");
}

#[test]
fn board_once_toggles_the_card_and_keeps_it_in_tui_json_not_pick_json() {
    let serve = needing();
    let dir = serve.dir.path().join("state/rexboard");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("tui.json"), r#"{"digits": "jump"}"#).unwrap();
    let ran = once_with(&serve, &[], &["c"]);
    assert!(ran.alive, "{:?}", ran.out);
    let kept: serde_json::Value =
        serde_json::from_slice(&std::fs::read(dir.join("tui.json")).unwrap()).unwrap();
    assert_eq!(kept["card"], "on", "{kept}");
    assert_eq!(kept["digits"], "jump", "what was there stays: {kept}");
    assert!(!dir.join("pick.json").exists());
}

#[test]
fn board_exits_when_its_terminal_hangs_up() {
    let (_, status) = board_under_pty(Some(libc::SIGHUP), true);
    assert!(status.success(), "{status:?}");
}

#[test]
fn board_exits_when_its_terminal_closes_without_a_sighup() {
    let (_, status) = board_under_pty(None, true);
    assert!(status.success(), "{status:?}");
}

/// A mini observer stream whose snapshot holds two blocked panes (the older first) and an
/// unseen done pane, in two tabs of one session.
fn mini_needing(serve: &Serve) {
    let blocked = |id: &str, at: &str| {
        serde_json::json!({ "block_id": id, "label": id.trim_start_matches("block:"),
        "title": "", "process": { "name": "2.1.0" },
        "records": [{ "state": "blocked", "kind": "permission", "app": "claude-code",
                      "msg": "Allow Bash?", "updated_at": at }] })
    };
    let snapshot = serde_json::json!({ "v": 1, "type": "snapshot", "rex_version": "0.0.1-test",
        "sessions": [{ "session_id": "session:web", "label": "web", "windows": [
            { "window_id": "window:web-a", "label": "build", "blocks": [
                blocked("block:seat-old", "2026-01-01T00:00:00Z"),
                blocked("block:seat-new", "2026-01-01T00:05:00Z") ] },
            { "window_id": "window:web-b", "label": "docs", "blocks": [
                { "block_id": "block:seat-done", "label": "seat-done", "title": "", "process": {},
                  "records": [{ "state": "done", "app": "claude-code", "msg": "Docs pass",
                                "updated_at": "2026-01-01T00:10:00Z" }] } ] } ] }] });
    let path = serve.dir.path().join("observer-mini-needing.ndjson");
    std::fs::write(path, format!("{snapshot}\n")).unwrap();
}

/// A serve whose local host is quiet and whose mini needs you three times, once mini's
/// snapshot is in.
fn needing() -> Serve {
    needing_with("")
}

/// `needing()` with this `config.toml`, there before serve starts.
fn needing_with(config: &str) -> Serve {
    let serve = Serve::new();
    if !config.is_empty() {
        serve.config(config);
    }
    std::fs::write(
        serve.dir.path().join("observer-studio-quiet.ndjson"),
        "{\"v\":1,\"type\":\"snapshot\",\"rex_version\":\"0.0.1-test\",\"sessions\":[]}\n",
    )
    .unwrap();
    mini_needing(&serve);
    eventually("mini's rows", || serve.needing_rows().len() == 3);
    serve
}

impl Serve {
    /// A command with the `needing()` observers, outside any pane.
    fn needing_cmd(&self) -> Command {
        let mut cmd = self.cmd();
        cmd.env(
            "FAKE_REX_OBSERVER_studio",
            self.dir.path().join("observer-studio-quiet.ndjson"),
        )
        .env(
            "FAKE_REX_OBSERVER_mini",
            self.dir.path().join("observer-mini-needing.ndjson"),
        )
        .env_remove("REX_BLOCK")
        .env_remove("REX_CLIENT");
        cmd
    }

    fn next(&self, args: &[&str], from: Option<&str>) -> String {
        let mut cmd = self.needing_cmd();
        if let Some(block) = from {
            cmd.env("REX_BLOCK", block);
        }
        let out = cmd
            .args(["--json", "next"])
            .args(args)
            .assert()
            .success()
            .get_output()
            .stdout
            .clone();
        let reply: serde_json::Value = serde_json::from_slice(&out).unwrap();
        reply["key"].as_str().unwrap().to_owned()
    }

    fn needing_rows(&self) -> Vec<serde_json::Value> {
        let out = self
            .needing_cmd()
            .args(["ls", "--json"])
            .assert()
            .success()
            .get_output()
            .stdout
            .clone();
        serde_json::from_slice(&out).unwrap()
    }
}

#[test]
fn jump_builds_remote_select_for_remote_host() {
    let serve = needing();
    let out = serve
        .needing_cmd()
        .args(["jump", "mini/block:seat-new"])
        .assert()
        .success()
        .get_output()
        .stdout
        .clone();
    assert_eq!(
        String::from_utf8(out).unwrap(),
        "jumped to web › build › seat-new on mini\n"
    );
    let jumps = serve.jumps();
    assert_eq!(jumps.len(), 1, "{jumps:?}");
    assert_eq!(
        jumps[0],
        serde_json::json!({ "host": "mini", "session_id": "session:web",
            "window_id": "window:web-a", "block_id": "block:seat-new", "app_client": null,
            "select_ms": 5000 })
    );
}

#[test]
fn jump_ignores_a_pre_cmd_an_old_config_still_has() {
    let serve = needing();
    let log = serve.log.to_str().unwrap().to_owned();
    serve.config(&format!(
        "client = \"main-app\"\n[jump]\npre_cmd = [\"sh\", \"-c\", \"echo pre-cmd >> {log}\"]\n"
    ));
    serve.needing_cmd().args(["jump", "1"]).assert().success();
    assert!(
        !serve.log_lines().iter().any(|l| l == "pre-cmd"),
        "pre_cmd no longer runs"
    );
    assert_eq!(
        serve.jumps()[0]["block_id"],
        "block:seat-old",
        "1 is the first NEEDS YOU row"
    );
    assert_eq!(
        serve.jumps()[0]["app_client"],
        "main-app",
        "the client from config.toml"
    );
}

#[test]
fn jump_marks_seen() {
    let serve = needing();
    let before = serve.needing_rows();
    assert_eq!(row(&before, "mini/block:seat-done")["group"], "needs_you");
    serve
        .needing_cmd()
        .args(["jump", "mini/block:seat-done"])
        .assert()
        .success();
    let after = serve.needing_rows();
    assert_eq!(row(&after, "mini/block:seat-done")["seen"], true);
    assert_eq!(row(&after, "mini/block:seat-done")["group"], "quiet");
    serve
        .needing_cmd()
        .args(["--json", "jump", "mini/block:nope"])
        .assert()
        .code(1)
        .stderr(predicate::str::contains("\"code\":\"NOT_FOUND\""));
}

#[test]
fn jump_back_alternates_between_the_last_two_and_survives_a_restart() {
    let serve = needing();
    let jump = |target: &str| -> String {
        let out = serve
            .needing_cmd()
            .args(["--json", "jump", target])
            .assert()
            .success()
            .get_output()
            .stdout
            .clone();
        let reply: serde_json::Value = serde_json::from_slice(&out).unwrap();
        reply["key"].as_str().unwrap().to_owned()
    };
    serve
        .needing_cmd()
        .args(["--json", "jump", "-"])
        .assert()
        .code(1)
        .stderr(predicate::str::contains("no previous jump yet"));
    let (a, b) = ("mini/block:seat-new", "mini/block:seat-old");
    jump(a);
    jump(b);
    assert_eq!(jump("-"), a);
    assert_eq!(jump("-"), b, "and back again, as cd - does");
    serve.cmd().args(["serve", "--stop"]).assert().success();
    assert_eq!(jump("-"), a, "the last two jumps are kept in state.json");
    let out = serve
        .needing_cmd()
        .args(["jump", "-"])
        .assert()
        .success()
        .get_output()
        .stdout
        .clone();
    assert_eq!(
        String::from_utf8(out).unwrap(),
        "jumped to web › build › seat-old on mini\n"
    );
}

#[test]
fn jump_ambiguous_client_lists_labels() {
    let serve = needing();
    serve
        .needing_cmd()
        .env(
            "FAKE_REX_JUMP_REPLY",
            r#"{"ok":false,"code":"ambiguous_client","labels":["studio-app","spare-app"]}"#,
        )
        .args(["--json", "jump", "1"])
        .assert()
        .code(1)
        .stderr(predicate::str::contains("\"code\":\"AMBIGUOUS_CLIENT\""))
        .stderr(predicate::str::contains("studio-app"))
        .stderr(predicate::str::contains("spare-app"));
    assert_eq!(
        row(&serve.needing_rows(), "mini/block:seat-old")["seen"],
        false,
        "a jump that did not land marks nothing seen"
    );
}

#[test]
fn next_cycles_needs_you_in_order_and_wraps() {
    let serve = needing();
    assert_eq!(
        serve.next(&[], None),
        "mini/block:seat-old",
        "the longest waiting first"
    );
    assert_eq!(
        serve.next(&[], Some("block:seat-old")),
        "mini/block:seat-new"
    );
    assert_eq!(
        serve.next(&[], Some("block:seat-new")),
        "mini/block:seat-done"
    );
    assert_eq!(
        serve.next(&[], Some("block:seat-done")),
        "mini/block:seat-old",
        "all seen: the blocked panes still need you, from the top"
    );
    assert_eq!(
        serve.next(&["--back"], Some("block:seat-old")),
        "mini/block:seat-new"
    );
}

#[test]
fn the_first_answer_after_a_restart_waits_for_the_board_rather_than_calling_it_empty() {
    let serve = needing();
    serve.cmd().args(["serve", "--stop"]).assert().success();
    assert_eq!(
        serve.next(&[], None),
        OLD,
        "the serve this command starts answers from mini's first snapshot, not an empty board"
    );
    serve.cmd().args(["serve", "--stop"]).assert().success();
    serve
        .mark(Some("block:seat-new"), &["set", "a"])
        .success()
        .stdout(predicate::str::contains(format!(r#""key":"{NEW}""#)));
    serve.cmd().args(["serve", "--stop"]).assert().success();
    serve
        .needing_cmd()
        .args(["--json", "seen", NEW])
        .assert()
        .success();
}

/// Every line in a FAKE_REX_ENV_LOG, which must exist and show no caller target.
fn assert_no_rex_targets(env_log: &std::path::Path) {
    let lines = std::fs::read_to_string(env_log).unwrap();
    assert!(!lines.is_empty(), "rex was not called");
    for line in lines.lines() {
        assert_eq!(line, "REX_BLOCK=- REX_SESSION=- REX_CLIENT=-");
    }
}

#[test]
fn next_keeps_the_callers_rex_targets_out_of_rex() {
    let serve = needing();
    let env_log = serve.dir.path().join("rex-env.log");
    let out = serve
        .needing_cmd()
        .env("REX_BLOCK", "block:seat-old")
        .env("REX_SESSION", "session:caller")
        .env("FAKE_REX_ENV_LOG", &env_log)
        .args(["--json", "next"])
        .assert()
        .success()
        .get_output()
        .stdout
        .clone();
    let reply: serde_json::Value = serde_json::from_slice(&out).unwrap();
    assert_eq!(
        reply["key"], "mini/block:seat-new",
        "REX_BLOCK is still the cursor"
    );
    assert_no_rex_targets(&env_log);
}

#[test]
fn next_skips_seen_done() {
    let serve = needing();
    serve
        .needing_cmd()
        .args(["seen", "mini/block:seat-done"])
        .assert()
        .success();
    assert_eq!(
        serve.next(&[], Some("block:seat-new")),
        "mini/block:seat-old"
    );
}

#[test]
fn next_with_nobody_waiting_says_so() {
    let serve = Serve::new();
    let observer = mini_with_done(&serve);
    let cmd = || {
        let mut cmd = serve.cmd();
        cmd.env("FAKE_REX_OBSERVER_mini", &observer)
            .env_remove("REX_BLOCK");
        cmd
    };
    eventually("mini's done row", || {
        let out = cmd().args(["ls", "--json"]).output().unwrap().stdout;
        String::from_utf8_lossy(&out).contains("block:web-done")
    });
    cmd()
        .args(["seen", "mini/block:web-done"])
        .assert()
        .success();
    cmd()
        .arg("next")
        .assert()
        .code(1)
        .stderr("nobody needs you\n");
    cmd()
        .args(["--json", "next"])
        .assert()
        .code(1)
        .stderr(predicate::str::contains("\"code\":\"NOBODY_NEEDS_YOU\""));
}

#[test]
fn next_marked_goes_to_the_marked_rows_in_list_order_and_back_and_wraps() {
    let serve = needing_with("[[mark]]\nblock = \"seat-old\"\n[[mark]]\nblock = \"seat-done\"\n");
    // seat-new is not marked and needs you too, so plain `next` would stop on it.
    assert_eq!(serve.next(&["--marked"], None), "mini/block:seat-old");
    assert_eq!(
        serve.next(&["--marked"], None),
        "mini/block:seat-done",
        "after the last jump"
    );
    assert_eq!(
        serve.next(&["--marked"], None),
        "mini/block:seat-old",
        "wraps"
    );
    assert_eq!(
        serve.next(&["--marked", "--back"], Some("block:seat-old")),
        "mini/block:seat-done",
        "back from the first wraps to the last"
    );
    assert_eq!(
        serve.next(&["--marked"], Some("block:seat-done")),
        "mini/block:seat-old",
        "REX_BLOCK is the cursor, as for next"
    );
    assert_eq!(
        serve.next(&[], Some("block:seat-old")),
        "mini/block:seat-new",
        "plain next is unchanged"
    );
}

/// `needing_with` rules marking seat-old and seat-done, and a favorite on seat-old and seat-new.
fn marked_by_two_sources() -> Serve {
    let serve = needing_with("[[mark]]\nblock = \"seat-old\"\n[[mark]]\nblock = \"seat-done\"\n");
    for pane in ["seat-old", "seat-new"] {
        let reply = ask(
            &serve,
            serde_json::json!({"cmd": "favorite", "host": "mini", "session": "web", "tab": "build", "pane": pane, "on": true}),
        );
        assert_eq!(reply["favorite"], true, "{reply}");
    }
    serve
}

fn ls_keys(serve: &Serve, args: &[&str]) -> Vec<String> {
    let out = serve
        .needing_cmd()
        .args(["ls", "--json"])
        .args(args)
        .assert()
        .success()
        .get_output()
        .stdout
        .clone();
    let rows: Vec<serde_json::Value> = serde_json::from_slice(&out).unwrap();
    rows.iter()
        .map(|row| {
            row["key"]
                .as_str()
                .unwrap()
                .trim_start_matches("mini/block:")
                .to_owned()
        })
        .collect()
}

#[test]
fn ls_marked_takes_a_source_and_the_mark_filter_keeps_the_same_rows() {
    let serve = marked_by_two_sources();
    let want = |source: &str, keys: &[&str]| {
        assert_eq!(
            ls_keys(&serve, &["--marked", source]),
            keys,
            "--marked {source}"
        );
        assert_eq!(
            ls_keys(&serve, &["--filter", &format!("mark:{source}")]),
            keys,
            "--filter mark:{source}"
        );
    };
    want("favorite", &["seat-old", "seat-new"]);
    want("config", &["seat-old", "seat-done"]);
    want("Favorite", &["seat-old", "seat-new"]);
    want("nope", &[]);
    let every = ["seat-old", "seat-new", "seat-done"];
    for bare in [
        &["--marked"][..],
        &["--marked", "any"],
        &["--filter", "mark:"],
    ] {
        assert_eq!(ls_keys(&serve, bare), every, "{bare:?}");
    }
    assert_eq!(
        ls_keys(&serve, &["--marked", "config", "--filter", "mark:favorite"]),
        ["seat-old"],
        "they narrow each other"
    );
    assert_eq!(ls_keys(&serve, &[]).len(), 3);
    serve
        .needing_cmd()
        .args(["ls", "--filter", "mark:nope"])
        .assert()
        .success()
        .stderr(predicate::str::contains("note:").not());
}

#[test]
fn next_marked_takes_a_source_and_walks_only_the_rows_it_marked() {
    let serve = marked_by_two_sources();
    assert_eq!(
        serve.next(&["--marked", "favorite"], None),
        "mini/block:seat-old"
    );
    assert_eq!(
        serve.next(&["--marked", "favorite"], None),
        "mini/block:seat-new",
        "seat-done is not a favorite"
    );
    assert_eq!(
        serve.next(&["--marked", "favorite"], None),
        "mini/block:seat-old"
    );
    assert_eq!(
        serve.next(&["--marked", "config"], Some("block:seat-old")),
        "mini/block:seat-done"
    );
    assert_eq!(
        serve.next(&["--marked"], Some("block:seat-old")),
        "mini/block:seat-new",
        "bare is every marked row, in board order"
    );
    serve
        .needing_cmd()
        .args(["next", "--marked", "nope"])
        .assert()
        .code(1)
        .stderr("no row marked by nope · see rexboard ls --marked\n");
    serve
        .needing_cmd()
        .args(["--json", "next", "--marked", "nope"])
        .assert()
        .code(1)
        .stderr(predicate::str::contains("\"code\":\"NO_MARKED_ROW\""));
}

#[test]
fn next_marked_with_no_marked_row_says_so_and_exits_1() {
    let serve = needing();
    serve
        .needing_cmd()
        .args(["next", "--marked"])
        .assert()
        .code(1)
        .stderr("no marked row · * marks one, or see [[mark]] in config.toml\n");
    serve
        .needing_cmd()
        .args(["next", "--marked="])
        .assert()
        .code(1)
        .stderr("no marked row · * marks one, or see [[mark]] in config.toml\n");
    serve
        .needing_cmd()
        .args(["--json", "next", "--marked"])
        .assert()
        .code(1)
        .stderr(predicate::str::contains("\"code\":\"NO_MARKED_ROW\""));
    assert!(serve.jumps().is_empty(), "no jump ran");
}

#[test]
fn config_excludes_hosts_and_rejects_unknown_keys() {
    let serve = Serve::new();
    serve.config("[hosts]\nexclude = [\"mini\"]\n");
    let rows = serve.rows(&[]);
    assert!(rows.iter().all(|r| r["host"] == "local"), "{rows:?}");
    serve
        .cmd()
        .args(["ls", "--host", "mini"])
        .assert()
        .code(2)
        .stderr(predicate::str::contains("no host named mini"));
    serve.config("colour = \"red\"\n");
    serve
        .cmd()
        .args(["--json", "ls", "--direct"])
        .assert()
        .code(1)
        .stderr(predicate::str::contains("\"code\":\"CONFIG\""))
        .stderr(predicate::str::contains("colour"));
}

const BAD_CONFIG: &str = "[hosts]\nexclude = []\n[[mark]\nblock = \"x\"\n";

#[test]
fn a_bad_config_keeps_the_remote_hosts_and_warns_until_the_file_reads_again() {
    let serve = Serve::new();
    serve.config(BAD_CONFIG);
    local_seat(|| serve.rows(&[]));
    let rows = serve.rows(&[]);
    assert!(
        rows.iter().any(|r| r["host"] == "mini"),
        "remote rows kept: {rows:?}"
    );
    let out = serve.cmd().args(["ls", "--json"]).assert().success();
    let said = String::from_utf8_lossy(&out.get_output().stderr).into_owned();
    assert_eq!(said.matches("warning: ").count(), 1, "one warning: {said}");
    assert!(said.ends_with("; serve is using defaults\n"), "{said}");
    assert!(
        said.contains("config.toml: line 3: unclosed array table"),
        "{said}"
    );
    let text = serve.cmd().arg("ls").assert().success();
    assert!(
        String::from_utf8_lossy(&text.get_output().stderr).contains("config.toml"),
        "the text path warns too"
    );
    let log = serve_log(&serve);
    assert!(log.contains("serve is using defaults"), "{log}");
    assert!(!log.contains("watching this host only"), "{log}");
    serve
        .cmd()
        .args(["--json", "ls", "--direct"])
        .assert()
        .code(1)
        .stderr(predicate::str::contains("\"code\":\"CONFIG\""));
    serve
        .cmd()
        .args(["--json", "ext", "ls"])
        .assert()
        .code(1)
        .stderr(predicate::str::contains("\"code\":\"CONFIG\""));
    serve.config("[hosts]\nexclude = []\n");
    serve.cmd().args(["serve", "--stop"]).assert().success();
    local_seat(|| serve.rows(&[]));
    serve
        .cmd()
        .args(["ls", "--json"])
        .assert()
        .success()
        .stderr(predicate::str::contains("config.toml").not());
}

#[test]
fn a_serve_that_has_read_its_config_keeps_the_excluded_hosts_through_a_bad_edit() {
    let serve = Serve::new();
    serve.config("[hosts]\nexclude = [\"mini\"]\n");
    let ls = || {
        serve
            .cmd()
            .env("REXBOARD_TEST_RESCAN_SECS", "1")
            .args(["ls", "--json"])
            .output()
            .unwrap()
    };
    local_seat(|| {
        serde_json::from_slice::<Vec<serde_json::Value>>(&ls().stdout).unwrap_or_default()
    });
    serve.config(BAD_CONFIG);
    eventually("the warning", || {
        String::from_utf8_lossy(&ls().stderr).contains("config.toml")
    });
    let out = ls();
    let said = String::from_utf8_lossy(&out.stderr).into_owned();
    assert!(
        said.ends_with("; serve keeps its last good settings\n"),
        "{said}"
    );
    let rows: Vec<serde_json::Value> = serde_json::from_slice(&out.stdout).unwrap();
    assert!(
        rows.iter().all(|r| r["host"] == "local"),
        "still excluded: {rows:?}"
    );
    serve.config("[hosts]\nexclude = [\"mini\"]\n");
    eventually("the warning goes", || {
        !String::from_utf8_lossy(&ls().stderr).contains("config.toml")
    });
}

/// One request to the running serve, as the board sends it.
fn ask(serve: &Serve, request: serde_json::Value) -> serde_json::Value {
    use std::io::{BufRead, Write};
    let mut stream = std::os::unix::net::UnixStream::connect(serve.socket()).unwrap();
    stream
        .set_read_timeout(Some(std::time::Duration::from_secs(10)))
        .unwrap();
    writeln!(stream, "{request}").unwrap();
    let mut line = String::new();
    std::io::BufReader::new(stream)
        .read_line(&mut line)
        .unwrap();
    serde_json::from_str(&line).unwrap()
}

fn favorite(serve: &Serve, host: &str, session: &str, pane: &str, on: bool) -> serde_json::Value {
    ask(
        serve,
        serde_json::json!({"cmd": "favorite", "host": host, "session": session, "tab": "main", "pane": pane, "on": on}),
    )
}

fn favorites_file(serve: &Serve) -> serde_json::Value {
    serde_json::from_str(&std::fs::read_to_string(serve.file("favorites.json")).unwrap()).unwrap()
}

#[test]
fn a_favorite_marks_the_pane_by_its_labels_after_the_rules_and_survives_a_restart() {
    let serve = Serve::new();
    serve.config("[[mark]]\nblock = \"seat-a\"\n");
    local_seat(|| serve.rows(&[]));
    let by = |serve: &Serve| row(&serve.rows(&[]), SEAT)["marked_by"].clone();
    assert_eq!(by(&serve), serde_json::json!(["config"]));
    let reply = favorite(&serve, "local", "api", "seat-a", true);
    assert_eq!(reply["favorite"], true, "{reply}");
    assert_eq!(reply["still"], serde_json::json!(["config"]));
    assert_eq!(
        by(&serve),
        serde_json::json!(["config", "favorite"]),
        "config first, favorite last"
    );
    assert_eq!(serve.rows(&["--marked"]).len(), 1);
    let file = favorites_file(&serve);
    assert_eq!(
        file["favorites"][0]["session"], "api",
        "labels, not a block id: {file}"
    );
    assert!(!file.to_string().contains("block:"), "{file}");
    serve.cmd().args(["serve", "--stop"]).assert().success();
    local_seat(|| serve.rows(&[]));
    assert_eq!(
        by(&serve),
        serde_json::json!(["config", "favorite"]),
        "kept across a restart"
    );
    serve.config("");
    serve.cmd().args(["serve", "--stop"]).assert().success();
    local_seat(|| serve.rows(&[]));
    assert_eq!(by(&serve), serde_json::json!(["favorite"]));
    let reply = favorite(&serve, "local", "api", "seat-a", false);
    assert_eq!(
        (reply["favorite"].clone(), reply["still"].clone()),
        (false.into(), serde_json::json!([]))
    );
    let rows = serve.rows(&[]);
    assert_eq!(row(&rows, SEAT)["marked"], false);
    assert!(serve.rows(&["--marked"]).is_empty());
}

#[test]
fn a_favorite_asked_as_serve_starts_waits_for_the_board_that_can_refuse_it() {
    use std::io::{BufRead, Write};
    let serve = Serve::new();
    let snapshot = std::fs::read_to_string(mini_with_done(&serve)).unwrap();
    // mini says nothing until this test writes to the pipe, so serve is still starting.
    let pipe = serve.dir.path().join("mini.pipe");
    let made = std::process::Command::new("mkfifo").arg(&pipe).status();
    assert!(made.unwrap().success());
    serve
        .cmd()
        .env("FAKE_REX_OBSERVER_mini", &pipe)
        .env("REXBOARD_TEST_READY_WITHIN_SECS", "600")
        .arg("serve")
        .assert()
        .success();
    let mut stream = std::os::unix::net::UnixStream::connect(serve.socket()).unwrap();
    let request = serde_json::json!({ "cmd": "favorite", "host": "mini", "session": "web",
        "tab": "main", "pane": "shell", "on": true });
    writeln!(stream, "{request}").unwrap();
    let mut reader = std::io::BufReader::new(&stream);
    let mut reply = String::new();
    stream
        .set_read_timeout(Some(std::time::Duration::from_secs(1)))
        .unwrap();
    assert!(
        reader.read_line(&mut reply).is_err(),
        "answered before mini reported: {reply}"
    );
    stream
        .set_read_timeout(Some(std::time::Duration::from_secs(30)))
        .unwrap();
    std::fs::write(&pipe, snapshot).unwrap();
    reader.read_line(&mut reply).unwrap();
    let reply: serde_json::Value = serde_json::from_str(&reply).unwrap();
    assert_eq!(reply["error"]["code"], "USAGE", "{reply}");
    assert!(!serve.file("favorites.json").exists());
}

#[test]
fn a_pane_with_no_label_cannot_be_a_favorite() {
    let serve = Serve::new();
    local_seat(|| serve.rows(&[]));
    let reply = favorite(&serve, "local", "api", "", true);
    assert_eq!(reply["error"]["code"], "USAGE", "{reply}");
    assert!(
        reply["error"]["message"]
            .as_str()
            .unwrap()
            .contains("label it in Rex")
    );
    assert!(!serve.file("favorites.json").exists());
}

#[test]
fn boards_favoriting_at_once_each_keep_their_change() {
    let serve = Serve::new();
    both_seats(|| serve.rows(&[]));
    std::thread::scope(|scope| {
        for (host, session, pane) in [("local", "api", "seat-a"), ("mini", "web", "seat-b")] {
            let serve = &serve;
            scope.spawn(move || {
                for _ in 0..10 {
                    favorite(serve, host, session, pane, false);
                    let reply = favorite(serve, host, session, pane, true);
                    assert_eq!(reply["favorite"], true, "{reply}");
                }
            });
        }
    });
    assert_eq!(
        favorites_file(&serve)["favorites"]
            .as_array()
            .unwrap()
            .len(),
        2
    );
    let rows = serve.rows(&["--marked"]);
    assert_eq!(rows.len(), 2, "{rows:?}");
}

#[test]
fn a_favorites_file_that_cannot_be_read_means_none_one_line_in_the_log_and_is_left_alone() {
    let serve = Serve::new();
    std::fs::create_dir_all(serve.file("favorites.json").parent().unwrap()).unwrap();
    std::fs::write(serve.file("favorites.json"), "{ not json").unwrap();
    local_seat(|| serve.rows(&[]));
    assert!(serve.rows(&["--marked"]).is_empty());
    let reply = favorite(&serve, "local", "api", "seat-a", true);
    assert_eq!(reply["error"]["code"], "ERROR", "{reply}");
    assert!(
        reply["error"]["message"]
            .as_str()
            .unwrap()
            .contains("move it aside"),
        "{reply}"
    );
    assert_eq!(
        std::fs::read_to_string(serve.file("favorites.json")).unwrap(),
        "{ not json"
    );
    let log = serve_log(&serve);
    assert_eq!(
        log.matches("favorites:").count(),
        2,
        "one at the read, one for the refused save: {log}"
    );
    assert_eq!(
        log.matches("no favorites until it reads again").count(),
        1,
        "{log}"
    );
    std::fs::write(serve.file("favorites.json"), r#"{"favorites": []}"#).unwrap();
    assert_eq!(
        favorite(&serve, "local", "api", "seat-a", true)["favorite"],
        true
    );
}

const MARKS: &str = "[[mark]]\nsession = \"web\"\nblock = \"seat-?\"\n\n\
                     [[mark]]\nhost = \"local\"\nblock = \"seat-a\"\n\n\
                     [[mark]]\nsesion = \"x\"\n";

fn marked_blocks(rows: &[serde_json::Value]) -> Vec<&str> {
    let mut blocks: Vec<&str> = rows
        .iter()
        .filter(|row| row["marked"] == true)
        .map(|row| row["block_id"].as_str().unwrap())
        .collect();
    blocks.sort_unstable();
    blocks
}

#[test]
fn serve_marks_rows_by_config_rules_and_ls_marked_lists_only_those() {
    let serve = Serve::new();
    serve.config(MARKS);
    let rows = serve.rows(&["--all"]);
    assert_eq!(
        marked_blocks(&rows),
        ["block:api-seat-a", "block:web-seat-b"]
    );
    for row in &rows {
        let by = if row["marked"] == true {
            serde_json::json!(["config"])
        } else {
            serde_json::json!([])
        };
        assert_eq!(row["marked_by"], by, "{}", row["key"]);
    }
    assert_eq!(serve.rows(&["--all", "--marked"]).len(), 2);
    serve
        .cmd()
        .args(["ls", "--marked"])
        .assert()
        .success()
        .stdout(predicate::str::contains("seat-b").and(predicate::str::contains("codex").not()));
    for status in ["marked", "*"] {
        let keys = |args: &[&str]| -> Vec<String> {
            serve
                .rows(args)
                .iter()
                .map(|row| row["key"].as_str().unwrap().to_owned())
                .collect()
        };
        assert_eq!(
            keys(&["--all", "--status", status]),
            keys(&["--all", "--marked"]),
            "--status {status} keeps the rows --marked keeps"
        );
    }
    let log = std::fs::read_to_string(serve.file("serve.log")).unwrap();
    assert_eq!(
        log.matches("[[mark]] #3: skipped, unknown key \"sesion\"")
            .count(),
        1,
        "{log}"
    );
}

#[test]
fn ls_direct_marks_by_config_and_with_no_rules_marks_nothing() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(dir.path().join("rexboard")).unwrap();
    let ls = || {
        let mut cmd = ls();
        cmd.env("XDG_CONFIG_HOME", dir.path());
        cmd
    };
    let rows = ls_json(ls().arg("--all"));
    assert!(marked_blocks(&rows).is_empty());
    assert!(
        rows.iter()
            .all(|r| r["marked"] == false && r["marked_by"] == serde_json::json!([]))
    );
    std::fs::write(dir.path().join("rexboard/config.toml"), MARKS).unwrap();
    let out = ls().args(["--all", "--json"]).assert().success();
    let said = String::from_utf8_lossy(&out.get_output().stderr).into_owned();
    assert!(said.contains("[[mark]] #3: skipped, unknown key"), "{said}");
    let rows: Vec<serde_json::Value> = serde_json::from_slice(&out.get_output().stdout).unwrap();
    assert_eq!(
        marked_blocks(&rows),
        [
            "block:api-seat-a",
            "block:web-codex-seat",
            "block:web-rig-review",
            "block:web-seat-b"
        ]
    );
    let only = ls_json(ls().args(["--all", "--marked"]));
    assert_eq!(only.len(), 4);
}

#[test]
fn jump_gives_up_after_its_patience_and_says_what_is_known() {
    let serve = needing();
    let reply = SELECT_TIMEOUT;
    serve
        .needing_cmd()
        .env("FAKE_REX_JUMP_REPLY", reply)
        .env("REXBOARD_TEST_JUMP_WAIT_MS", "1000")
        .args(["jump", "1"])
        .assert()
        .code(1)
        .stderr(
            "error: the Rex app on studio did not answer through mini within 1s; it may still \
             switch to the pane. A locked screen or a stalled connection to that host can cause \
             this.\nnext: rexboard jump mini/block:seat-old\n",
        );
    let jumps = serve.jumps();
    assert!(jumps.len() > 1, "it asked again: {jumps:?}");
    assert!(
        jumps
            .iter()
            .all(|jump| jump["select_ms"].as_u64() <= Some(1000)),
        "no ask outlasts the patience that is left: {jumps:?}"
    );
    assert_eq!(
        row(&serve.needing_rows(), "mini/block:seat-old")["seen"],
        false,
        "a jump that did not land marks nothing seen"
    );
    let out = serve
        .needing_cmd()
        .env("FAKE_REX_JUMP_REPLY", reply)
        .env("REXBOARD_TEST_JUMP_WAIT_MS", "1000")
        .args(["--json", "jump", "1"])
        .assert()
        .code(1)
        .get_output()
        .stderr
        .clone();
    let error: serde_json::Value = serde_json::from_slice(&out).unwrap();
    assert_eq!(error["error"]["code"], "REX");
    assert!(
        error["error"]["detail"]
            .as_str()
            .unwrap()
            .contains("code=timeout"),
        "--json keeps Rex's words: {error}"
    );
    assert_eq!(error["error"]["next_steps"][1], "rex client ls");
}

/// What Rex says when the app does not answer a `session.select` in time.
const SELECT_TIMEOUT: &str = r#"{"ok":false,"step":"session.select","error":"stream response \"control-2\" failed: \"studio\" did not answer within 5s (status=504 code=timeout)"}"#;

#[test]
fn jump_asks_again_when_the_app_times_out_and_lands_when_it_answers() {
    let serve = needing();
    let seq = serve.dir.path().join("jump-seq");
    std::fs::write(&seq, format!("{SELECT_TIMEOUT}\n{SELECT_TIMEOUT}\n")).unwrap();
    serve
        .needing_cmd()
        .env("FAKE_REX_JUMP_SEQ", &seq)
        .args(["jump", "1"])
        .assert()
        .success()
        .stdout(predicate::str::starts_with("jumped to "));
    assert_eq!(
        row(&serve.needing_rows(), "mini/block:seat-old")["seen"],
        true,
        "a late success is a landed jump"
    );
}

#[test]
fn jump_does_not_ask_again_when_the_failure_is_not_a_timeout() {
    let serve = needing();
    let seq = serve.dir.path().join("jump-seq");
    let no_app = r#"{"ok":false,"code":"no_app"}"#;
    std::fs::write(&seq, format!("{no_app}\n{no_app}\n")).unwrap();
    serve
        .needing_cmd()
        .env("FAKE_REX_JUMP_SEQ", &seq)
        .args(["jump", "1"])
        .assert()
        .code(1);
    assert_eq!(
        std::fs::read_to_string(&seq).unwrap().lines().count(),
        1,
        "one ask, and the second reply was never asked for"
    );
}

/// Tells serve what the resident board with this pid shows: the key of each row from number 1.
fn publish(serve: &Serve, owner: u32, keys: &[&str]) {
    let reply = ask(
        serve,
        serde_json::json!({ "cmd": "numbers", "owner": owner, "keys": keys }),
    );
    assert_eq!(reply["ok"], true, "{reply}");
}

fn unpublish(serve: &Serve, owner: u32) {
    ask(
        serve,
        serde_json::json!({ "cmd": "numbers", "owner": owner, "keys": null }),
    );
}

const OLD: &str = "mini/block:seat-old";
const NEW: &str = "mini/block:seat-new";

/// A pid that is not running: a child that has exited.
fn dead_pid() -> u32 {
    let mut child = std::process::Command::new("true").spawn().unwrap();
    let pid = child.id();
    child.wait().unwrap();
    pid
}

fn seen(serve: &Serve, key: &str) -> bool {
    row(&serve.needing_rows(), key)["seen"] == true
}

#[test]
fn jump_shown_goes_to_the_row_the_board_published_as_that_number() {
    let serve = needing();
    publish(&serve, std::process::id(), &[OLD, NEW]);
    serve
        .needing_cmd()
        .args(["jump", "--shown", "2"])
        .assert()
        .success()
        .stdout(predicate::str::starts_with("jumped to "));
    assert_eq!(last_jump(&serve).as_deref(), Some("block:seat-new"));
    assert!(seen(&serve, NEW), "as jump KEY marks it seen");
    assert!(!seen(&serve, OLD));
    serve
        .needing_cmd()
        .args(["--json", "jump", "--shown", "1"])
        .assert()
        .success()
        .stdout(format!("{{\"ok\":true,\"key\":\"{OLD}\"}}\n"));
}

#[test]
fn jump_shown_with_no_board_showing_numbers_says_so_and_starts_nothing() {
    let quiet = Serve::new();
    quiet
        .cmd()
        .args(["jump", "--shown", "1"])
        .assert()
        .code(1)
        .stderr("no board is showing numbers · open rexboard board\n");
    assert!(
        !quiet.socket().exists(),
        "with no serve running there is nothing to ask, and it starts none"
    );
    let serve = needing();
    let out = serve
        .needing_cmd()
        .args(["--json", "jump", "--shown", "1"])
        .assert()
        .code(1)
        .get_output()
        .stderr
        .clone();
    let error: serde_json::Value = serde_json::from_slice(&out).unwrap();
    assert_eq!(error["error"]["code"], "NO_BOARD_NUMBERS");
    assert_eq!(error["error"]["next_steps"][0], "rexboard board");
    publish(&serve, dead_pid(), &[OLD]);
    serve
        .needing_cmd()
        .args(["jump", "--shown", "1"])
        .assert()
        .code(1)
        .stderr("no board is showing numbers · open rexboard board\n");
}

#[test]
fn jump_shown_against_an_older_serve_says_so_instead_of_a_bad_request() {
    let serve = Serve::new();
    // A serve from before `shown` answers it as it answers any request it does not know.
    let state = serve.dir.path().join("oldstate");
    std::fs::create_dir_all(state.join("rexboard")).unwrap();
    let listener =
        std::os::unix::net::UnixListener::bind(state.join("rexboard/serve.sock")).unwrap();
    let old = std::thread::spawn(move || {
        use std::io::{BufRead, Write};
        let (mut stream, _) = listener.accept().unwrap();
        let mut line = String::new();
        std::io::BufReader::new(stream.try_clone().unwrap())
            .read_line(&mut line)
            .unwrap();
        writeln!(
            stream,
            r#"{{"v":1,"error":{{"code":"USAGE","message":"bad request: unknown variant `shown`"}}}}"#
        )
        .unwrap();
    });
    let out = serve
        .cmd()
        .env("XDG_STATE_HOME", &state)
        .args(["jump", "--shown", "1"])
        .assert()
        .code(1)
        .get_output()
        .stderr
        .clone();
    old.join().unwrap();
    assert_eq!(
        String::from_utf8(out).unwrap(),
        "error: serve is older than this rexboard and has no board numbers · rexboard board restarts it\nnext: rexboard board\n"
    );
}

#[test]
fn jump_shown_names_the_numbers_there_are_when_there_is_no_such_row() {
    let serve = needing();
    publish(&serve, std::process::id(), &[OLD, NEW]);
    for n in ["3", "0"] {
        serve
            .needing_cmd()
            .args(["jump", "--shown", n])
            .assert()
            .code(1)
            .stderr(format!(
                "error: no row {n} · rows 1-2 on the board\nnext: look at the board's # column\n"
            ));
    }
    assert!(serve.jumps().is_empty());
}

#[test]
fn the_board_drawn_last_is_the_one_jump_shown_follows_and_only_its_own_exit_clears_it() {
    let serve = needing();
    // Two running processes stand for two boards.
    let (first, second) = (std::process::id(), std::os::unix::process::parent_id());
    publish(&serve, first, &[OLD]);
    publish(&serve, second, &[NEW]);
    let shown = || {
        serve
            .needing_cmd()
            .args(["--json", "jump", "--shown", "1"])
            .assert()
            .success()
            .get_output()
            .stdout
            .clone()
    };
    assert!(String::from_utf8(shown()).unwrap().contains(NEW));
    unpublish(&serve, first);
    assert!(
        String::from_utf8(shown()).unwrap().contains(NEW),
        "the first board's exit does not clear the second's numbers"
    );
    unpublish(&serve, second);
    serve
        .needing_cmd()
        .args(["jump", "--shown", "1"])
        .assert()
        .code(1)
        .stderr("no board is showing numbers · open rexboard board\n");
}

#[test]
fn two_boards_each_keep_their_numbers_and_the_one_that_remains_is_followed_when_the_other_exits() {
    let serve = needing();
    let (older, newer) = (std::process::id(), std::os::unix::process::parent_id());
    publish(&serve, older, &[OLD]);
    publish(&serve, newer, &[NEW]);
    let shown = || {
        let out = serve
            .needing_cmd()
            .args(["--json", "jump", "--shown", "1"])
            .output()
            .unwrap();
        String::from_utf8(out.stdout).unwrap()
    };
    assert!(shown().contains(NEW), "the board drawn last is followed");
    unpublish(&serve, newer);
    assert!(
        shown().contains(OLD),
        "the older board never resent, and its numbers are still there"
    );
    publish(&serve, newer, &[NEW]);
    publish(&serve, older, &[OLD]);
    assert!(
        shown().contains(OLD),
        "drawn last, the older board is followed"
    );
}

#[test]
fn partial_jumps_unless_a_longer_number_could_follow() {
    let serve = needing();
    let keys = |n: usize| -> Vec<String> {
        std::iter::once(OLD.to_owned())
            .chain((1..n).map(|i| format!("mini/block:gone-{i}")))
            .collect()
    };
    let publish_n = |n: usize| {
        let keys = keys(n);
        publish(
            &serve,
            std::process::id(),
            &keys.iter().map(String::as_str).collect::<Vec<_>>(),
        );
    };
    // 9 rows: 1 starts no longer number, so it jumps.
    publish_n(9);
    serve
        .needing_cmd()
        .args(["jump", "--shown", "1", "--partial"])
        .assert()
        .success();
    assert_eq!(serve.jumps().len(), 1);
    // 10 rows: 1 could be 10. Exit 3, no jump, nothing printed.
    publish_n(10);
    serve
        .needing_cmd()
        .args(["jump", "--shown", "1", "--partial"])
        .assert()
        .code(3)
        .stdout("")
        .stderr("");
    serve
        .needing_cmd()
        .args(["--json", "jump", "--shown", "1", "--partial"])
        .assert()
        .code(3)
        .stdout("{\"more\":true}\n")
        .stderr("");
    assert_eq!(serve.jumps().len(), 1, "exit 3 jumped nowhere");
    // 10 rows: 2 starts no longer number (20 is not shown). Without --partial, 1 jumps at once.
    serve
        .needing_cmd()
        .args(["jump", "--shown", "1"])
        .assert()
        .success();
    assert_eq!(serve.jumps().len(), 2);
    // A number that is not shown is NOT_FOUND whatever --partial says.
    serve
        .needing_cmd()
        .args(["jump", "--shown", "11", "--partial"])
        .assert()
        .code(1);
}

#[test]
fn partial_with_the_most_rows_the_board_numbers_says_more_only_where_a_longer_number_exists() {
    let serve = needing();
    // The board numbers 99 rows at most, so with 99 shown 10 has no 100 to grow into.
    let keys: Vec<String> = (1..=99)
        .map(|n| match n {
            9 => NEW.to_owned(),
            10 => OLD.to_owned(),
            _ => format!("mini/block:gone-{n}"),
        })
        .collect();
    let refs: Vec<&str> = keys.iter().map(String::as_str).collect();
    publish(&serve, std::process::id(), &refs);
    serve
        .needing_cmd()
        .args(["jump", "--shown", "9", "--partial"])
        .assert()
        .code(3);
    serve
        .needing_cmd()
        .args(["jump", "--shown", "10", "--partial"])
        .assert()
        .success();
    assert_eq!(last_jump(&serve).as_deref(), Some("block:seat-old"));
}

#[test]
fn jump_shown_reads_serves_state_and_scans_nothing_before_the_jump() {
    let serve = needing();
    publish(&serve, std::process::id(), &[OLD]);
    let before = serve.log_lines().len();
    serve
        .needing_cmd()
        .args(["jump", "--shown", "1"])
        .assert()
        .success();
    let calls: Vec<String> = serve.log_lines().split_off(before);
    assert_eq!(
        calls.len(),
        1,
        "only the jump itself reached rex: {calls:?}"
    );
    assert!(
        calls[0].contains(r#""block_id":"block:seat-old""#),
        "{calls:?}"
    );
}

/// `jump --shown N` while `board ARGS` is on a pty, once it has drawn: its stdout, and its exit
/// code (when `wait` is set, until the numbers show).
fn shown_during(serve: &Serve, args: &[&str], on_screen: &str, wait: bool) -> (String, i32) {
    let result = std::cell::RefCell::new((String::new(), 0));
    let ask = || {
        let out = serve
            .needing_cmd()
            .args(["--json", "jump", "--shown", "1"])
            .output()
            .unwrap();
        (
            String::from_utf8(out.stdout).unwrap(),
            out.status.code().unwrap(),
        )
    };
    let during = || {
        if wait {
            eventually("the board's numbers", || ask().1 == 0);
        } else {
            std::thread::sleep(std::time::Duration::from_millis(1500));
        }
        *result.borrow_mut() = ask();
    };
    let ran = on_pty_env(
        args,
        Some(serve),
        &[on_screen],
        &[],
        Some(libc::SIGTERM),
        false,
        &[],
        &during,
    );
    assert!(!ran.out.is_empty());
    result.into_inner()
}

#[test]
fn the_resident_board_publishes_what_it_shows_and_clears_it_when_it_exits() {
    let serve = needing();
    let (out, code) = shown_during(&serve, &["board"], "seat-old", true);
    assert_eq!(code, 0, "{out}");
    assert!(out.contains(r#""ok":true"#), "{out}");
    let said: serde_json::Value = serde_json::from_str(&out).unwrap();
    assert!(
        said["key"]
            .as_str()
            .unwrap()
            .starts_with("mini/block:seat-"),
        "{out}"
    );
    serve
        .needing_cmd()
        .args(["jump", "--shown", "1"])
        .assert()
        .code(1)
        .stderr("no board is showing numbers · open rexboard board\n");
}

#[test]
fn the_numbers_a_board_publishes_follow_its_view() {
    let serve = needing();
    let (out, code) = shown_during(
        &serve,
        &["board", "--filter", "seat-done"],
        "seat-done",
        true,
    );
    assert_eq!(code, 0, "{out}");
    assert!(
        out.contains("mini/block:seat-done"),
        "the filtered row is 1: {out}"
    );
}

#[test]
fn board_once_and_pick_publish_nothing() {
    let serve = needing();
    for args in [vec!["board", "--once"], vec!["pick"]] {
        let (out, code) = shown_during(&serve, &args, "seat-old", false);
        assert_eq!(code, 1, "{args:?}: {out}");
        assert!(out.is_empty(), "{args:?}: {out}");
    }
}

#[test]
fn jump_without_a_usable_app_says_which_case() {
    let serve = needing();
    let fail = |reply: &str| {
        let out = serve
            .needing_cmd()
            .env("FAKE_REX_JUMP_REPLY", reply)
            .args(["--json", "jump", "1"])
            .assert()
            .code(1)
            .get_output()
            .stderr
            .clone();
        serde_json::from_slice::<serde_json::Value>(&out).unwrap()["error"].clone()
    };
    let none = fail(r#"{"ok":false,"code":"no_app"}"#);
    assert_eq!(none["code"], "AMBIGUOUS_CLIENT");
    assert_eq!(
        none["message"],
        "no Rex app is connected to this host's Rex server; open the Rex app on this machine"
    );
    assert_eq!(
        none["next_steps"],
        serde_json::json!(["open the Rex app on this machine", "rex client ls"])
    );
    // The apps listed are another machine's; a label cannot name them, so none is offered.
    let elsewhere = fail(r#"{"ok":false,"code":"no_unix_app","labels":["remote-app"]}"#);
    let message = elsewhere["message"].as_str().unwrap();
    assert!(
        message.starts_with(
            "no Rex app is running on this machine; only a jump needs it. Read the pane with rexboard show "
        ) && message.ends_with(", or run rexboard on the machine that has the app"),
        "a way forward without the app: {message}"
    );
    assert_eq!(
        elsewhere["next_steps"],
        serde_json::json!(["open the Rex app on this machine", "rex client ls"])
    );
    let unknown = fail(
        r#"{"ok":false,"code":"no_client","error":"no Rex app client named far","labels":[]}"#,
    );
    assert_eq!(
        unknown["message"],
        "no Rex app client named far; no Rex app is running on this machine"
    );
    // On a remote host the app may well be open here and simply not connected to it.
    let remote = fail(
        r#"{"ok":false,"code":"no_client","error":"no Rex app client named far on mini","labels":[],"host":"mini"}"#,
    );
    assert_eq!(
        remote["message"],
        "no Rex app client named far on mini; no Rex app is connected to mini over a unix socket"
    );
    let named = fail(
        r#"{"ok":false,"code":"no_client","error":"no Rex app client named far","labels":["desk"]}"#,
    );
    assert_eq!(
        named["message"],
        "no Rex app client named far; the app clients are: desk"
    );
}

#[test]
fn a_jump_says_what_to_do_when_the_app_has_no_window_or_is_not_connected() {
    let serve = needing();
    let fail = |reply: &str| {
        let out = serve
            .needing_cmd()
            .env("FAKE_REX_JUMP_REPLY", reply)
            .args(["--json", "jump", "mini/block:seat-old"])
            .assert()
            .code(1)
            .get_output()
            .stderr
            .clone();
        serde_json::from_slice::<serde_json::Value>(&out).unwrap()["error"].clone()
    };
    let windowless = fail(
        r#"{"ok":false,"code":"no_window","step":"session.select","error":"stream response \"control-1\" failed: Rex has no window to act in. (status=400 code=not_supported)"}"#,
    );
    assert_eq!(
        windowless["message"],
        "the Rex app on this machine has no window open; open one, then rexboard jump mini/block:seat-old"
    );
    assert_eq!(
        windowless["next_steps"],
        serde_json::json!(["rexboard jump mini/block:seat-old", "rex client ls"])
    );
    assert!(
        windowless["detail"]
            .as_str()
            .unwrap()
            .contains("Rex has no window to act in"),
        "Rex's own text stays in the detail: {windowless}"
    );
    let away = fail(r#"{"ok":false,"code":"not_connected","host":"mini"}"#);
    assert_eq!(
        away["message"],
        "this machine's Rex app is not connected to mini"
    );
    assert_eq!(
        away["next_steps"],
        serde_json::json!([
            "open the Rex app on this machine and check that it shows mini",
            "rex client ls"
        ])
    );
    let versions = fail(
        r#"{"ok":false,"code":"ambiguous_client","labels":["app"],"apps":["app 1.0.0","app 1.0.1"]}"#,
    );
    assert_eq!(
        versions["message"],
        "more than one Rex app is on this host's unix socket: app 1.0.0, app 1.0.1"
    );
    assert_eq!(
        versions["next_steps"][0],
        "client = \"app\" in config.toml, or REX_CLIENT=app"
    );
}

#[test]
fn next_outside_a_pane_starts_after_the_last_jump() {
    let serve = needing();
    for key in ["seat-old", "seat-new", "seat-done"] {
        serve
            .needing_cmd()
            .args(["seen", &format!("mini/block:{key}")])
            .assert()
            .success();
    }
    // Every row is seen, so the two blocked ones cycle; only memory of the last jump moves on.
    assert_eq!(serve.next(&[], None), "mini/block:seat-old");
    assert_eq!(serve.next(&[], None), "mini/block:seat-new");
    assert_eq!(serve.next(&[], None), "mini/block:seat-old", "and wraps");
    serve
        .needing_cmd()
        .args(["jump", "mini/block:seat-new"])
        .assert()
        .success();
    assert_eq!(
        serve.next(&[], None),
        "mini/block:seat-old",
        "a jump by key moves the start too"
    );
    serve
        .needing_cmd()
        .args(["seen", "mini/block:seat-old"])
        .assert()
        .success();
    assert_eq!(
        serve.next(&[], None),
        "mini/block:seat-new",
        "seen alone does not move it"
    );
}

/// Writes extension `name` into the serve's config dir: a manifest with one field, `rig`, run
/// every 4s with a 3s timeout unless `top` says otherwise, then `tables`; and an adapter running
/// the shell `script`. The roomy timeout keeps a slow `/bin/sh` on a loaded machine from failing
/// a run that a test means to succeed.
fn extension(
    serve: &Serve,
    name: &str,
    top: &str,
    tables: &str,
    script: &str,
) -> std::path::PathBuf {
    use std::os::unix::fs::PermissionsExt;
    let dir = serve
        .dir
        .path()
        .join("config/rexboard/extensions")
        .join(name);
    std::fs::create_dir_all(&dir).unwrap();
    let timing = if top.contains("every") {
        ""
    } else {
        "every = 4\ntimeout = 3\n"
    };
    std::fs::write(
        dir.join("extension.toml"),
        format!("name = \"{name}\"\ncontract = 1\ncmd = [\"./adapter\"]\n{timing}{top}[[fields]]\nname = \"rig\"\ntitle = \"RIG\"\n{tables}"),
    )
    .unwrap();
    let adapter = dir.join("adapter");
    std::fs::write(&adapter, format!("#!/bin/sh\n{script}\n")).unwrap();
    std::fs::set_permissions(&adapter, std::fs::Permissions::from_mode(0o755)).unwrap();
    dir
}

/// An adapter body that answers `rows` (a JSON object by row key) after reading its request.
fn answers(rows: &str) -> String {
    format!("cat > /dev/null\necho '{{\"contract\": 1, \"rows\": {rows}}}'")
}

const SEAT: &str = "local/block:api-seat-a";

/// Waits for the local host's seat row, which every check of an extension's fields reads. Its
/// snapshot can come after mini's, and serve's start and both snapshots slow down under load, so
/// this wait has its own budget and the checks after it time only the extension's runs.
fn local_seat(rows: impl Fn() -> Vec<serde_json::Value>) {
    eventually_within("the local host's rows", 30, || {
        rows().iter().any(|row| row["key"] == SEAT)
    });
}

/// `local_seat`, then mini's seat too, for a check that reads both.
fn both_seats(rows: impl Fn() -> Vec<serde_json::Value>) {
    local_seat(&rows);
    eventually_within("mini's rows", 30, || {
        rows()
            .iter()
            .any(|row| row["key"] == "mini/block:web-seat-b")
    });
}

fn ext_of(rows: &[serde_json::Value], key: &str) -> serde_json::Value {
    row(rows, key)["ext"].clone()
}

fn serve_log(serve: &Serve) -> String {
    std::fs::read_to_string(serve.file("serve.log")).unwrap_or_default()
}

#[test]
fn ext_fields_reach_ls_json() {
    let serve = Serve::new();
    extension(
        &serve,
        "fake",
        "",
        "",
        &answers(r#"{"local/block:api-seat-a": {"fields": {"rig": "api"}}}"#),
    );
    serve.config("[extensions]\nenabled = [\"fake\"]\n");
    local_seat(|| serve.rows(&[]));
    eventually("the fake extension's field", || {
        ext_of(&serve.rows(&[]), SEAT) == serde_json::json!({ "fake.rig": "api" })
    });
}

#[test]
fn ext_discovery_runs_only_the_enabled_good_one() {
    let serve = Serve::new();
    let ran = serve.dir.path().join("idle-ran");
    extension(
        &serve,
        "fake",
        "",
        "",
        &answers(r#"{"local/block:api-seat-a": {"fields": {"rig": "api"}}}"#),
    );
    extension(
        &serve,
        "idle",
        "",
        "",
        &format!("touch '{}'", ran.display()),
    );
    let extra = serve.dir.path().join("more");
    let broken = extra.join("broken");
    std::fs::create_dir_all(&broken).unwrap();
    std::fs::write(
        broken.join("extension.toml"),
        "name = \"broken\"\ncontract = 2\ncmd = [\"x\"]\n",
    )
    .unwrap();
    serve.config(&format!(
        "[extensions]\nenabled = [\"fake\", \"broken\"]\ndirs = [\"{}\"]\n",
        extra.display()
    ));
    local_seat(|| serve.rows(&[]));
    eventually("the enabled extension's field", || {
        ext_of(&serve.rows(&[]), SEAT)["fake.rig"] == "api"
    });
    let log = serve_log(&serve);
    assert!(
        log.contains("contract 2 is not supported; this rexboard speaks contract 1"),
        "{log}"
    );
    assert!(
        log.contains("ext broken: enabled, but no valid extension"),
        "{log}"
    );
    assert!(
        !ran.exists(),
        "a discovered extension that is not enabled never runs"
    );
}

#[test]
fn ext_status_fallback_only_reaches_unreported_rows_and_only_when_provided() {
    let rows = r#"{"local/block:api-seat-a": {"status": {"state": "working", "msg": "from fake"}},
                   "mini/block:web-done": {"status": {"state": "working"}}}"#;
    for provides in [true, false] {
        let serve = Serve::new();
        let observer = mini_with_done(&serve);
        let tables = if provides {
            "[provides]\nstatus = true\n"
        } else {
            ""
        };
        extension(
            &serve,
            "fake",
            "",
            tables,
            &answers(&rows.replace('\n', " ")),
        );
        serve.config("[extensions]\nenabled = [\"fake\"]\n");
        let rows = || {
            let out = serve
                .cmd()
                .env("FAKE_REX_OBSERVER_mini", &observer)
                .args(["ls", "--json"])
                .assert()
                .success()
                .get_output()
                .stdout
                .clone();
            serde_json::from_slice::<Vec<serde_json::Value>>(&out).unwrap()
        };
        local_seat(rows);
        eventually("mini's rows", || {
            rows().iter().any(|row| row["key"] == "mini/block:web-done")
        });
        if provides {
            eventually("the fallback status", || {
                row(&rows(), SEAT)["source"] == "fake"
            });
            let all = rows();
            let seat = row(&all, SEAT);
            assert_eq!(
                (seat["state"].as_str(), seat["msg"].as_str()),
                (Some("working"), Some("from fake"))
            );
            let native = row(&all, "mini/block:web-done");
            assert_eq!(
                (native["state"].as_str(), native["source"].as_str()),
                (Some("done"), Some("native")),
                "native wins"
            );
        } else {
            eventually("a run", || {
                rows();
                serve_log(&serve).contains("provides.status")
            });
            assert_eq!(row(&rows(), SEAT)["source"], "inferred");
        }
    }
}

/// An adapter that answers well until the test creates `fail-now` (once it has seen the good
/// answer arrive), then fails as `failure` says on every run. The switch is the test's, not the
/// adapter's: an adapter that switched itself after its own answer could be stopped between
/// switching and answering, and then its good answer would never come.
fn good_then(serve: &Serve, failure: &str, timing: &str) {
    let fail_now = serve.dir.path().join("fail-now");
    let failed = serve.dir.path().join("failed");
    const GOOD: &str = r#"{"contract": 1, "rows": {"local/block:api-seat-a": {"fields": {"rig": "api"}, "mark": true}}}"#;
    let script = format!(
        "cat > /dev/null\nif [ -e '{n}' ]; then\necho run >> '{f}'\n{failure}\nfi\necho '{GOOD}'",
        n = fail_now.display(),
        f = failed.display()
    );
    extension(serve, "fake", timing, "", &script);
    serve.config("[extensions]\nenabled = [\"fake\"]\n");
}

/// The field shows, a failure is logged while it still shows, and after three failed runs it
/// is gone; serve answers throughout.
fn kept_three_runs_then_dropped(serve: &Serve, logged: &str) {
    local_seat(|| serve.rows(&[]));
    eventually("the first good run", || {
        ext_of(&serve.rows(&[]), SEAT)["fake.rig"] == "api"
    });
    let marks = |rows: &[serde_json::Value]| {
        let seat = row(rows, SEAT);
        (seat["marked"].clone(), seat["marked_by"].clone())
    };
    assert_eq!(
        marks(&serve.rows(&[])),
        (serde_json::json!(true), serde_json::json!(["fake"]))
    );
    std::fs::write(serve.dir.path().join("fail-now"), "").unwrap();
    eventually("a failed run", || serve_log(serve).contains(logged));
    // Counted by the adapter, not the clock: a slow poll must not let the third failure land
    // before the check.
    let failed = || {
        std::fs::read_to_string(serve.dir.path().join("failed")).map_or(0, |t| t.lines().count())
    };
    let rig = ext_of(&serve.rows(&[]), SEAT)["fake.rig"].clone();
    let runs = failed();
    if runs < 3 {
        assert_eq!(rig, "api", "kept after {runs} failed runs");
        assert_eq!(marks(&serve.rows(&[])).0, true, "its mark is kept with it");
    }
    eventually_within("the field to go after three failed runs", 40, || {
        ext_of(&serve.rows(&[]), SEAT).get("fake.rig").is_none()
    });
    assert_eq!(
        marks(&serve.rows(&[])),
        (serde_json::json!(false), serde_json::json!([])),
        "the mark goes with the answer"
    );
}

#[test]
fn ext_bad_json_keeps_the_last_good_rows_for_three_runs() {
    let serve = Serve::new();
    good_then(&serve, "cat > /dev/null; echo 'not json'; exit 0", "");
    kept_three_runs_then_dropped(&serve, "ext fake: printed bad JSON");
}

#[test]
fn ext_contract_mismatch_keeps_the_last_good_rows_for_three_runs() {
    let serve = Serve::new();
    good_then(
        &serve,
        "cat > /dev/null; echo '{\"contract\": 2}'; exit 0",
        "",
    );
    kept_three_runs_then_dropped(
        &serve,
        "ext fake: answered for contract 2; this rexboard speaks contract 1",
    );
}

#[test]
fn ext_timeout_kills_the_adapter_and_keeps_the_last_good_rows() {
    let serve = Serve::new();
    good_then(&serve, "exec sleep 30", "every = 2\ntimeout = 1\n");
    kept_three_runs_then_dropped(&serve, "ext fake: timed out after 1s and was stopped");
}

#[test]
fn ext_undeclared_field_is_dropped_and_logged_once() {
    let serve = Serve::new();
    extension(
        &serve,
        "fake",
        "",
        "",
        &answers(r#"{"local/block:api-seat-a": {"fields": {"rig": "api", "extra": "x"}}}"#),
    );
    serve.config("[extensions]\nenabled = [\"fake\"]\n");
    local_seat(|| serve.rows(&[]));
    eventually("the declared field", || {
        ext_of(&serve.rows(&[]), SEAT) == serde_json::json!({ "fake.rig": "api" })
    });
    // Every 4s, so at least one more run answers the same.
    std::thread::sleep(std::time::Duration::from_secs(5));
    assert_eq!(
        serve_log(&serve)
            .matches("ext fake: undeclared field extra")
            .count(),
        1,
        "once"
    );
}

#[test]
fn ext_a_hanging_adapter_never_delays_rows() {
    let serve = Serve::new();
    extension(
        &serve,
        "slow",
        "every = 40\ntimeout = 30\n",
        "",
        "exec sleep 30",
    );
    serve.config("[extensions]\nenabled = [\"slow\"]\n");
    let started = std::time::Instant::now();
    let rows = serve.rows(&[]);
    assert!(!rows.is_empty());
    std::thread::sleep(std::time::Duration::from_millis(500));
    let again = std::time::Instant::now();
    serve.rows(&[]);
    assert!(
        again.elapsed() < std::time::Duration::from_secs(2),
        "{:?} while the adapter hangs",
        again.elapsed()
    );
    assert!(started.elapsed() < std::time::Duration::from_secs(10));
}

#[test]
fn ext_a_disabled_extension_leaves_the_rows_at_the_next_rescan() {
    let serve = Serve::new();
    extension(
        &serve,
        "fake",
        "",
        "[provides]\nstatus = true\n",
        &answers(
            r#"{"local/block:api-seat-a": {"fields": {"rig": "api"}, "status": {"state": "working"}}}"#,
        ),
    );
    serve.config("[extensions]\nenabled = [\"fake\"]\n");
    let rows = || {
        let out = serve
            .cmd()
            .env("REXBOARD_TEST_RESCAN_SECS", "1")
            .args(["ls", "--json"])
            .assert()
            .success()
            .get_output()
            .stdout
            .clone();
        serde_json::from_slice::<Vec<serde_json::Value>>(&out).unwrap()
    };
    local_seat(rows);
    eventually("the field and status", || {
        let all = rows();
        let seat = row(&all, SEAT);
        seat["ext"]["fake.rig"] == "api" && seat["source"] == "fake"
    });
    serve.config("[extensions]\nenabled = []\n");
    eventually("both to go at the next rescan", || {
        let all = rows();
        let seat = row(&all, SEAT);
        seat["ext"] == serde_json::json!({}) && seat["source"] == "inferred"
    });
}

/// Copies the shipped example extension into the serve's config dir.
fn example(serve: &Serve) {
    let from =
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("examples/extensions/session-prefix");
    let to = serve
        .dir
        .path()
        .join("config/rexboard/extensions/session-prefix");
    std::fs::create_dir_all(&to).unwrap();
    for file in ["extension.toml", "adapter"] {
        std::fs::copy(from.join(file), to.join(file)).unwrap();
    }
}

#[test]
fn ext_ls_shows_enabled_disabled_and_broken_with_why() {
    let serve = Serve::new();
    extension(&serve, "fake", "", "", &answers("{}"));
    extension(&serve, "idle", "", "", &answers("{}"));
    let broken = serve.dir.path().join("config/rexboard/extensions/broken");
    std::fs::create_dir_all(&broken).unwrap();
    std::fs::write(
        broken.join("extension.toml"),
        "name = \"broken\"\ncontract = 2\ncmd = [\"x\"]\n",
    )
    .unwrap();
    serve.config("[extensions]\nenabled = [\"fake\", \"broken\", \"ghost\"]\n");
    let out = serve.cmd().args(["ext", "ls"]).assert().success();
    let out = out.get_output();
    let text = String::from_utf8_lossy(&out.stdout);
    let lines: Vec<&str> = text.lines().collect();
    assert_eq!(
        lines[0].split_whitespace().collect::<Vec<_>>().join(" "),
        "NAME CONTRACT ENABLED LAST RUN DIR"
    );
    let line = |name: &str| {
        lines
            .iter()
            .find(|l| l.starts_with(&format!("{name} ")))
            .unwrap_or_else(|| panic!("{name}:\n{text}"))
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ")
    };
    assert!(line("fake").starts_with("fake 1 yes - "), "{text}");
    assert!(line("idle").starts_with("idle 1 no - "), "{text}");
    assert!(
        line("broken").starts_with(
            "broken - yes broken: contract 2 is not supported; this rexboard speaks contract 1"
        ),
        "{text}"
    );
    assert_eq!(line("ghost"), "ghost - yes enabled, but not found -");
    assert!(
        String::from_utf8_lossy(&out.stderr).contains("serve is not running"),
        "no serve was started"
    );
    assert!(!serve.socket().exists(), "ext ls never starts serve");
    serve.rows(&[]);
    eventually("the last run from serve", || {
        let out = serve.cmd().args(["ext", "ls", "--json"]).output().unwrap();
        let list: Vec<serde_json::Value> = serde_json::from_slice(&out.stdout).unwrap();
        list.iter()
            .any(|e| e["name"] == "fake" && e["last_run"]["ok"] == true)
    });
}

#[test]
fn an_extension_marks_rows_and_serve_unions_them_with_the_config_rules() {
    const SEAT_B: &str = "mini/block:web-seat-b";
    let serve = Serve::new();
    extension(
        &serve,
        "fake",
        "",
        "",
        &answers(
            r#"{"local/block:api-seat-a": {"mark": true}, "mini/block:web-seat-b": {"mark": "yes"}}"#,
        ),
    );
    serve.config("[extensions]\nenabled = [\"fake\"]\n[[mark]]\nblock = \"seat-*\"\n");
    both_seats(|| serve.rows(&[]));
    let sources = |key: &str| row(&serve.rows(&[]), key)["marked_by"].clone();
    eventually("the extension's mark", || {
        sources(SEAT) == serde_json::json!(["config", "fake"])
    });
    assert_eq!(
        sources(SEAT_B),
        serde_json::json!(["config"]),
        "a mark that is not a boolean marks nothing"
    );
    assert_eq!(
        serve.rows(&["--marked"]).len(),
        2,
        "both rows: the rule marks both"
    );
    // The adapter's first run can be before mini's row, and only a run with it names the mark.
    eventually("the mark that is not a boolean to be named", || {
        serve_log(&serve).contains("mark is not a boolean")
    });
    let log = serve_log(&serve);
    assert_eq!(
        log.matches("mark is not a boolean").count(),
        1,
        "named once: {log}"
    );
}

#[test]
fn an_extension_alone_marks_a_row_and_false_marks_nothing() {
    let serve = Serve::new();
    extension(
        &serve,
        "fake",
        "",
        "",
        &answers(
            r#"{"local/block:api-seat-a": {"mark": true}, "mini/block:web-seat-b": {"mark": false}}"#,
        ),
    );
    serve.config("[extensions]\nenabled = [\"fake\"]\n");
    both_seats(|| serve.rows(&[]));
    eventually("the extension's mark", || {
        row(&serve.rows(&[]), SEAT)["marked"] == true
    });
    let rows = serve.rows(&[]);
    assert_eq!(row(&rows, SEAT)["marked_by"], serde_json::json!(["fake"]));
    assert_eq!(row(&rows, "mini/block:web-seat-b")["marked"], false);
    let only = serve.rows(&["--marked"]);
    assert_eq!(only.len(), 1);
    assert_eq!(only[0]["key"], SEAT);
}

#[test]
fn ext_test_counts_the_marks_in_text_and_json_and_names_a_non_boolean() {
    let serve = Serve::new();
    local_seat(|| serve.rows(&[]));
    extension(
        &serve,
        "fake",
        "",
        "",
        &answers(
            r#"{"local/block:api-seat-a": {"fields": {"rig": "api"}, "mark": true},
                "mini/block:web-seat-b": {"mark": 1}}"#,
        ),
    );
    let out = serve.cmd().args(["ext", "test", "fake"]).assert().code(1);
    let text = String::from_utf8_lossy(&out.get_output().stdout).into_owned();
    assert!(text.contains("fields for 1 of 2 rows, marks 1\n"), "{text}");
    assert!(
        text.contains(&format!("  {SEAT}  rig=api  mark\n")),
        "{text}"
    );
    assert!(
        text.contains("problem: row mini/block:web-seat-b: mark is not a boolean"),
        "{text}"
    );
    let out = serve
        .cmd()
        .args(["--json", "ext", "test", "fake"])
        .output()
        .unwrap();
    let json: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(json["marks"], 1);
    assert_eq!(json["rows"][SEAT]["mark"], true);
    assert_eq!(json["rows"]["mini/block:web-seat-b"]["mark"], false);
}

#[test]
fn ext_test_passes_the_example_and_names_an_undeclared_field() {
    let serve = Serve::new();
    example(&serve);
    local_seat(|| serve.rows(&[]));
    serve
        .cmd()
        .args(["ext", "test", "session-prefix"])
        .assert()
        .success()
        .stdout(predicate::str::contains(
            "session-prefix (not enabled): answered in",
        ))
        .stdout(predicate::str::contains(format!("  {SEAT}  project=api\n")));
    extension(
        &serve,
        "fake",
        "",
        "",
        &answers(r#"{"local/block:api-seat-a": {"fields": {"rig": "api", "other": "x"}}}"#),
    );
    serve
        .cmd()
        .args(["ext", "test", "fake"])
        .assert()
        .code(1)
        .stdout(predicate::str::contains("problem: undeclared field other"))
        .stderr(predicate::str::contains(
            "fake's answer breaks contract 1 in 1 way",
        ));
}

#[test]
fn ext_test_reads_rows_from_a_file_and_says_what_a_failed_run_did() {
    let serve = Serve::new();
    extension(&serve, "fake", "", "", "echo oops >&2; exit 3");
    let rows = serve.dir.path().join("rows.json");
    std::fs::write(&rows, "[]").unwrap();
    serve
        .cmd()
        .args(["ext", "test", "fake", "--rows"])
        .arg(&rows)
        .assert()
        .code(1)
        .stderr(predicate::str::contains("ext fake: oops"))
        .stderr(predicate::str::contains("fake: exited with"));
    assert!(!serve.socket().exists(), "--rows needs no serve");
    serve
        .cmd()
        .args(["ext", "test", "nope", "--rows"])
        .arg(&rows)
        .assert()
        .code(1)
        .stderr(predicate::str::contains("no extension named nope"));
}

/// An extension `acts` with a hidden `session` field and a `send` action whose program records
/// its argv and environment in `ran` beside it, then runs the shell `body`. Returns its rows
/// file: one seat, `mini/seat-a`, whose session is `api-lead`.
fn acting(serve: &Serve, body: &str, action: &str) -> (std::path::PathBuf, std::path::PathBuf) {
    acting_with(
        serve,
        body,
        action,
        "when = [\"session\"]\n",
        &answers("{}"),
    )
}

/// `acting` with its own `when` line and adapter script.
fn acting_with(
    serve: &Serve,
    body: &str,
    action: &str,
    when: &str,
    adapter: &str,
) -> (std::path::PathBuf, std::path::PathBuf) {
    use std::os::unix::fs::PermissionsExt;
    let dir = extension(
        serve,
        "acts",
        "",
        &format!(
            "[[fields]]\nname = \"session\"\ntitle = \"SESSION\"\nhidden = true\n[[actions]]\nname = \"send\"\ntitle = \"Send message\"\nkey = \"s\"\n{when}cmd = [\"./send\", \"--host\", \"{{host}}\", \"--\", \"{{field:session}}\", \"{{text}}\"]\nconfirm = \"send to {{field:session}} on {{host}}\"\n{action}"
        ),
        adapter,
    );
    let program = dir.join("send");
    std::fs::write(
        &program,
        format!(
            "#!/bin/sh\nprintf '%s\\n' \"$@\" > ran\necho \"$REXBOARD_ACTION\" >> ran\n{body}\n"
        ),
    )
    .unwrap();
    std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755)).unwrap();
    let rows = serve.dir.path().join("rows.json");
    let row = serde_json::json!({
        "key": "mini/seat-a", "host": "mini", "session_id": "session:api", "session": "api",
        "window_id": "window:main", "tab": "main", "block_id": "seat-a", "pane": "seat-a",
        "title": "", "harness": "claude-code", "state": "idle", "kind": null, "msg": "",
        "updated_at": "2026-01-01T00:00:00Z", "source": "native", "children": {},
        "since": "2026-01-01T00:00:00.000Z", "since_estimated": false, "turn_started": null,
        "last_turn": null, "seen": true, "stale": false, "suspect": false,
        "suspect_reason": null, "group": "quiet", "ext": { "acts.session": "api-lead" }
    });
    std::fs::write(&rows, serde_json::json!([row]).to_string()).unwrap();
    (dir.join("ran"), rows)
}

fn ext_run(serve: &Serve, rows: &std::path::Path, args: &[&str]) -> assert_cmd::assert::Assert {
    serve
        .cmd()
        .args(["ext", "run", "acts", "send", "mini/seat-a", "--rows"])
        .arg(rows)
        .args(args)
        .write_stdin("")
        .assert()
}

#[test]
fn ext_run_dry_run_prints_the_argv_and_runs_nothing() {
    let serve = Serve::new();
    let (ran, rows) = acting(&serve, "", "");
    let text = r#"it's "q"; $(touch pwn) -rf"#;
    ext_run(&serve, &rows, &["--text", text, "--dry-run"])
        .success()
        .stdout(predicate::str::contains(format!(
            "send to api-lead on mini: \"{text}\"\n"
        )))
        .stdout(predicate::str::contains(
            r#""--host" "mini" "--" "api-lead" "it's \"q\"; $(touch pwn) -rf""#,
        ));
    let out = ext_run(&serve, &rows, &["--text", "hi", "--dry-run", "--json"])
        .success()
        .get_output()
        .stdout
        .clone();
    let json: serde_json::Value = serde_json::from_slice(&out).unwrap();
    assert_eq!(json["dry_run"], true);
    assert_eq!(json["confirm"], "send to api-lead on mini: \"hi\"");
    assert_eq!(
        json["argv"].as_array().unwrap()[1..],
        ["--host", "mini", "--", "api-lead", "hi"]
    );
    assert!(!ran.exists(), "--dry-run runs nothing");
    assert!(!serve.socket().exists(), "--rows needs no serve");
}

#[test]
fn ext_run_yes_runs_the_argv_whole_and_json_has_the_output() {
    let serve = Serve::new();
    let (ran, rows) = acting(&serve, "echo delivered; echo second", "");
    let text = "a; touch pwn $(touch pwn2) `touch pwn3` 日本語 🙂";
    let out = ext_run(&serve, &rows, &["--text", text, "--yes"])
        .success()
        .stdout("Send message: delivered\n")
        .get_output()
        .clone();
    drop(out);
    let ran_text = std::fs::read_to_string(&ran).unwrap();
    assert_eq!(
        ran_text,
        format!("--host\nmini\n--\napi-lead\n{text}\nsend\n")
    );
    let dir = ran.parent().unwrap();
    for pwn in ["pwn", "pwn2", "pwn3"] {
        assert!(!dir.join(pwn).exists(), "{pwn}: the text ran");
    }
    let out = ext_run(&serve, &rows, &["--text", "hi", "--yes", "--json"])
        .success()
        .get_output()
        .stdout
        .clone();
    let json: serde_json::Value = serde_json::from_slice(&out).unwrap();
    assert_eq!(
        (
            json["ok"].clone(),
            json["dry_run"].clone(),
            json["output"].clone()
        ),
        (true.into(), false.into(), "delivered".into())
    );
}

#[test]
fn ext_run_without_yes_and_without_a_terminal_runs_nothing() {
    let serve = Serve::new();
    let (ran, rows) = acting(&serve, "", "");
    ext_run(&serve, &rows, &["--text", "hi"])
        .code(1)
        .stderr(predicate::str::contains(
            "Send message runs only when you say so",
        ))
        .stderr(predicate::str::contains("add --yes to run it"));
    assert!(!ran.exists());
    serve
        .cmd()
        .args([
            "ext",
            "run",
            "acts",
            "send",
            "mini/seat-a",
            "--text",
            "hi",
            "--yes",
            "--dry-run",
        ])
        .assert()
        .code(2);
    serve
        .cmd()
        .args(["ext", "run", "acts", "send", "mini/seat-a", "--yes"])
        .assert()
        .code(2)
        .stderr(predicate::str::contains("--text"));
}

#[test]
fn ext_run_says_why_it_failed_or_was_refused() {
    let serve = Serve::new();
    let (ran, rows) = acting(&serve, "echo boom >&2; echo out; exit 3", "");
    let refused = |args: &[&str], why: &str| {
        ext_run(&serve, &rows, args)
            .code(1)
            .stderr(predicate::str::contains(why));
    };
    refused(
        &["--text", "hi", "--yes"],
        "Send message failed: exited with 3: boom",
    );
    std::fs::remove_file(&ran).unwrap();
    refused(
        &["--text", "a\nb", "--yes"],
        "one line with no control characters",
    );
    refused(
        &["--text", "\u{1b}[2J", "--yes"],
        "one line with no control characters",
    );
    refused(&["--text", "  ", "--yes"], "there is no text to send");
    refused(
        &["--text", &"x".repeat(1001), "--yes"],
        "the text is 1001 bytes; the most is 1000",
    );
    assert!(!ran.exists(), "a refused text runs nothing");
    let other = |args: &[&str], why: &str| {
        serve
            .cmd()
            .args(args)
            .arg("--rows")
            .arg(&rows)
            .assert()
            .code(1)
            .stderr(predicate::str::contains(why));
    };
    other(
        &[
            "ext",
            "run",
            "acts",
            "nope",
            "mini/seat-a",
            "--text",
            "hi",
            "--yes",
        ],
        "acts has no action named nope",
    );
    other(
        &[
            "ext",
            "run",
            "acts",
            "send",
            "mini/none",
            "--text",
            "hi",
            "--yes",
        ],
        "no row mini/none",
    );
    other(
        &[
            "ext",
            "run",
            "nope",
            "send",
            "mini/seat-a",
            "--text",
            "hi",
            "--yes",
        ],
        "no extension named nope",
    );
    let bare = serve.dir.path().join("bare.json");
    let mut seat: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&rows).unwrap()).unwrap();
    seat[0]["ext"] = serde_json::json!({});
    std::fs::write(&bare, seat.to_string()).unwrap();
    serve
        .cmd()
        .args([
            "ext",
            "run",
            "acts",
            "send",
            "mini/seat-a",
            "--text",
            "hi",
            "--yes",
            "--rows",
        ])
        .arg(&bare)
        .assert()
        .code(1)
        .stderr(predicate::str::contains("does not apply to this row"));
    assert!(!ran.exists());
}

#[test]
fn ext_run_stops_an_action_at_its_timeout_and_what_it_started() {
    let serve = Serve::new();
    let (ran, rows) = acting(&serve, "sleep 60 &\necho $! > child\nwait", "timeout = 1\n");
    let started = std::time::Instant::now();
    ext_run(&serve, &rows, &["--text", "hi", "--yes"])
        .code(1)
        .stderr(predicate::str::contains(
            "timed out after 1s and was stopped",
        ));
    assert!(started.elapsed() < std::time::Duration::from_secs(5));
    let child: i32 = std::fs::read_to_string(ran.parent().unwrap().join("child"))
        .unwrap()
        .trim()
        .parse()
        .unwrap();
    eventually(
        "the action's child to be gone",
        || unsafe { libc::kill(child, 0) } != 0,
    );
}

#[test]
fn ext_ls_json_and_ext_test_name_the_actions_and_a_hidden_field_has_no_column() {
    let serve = Serve::new();
    let (_, _) = acting(&serve, "", "");
    serve.config("[extensions]\nenabled = [\"acts\"]\n");
    let out = serve.cmd().args(["ext", "ls", "--json"]).output().unwrap();
    let list: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(list[0]["actions"], serde_json::json!(["send"]));
    local_seat(|| serve.rows(&[]));
    serve
        .cmd()
        .args(["ext", "test", "acts"])
        .assert()
        .success()
        .stdout(predicate::str::contains("actions: send"));
    let views = serve.cmd().args(["views", "--json"]).output().unwrap();
    let views = String::from_utf8(views.stdout).unwrap();
    assert!(
        views.contains("rig") && !views.contains("acts.session"),
        "{views}"
    );
}

#[test]
fn an_extension_cannot_take_the_name_of_a_source_of_marks() {
    let serve = Serve::new();
    for name in ["config", "favorite", "any"] {
        let dir = serve
            .dir
            .path()
            .join("config/rexboard/extensions")
            .join(name);
        std::fs::create_dir_all(&dir).unwrap();
        let manifest = format!("contract = 1\nname = \"{name}\"\ncmd = [\"true\"]\n");
        std::fs::write(dir.join("extension.toml"), manifest).unwrap();
        serve
            .cmd()
            .args(["ext", "new", name])
            .assert()
            .code(2)
            .stderr(predicate::str::contains("is reserved"));
    }
    let out = serve.cmd().args(["ext", "ls", "--json"]).output().unwrap();
    let list = String::from_utf8(out.stdout).unwrap();
    assert!(list.contains("is reserved"), "{list}");
}

#[test]
fn ext_new_scaffold_passes_ext_test_unchanged() {
    let serve = Serve::new();
    serve
        .cmd()
        .args(["ext", "new", "foo"])
        .assert()
        .success()
        .stdout(predicate::str::contains("rexboard ext test foo"));
    let manifest = std::fs::read_to_string(
        serve
            .dir
            .path()
            .join("config/rexboard/extensions/foo/extension.toml"),
    )
    .unwrap();
    assert!(manifest.starts_with("name = \"foo\"\n"), "{manifest}");
    local_seat(|| serve.rows(&[]));
    serve
        .cmd()
        .args(["ext", "test", "foo"])
        .assert()
        .success()
        .stdout(predicate::str::contains(format!("  {SEAT}  project=api\n")));
    serve
        .cmd()
        .args(["ext", "new", "foo"])
        .assert()
        .code(1)
        .stderr(predicate::str::contains("is already there"));
}

#[test]
fn ext_fields_reach_the_board_in_enabled_order_before_any_run() {
    use std::io::{BufRead, BufReader, Write};
    let serve = Serve::new();
    extension(
        &serve,
        "zeta",
        "icon = \"\u{ea7e}\"\n",
        "icon = \"\u{f502}\"\nwidth = 20\n",
        "sleep 30",
    );
    extension(&serve, "alpha", "", "", "sleep 30");
    serve.config("[extensions]\nenabled = [\"zeta\", \"alpha\"]\n");
    serve.rows(&[]);
    let mut stream = std::os::unix::net::UnixStream::connect(serve.socket()).unwrap();
    writeln!(stream, "{}", serde_json::json!({ "cmd": "rows" })).unwrap();
    let mut line = String::new();
    BufReader::new(stream).read_line(&mut line).unwrap();
    let reply: serde_json::Value = serde_json::from_str(&line).unwrap();
    assert_eq!(
        reply["fields"],
        serde_json::json!([
            {
                "id": "zeta.rig", "name": "zeta.rig", "title": "RIG",
                "icon": "\u{f502}", "extension_icon": "\u{ea7e}", "width": 20,
            },
            { "id": "alpha.rig", "name": "alpha.rig", "title": "RIG" },
        ]),
        "both declare rig, so both go by id; zeta first, as enabled; only declared icons and widths go"
    );
}

/// mini with a done row, a working row and a question, each with a status record.
fn mini_mixed(serve: &Serve) -> String {
    let block = |id: &str, label: &str, state: &str, kind: Option<&str>, msg: &str| {
        let mut record = serde_json::json!({ "state": state, "app": "claude-code", "msg": msg,
            "updated_at": "2026-01-01T00:00:00Z" });
        if let Some(kind) = kind {
            record["kind"] = serde_json::json!(kind);
        }
        serde_json::json!({ "block_id": id, "label": label, "title": "", "process": {},
            "records": [record] })
    };
    let snapshot = serde_json::json!({ "v": 1, "type": "snapshot", "rex_version": "0.0.1-test",
        "sessions": [{ "session_id": "session:web", "label": "web", "windows": [{
            "window_id": "window:web", "label": "main", "blocks": [
                block("block:web-done", "seat-d", "done", None, "Tests pass ⏎ All 12 green"),
                block("block:web-busy", "seat-w", "working", None, "Writing"),
                block("block:web-ask", "seat-q", "blocked", Some("question"), "Which runner?"),
            ] }] }] });
    let path = serve.dir.path().join("observer-mini.ndjson");
    std::fs::write(&path, format!("{snapshot}\n")).unwrap();
    path.to_str().unwrap().to_owned()
}

/// A serve whose mini has `mini_mixed`'s three rows, once they are in.
fn mixed_serve() -> Serve {
    let serve = Serve::new();
    let observer = mini_mixed(&serve);
    serve_mini(&serve, &observer);
    serve
}

/// Starts `serve` with `observer` as mini's, and waits for its three rows.
fn serve_mini(serve: &Serve, observer: &str) {
    serve
        .cmd()
        .env("FAKE_REX_OBSERVER_mini", observer)
        .args(["serve"])
        .assert()
        .success();
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    while serve.rows(&["--host", "mini"]).len() < 3 {
        assert!(
            std::time::Instant::now() < deadline,
            "mini's rows never came"
        );
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
}

fn keys(rows: &[serde_json::Value]) -> Vec<&str> {
    rows.iter()
        .map(|row| row["key"].as_str().unwrap())
        .collect()
}

/// A serve whose mini has two panes in a session named `api`, as this host does, and one in a
/// session with no label.
fn shared_session_serve() -> Serve {
    shared_session_serve_with(|_| {})
}

/// `shared_session_serve`, with `setup` run before serve starts, as an extension needs.
fn shared_session_serve_with(setup: impl FnOnce(&Serve)) -> Serve {
    let serve = Serve::new();
    setup(&serve);
    let block = |id: &str, label: &str| {
        serde_json::json!({ "block_id": id, "label": label, "title": "", "process": {},
            "records": [{ "state": "working", "app": "claude-code", "msg": "Writing",
                "updated_at": "2026-01-01T00:00:00Z" }] })
    };
    let snapshot = serde_json::json!({ "v": 1, "type": "snapshot", "rex_version": "0.0.1-test",
        "sessions": [
            { "session_id": "session:api", "label": "api", "windows": [{
                "window_id": "window:api", "label": "main", "blocks": [
                    block("block:api-m1", "seat-m"), block("block:api-m2", "seat-n")] }] },
            { "session_id": "session:none", "label": "", "windows": [{
                "window_id": "window:none", "label": "main", "blocks": [
                    block("block:none-o", "seat-o")] }] },
        ] });
    let path = serve.dir.path().join("observer-mini-shared.ndjson");
    std::fs::write(&path, format!("{snapshot}\n")).unwrap();
    serve_mini(&serve, path.to_str().unwrap());
    local_seat(|| serve.rows(&[]));
    serve
}

fn view_groups(serve: &Serve, view: &str) -> Vec<(String, serde_json::Value)> {
    serve
        .rows(&["--view", view])
        .iter()
        .map(|row| {
            (
                row["key"].as_str().unwrap().to_owned(),
                row["view_group"].clone(),
            )
        })
        .collect()
}

#[test]
fn ls_view_says_each_rows_group_in_json_and_in_the_first_column() {
    let serve = shared_session_serve();
    let session = view_groups(&serve, "session");
    let group = |key: &str| {
        session
            .iter()
            .find(|(k, _)| k == key)
            .unwrap_or_else(|| panic!("{key} in {session:?}"))
            .1
            .clone()
    };
    assert_eq!(
        group(SEAT),
        "API @LOCAL",
        "a session name two hosts share carries its host"
    );
    assert_eq!(group("mini/block:api-m1"), "API @MINI");
    assert_eq!(group("mini/block:api-m2"), "API @MINI");
    assert_eq!(group("mini/block:none-o"), "-", "no session label");
    let names: Vec<_> = session.iter().map(|(_, g)| g.as_str().unwrap()).collect();
    assert_eq!(
        names.iter().filter(|g| **g == "API @MINI").count(),
        2,
        "{names:?}"
    );
    let host = view_groups(&serve, "host");
    assert!(
        host.iter().all(|(k, g)| *g
            == if k.starts_with("local/") {
                "LOCAL"
            } else {
                "MINI"
            }),
        "{host:?}"
    );
    for plain in ["status", "table"] {
        assert!(
            view_groups(&serve, plain).iter().all(|(_, g)| g.is_null()),
            "{plain}: status has `group` already, table has none"
        );
    }
    assert!(
        serve
            .rows(&[])
            .iter()
            .all(|row| row["view_group"].is_null() && row.get("view_group").is_some()),
        "no --view: null, and the key is there"
    );
    let header = |args: &[&str]| {
        let out = serve.cmd().arg("ls").args(args).assert().success();
        let text = String::from_utf8_lossy(&out.get_output().stdout).into_owned();
        text.lines()
            .next()
            .unwrap()
            .split_whitespace()
            .next()
            .unwrap()
            .to_owned()
    };
    assert_eq!(header(&[]), "GROUP");
    assert_eq!(header(&["--view", "status"]), "GROUP");
    assert_eq!(header(&["--view", "table"]), "GROUP");
    assert_eq!(header(&["--view", "session"]), "SESSION");
    assert_eq!(header(&["--view", "host"]), "HOST");
    assert_eq!(header(&["--view", "harness"]), "HARNESS");
    let out = serve
        .cmd()
        .args(["ls", "--view", "session"])
        .assert()
        .success();
    let text = String::from_utf8_lossy(&out.get_output().stdout).into_owned();
    for want in ["API @LOCAL", "API @MINI", "\n-  "] {
        assert!(text.contains(want), "{want:?} in:\n{text}");
    }
    assert!(
        text.lines()
            .skip(1)
            .all(|line| !["needs_you", "working", "quiet", "unreported"]
                .iter()
                .any(|group| line.starts_with(group))),
        "the view's group replaces GROUP:\n{text}"
    );
}

#[test]
fn ls_view_names_a_group_by_every_host_even_when_host_or_marked_keeps_only_one() {
    let serve = shared_session_serve_with(|serve| serve.config("[[mark]]\nblock = \"seat-m\"\n"));
    for extra in [&["--host", "mini"][..], &["--marked"][..]] {
        let json = serve.rows(&[&["--view", "session"], extra].concat());
        assert!(!json.is_empty(), "{extra:?}");
        for row in json.iter().filter(|row| row["session"] == "api") {
            assert_eq!(
                row["view_group"], "API @MINI",
                "{extra:?}: the board's header, not API"
            );
        }
        let out = serve
            .cmd()
            .args(["ls", "--view", "session"])
            .args(extra)
            .assert()
            .success();
        let text = String::from_utf8_lossy(&out.get_output().stdout).into_owned();
        assert!(
            text.contains("API @MINI") && !text.contains("API  "),
            "{extra:?}:\n{text}"
        );
    }
    let json = serve.rows(&["--view", "session", "--marked"]);
    assert_eq!(json.len(), 1, "only seat-m is marked: {json:?}");
}

#[test]
fn ls_view_on_an_extension_field_names_the_field_and_a_row_without_it_is_dash() {
    let serve = shared_session_serve_with(|serve| {
        extension(
            serve,
            "fake",
            "",
            "",
            &answers(r#"{"local/block:api-seat-a": {"fields": {"rig": "web"}}}"#),
        );
        serve.config("[extensions]\nenabled = [\"fake\"]\n");
    });
    eventually("the field", || {
        view_groups(&serve, "rig")
            .iter()
            .any(|(k, g)| k == SEAT && g == "WEB")
    });
    let groups = view_groups(&serve, "rig");
    assert!(
        groups
            .iter()
            .filter(|(k, _)| k != SEAT)
            .all(|(_, g)| g == "-"),
        "{groups:?}"
    );
    let out = serve.cmd().args(["ls", "--view", "rig"]).assert().success();
    let text = String::from_utf8_lossy(&out.get_output().stdout).into_owned();
    assert!(text.lines().next().unwrap().starts_with("RIG "), "{text}");
}

#[test]
fn ls_takes_the_boards_view_filter_status_and_sort() {
    let serve = mixed_serve();
    assert_eq!(
        keys(&serve.rows(&["--status", "q"])),
        ["mini/block:web-ask"]
    );
    assert_eq!(
        keys(&serve.rows(&["--status", "working"])),
        ["mini/block:web-busy"]
    );
    assert_eq!(
        keys(&serve.rows(&["--filter", "host:mini", "--filter", "tests pass"])),
        ["mini/block:web-done"],
        "each filter narrows, and words match the message"
    );
    let hosts = |rows: Vec<serde_json::Value>| -> Vec<String> {
        rows.iter()
            .map(|row| row["host"].as_str().unwrap().to_owned())
            .collect()
    };
    let by_host = hosts(serve.rows(&["--view", "table", "--sort", "host:desc"]));
    assert!(
        by_host.windows(2).all(|pair| pair[0] >= pair[1]),
        "{by_host:?}"
    );
    let grouped = hosts(serve.rows(&["--view", "host"]));
    let mut seen: Vec<&String> = Vec::new();
    for host in &grouped {
        if seen.last() != Some(&host) {
            assert!(!seen.contains(&host), "each host is one group: {grouped:?}");
            seen.push(host);
        }
    }
    let by_session: Vec<(String, String)> = serve
        .rows(&["--view", "session"])
        .iter()
        .map(|row| {
            (
                row["session"].as_str().unwrap().to_owned(),
                row["host"].as_str().unwrap().to_owned(),
            )
        })
        .collect();
    let mut groups: Vec<&(String, String)> = Vec::new();
    for place in &by_session {
        if groups.last() != Some(&place) {
            assert!(
                !groups.contains(&place),
                "each session on a host is one group: {by_session:?}"
            );
            groups.push(place);
        }
    }
    assert!(groups.len() > 1, "{by_session:?}");
    assert!(
        groups.windows(2).all(|pair| pair[0].0 <= pair[1].0),
        "sessions run a to z: {groups:?}"
    );
    for (args, said) in [
        (
            &["--view", "nope"][..],
            "no view named nope; views: status, table, harness, host, session",
        ),
        (&["--status", "x"][..], "no status named x"),
        (&["--sort", "nope"][..], "no column named nope to sort by"),
        (&["--sort", "age:up"][..], "the direction is asc or desc"),
    ] {
        serve
            .cmd()
            .args(["ls", "--json"])
            .args(args)
            .assert()
            .code(2)
            .stderr(
                predicate::str::contains("\"code\":\"USAGE\"").and(predicate::str::contains(said)),
            );
    }
    serve
        .cmd()
        .args(["ls", "--direct", "--view", "table"])
        .assert()
        .code(2);
    serve
        .cmd()
        .args(["ls", "--json", "--filter", "runner?"])
        .assert()
        .success()
        .stdout(predicate::str::contains("mini/block:web-ask"));
    serve
        .cmd()
        .args(["ls", "--json", "--filter", "which: runner"])
        .assert()
        .success()
        .stdout("[]\n")
        .stderr(predicate::str::contains(
            "note: --filter which: runner: no key named which, so it matches as text",
        ));
}

#[test]
fn views_lists_each_view_and_what_it_groups_by() {
    let serve = Serve::new();
    let out = serve
        .cmd()
        .args(["views", "--json"])
        .assert()
        .success()
        .get_output()
        .stdout
        .clone();
    let views: serde_json::Value = serde_json::from_slice(&out).unwrap();
    assert_eq!(
        views,
        serde_json::json!([
            { "name": "status", "group_by": "status" },
            { "name": "table", "group_by": null },
            { "name": "harness", "group_by": "harness" },
            { "name": "host", "group_by": "host" },
            { "name": "session", "group_by": "session" },
        ])
    );
}

#[test]
fn show_says_what_the_card_does_and_reads_the_tail() {
    let serve = mixed_serve();
    let out = serve
        .cmd()
        .args(["show", "mini/block:web-done", "--tail", "2", "--json"])
        .assert()
        .success()
        .get_output()
        .stdout
        .clone();
    let shown: serde_json::Value = serde_json::from_slice(&out).unwrap();
    assert_eq!(shown["where"], "web › main › seat-d");
    assert_eq!(
        shown["msg"], "Tests pass ⏎ All 12 green",
        "the message in full"
    );
    assert_eq!(
        shown["tail"],
        serde_json::json!(["", "Allow Bash: cargo test? (y/n)"]),
        "the pane's last 2 lines"
    );
    let listed = serve.rows(&[]);
    let row = listed
        .iter()
        .find(|r| r["key"] == "mini/block:web-done")
        .unwrap();
    for (key, value) in row.as_object().unwrap() {
        assert_eq!(&shown[key], value, "{key} as ls --json has it");
    }
    serve
        .cmd()
        .args(["show", "mini/block:web-done"])
        .assert()
        .success()
        .stdout(
            predicate::str::starts_with("done · seat-d · ended")
                .and(predicate::str::contains(
                    "\nTests pass\nAll 12 green\n\nwhere    web › main › seat-d\nhost     mini\n",
                ))
                .and(predicate::str::contains("\nkey      mini/block:web-done\n")),
        );
    serve
        .cmd()
        .args(["show", "mini/block:web-ask", "--tail", "2"])
        .assert()
        .success()
        .stdout(
            predicate::str::starts_with("blocked · question · seat-q · waiting").and(
                predicate::str::contains("\n │ Allow Bash: cargo test? (y/n)\n\nwhere "),
            ),
        );
    serve
        .cmd()
        .args(["show", "mini/block:nope", "--json"])
        .assert()
        .code(1)
        .stderr(predicate::str::contains("\"code\":\"NOT_FOUND\""));
    serve.cmd().args(["show", "nope"]).assert().code(2);
}

#[test]
fn seen_all_done_marks_the_unseen_done_rows_its_filters_keep() {
    let serve = mixed_serve();
    let marked = |args: &[&str]| -> serde_json::Value {
        let out = serve
            .cmd()
            .args(["seen", "--all-done", "--json"])
            .args(args)
            .assert()
            .success()
            .get_output()
            .stdout
            .clone();
        serde_json::from_slice::<serde_json::Value>(&out).unwrap()["keys"].clone()
    };
    assert_eq!(marked(&["--host", "local"]), serde_json::json!([]));
    assert_eq!(
        marked(&["--filter", "seat-w"]),
        serde_json::json!([]),
        "not done"
    );
    assert_eq!(
        marked(&["--filter", "host:mini"]),
        serde_json::json!(["mini/block:web-done"])
    );
    let rows = serve.rows(&[]);
    let done = rows
        .iter()
        .find(|r| r["key"] == "mini/block:web-done")
        .unwrap();
    assert_eq!(done["seen"], true);
    assert_eq!(marked(&[]), serde_json::json!([]), "nothing left");
    serve.cmd().args(["seen"]).assert().code(2);
    serve
        .cmd()
        .args(["seen", "--host", "mini", "mini/block:web-done"])
        .assert()
        .code(2)
        .stderr(predicate::str::contains("cannot be used with"));
    serve
        .cmd()
        .args(["seen", "--filter", "x"])
        .assert()
        .code(2)
        .stderr(predicate::str::contains("<KEY>"));
}

/// The fake's tail reply for a pane showing `screen`, a fixture under `screens/`.
fn screen_reply(screen: &str) -> String {
    let text = std::fs::read_to_string(fixture(&format!("screens/{screen}"))).unwrap();
    serde_json::json!({ "ok": true, "text": text, "total": text.len(), "cut": false }).to_string()
}

fn sends(serve: &Serve) -> Vec<serde_json::Value> {
    serve
        .log_lines()
        .iter()
        .filter_map(|line| line.split_once(" --args ").map(|(_, args)| args))
        .filter_map(|args| serde_json::from_str::<serde_json::Value>(args).ok())
        .filter(|args| args.get("action").is_some())
        .collect()
}

/// What `show KEY --json` reads off a pane showing `reply`: its dialog id and options.
fn shown_screen(serve: &Serve, key: &str, reply: &str) -> serde_json::Value {
    let out = serve
        .cmd()
        .env("FAKE_REX_TAIL_REPLY", reply)
        .args(["show", key, "--json"])
        .assert()
        .success()
        .get_output()
        .stdout
        .clone();
    serde_json::from_slice(&out).unwrap()
}

fn dialog_of(serve: &Serve, key: &str, reply: &str) -> String {
    shown_screen(serve, key, reply)["dialog"]
        .as_str()
        .unwrap()
        .to_owned()
}

#[test]
fn answer_picks_an_option_only_after_the_boards_checks() {
    let serve = mixed_serve();
    let key = "mini/block:web-ask";
    let screen = screen_reply("claude-permission.txt");
    let shown = shown_screen(&serve, key, &screen);
    assert_eq!(
        shown["options"][1],
        serde_json::json!({ "digit": 2, "label": "Yes, and always allow access to /work/project from this project", "lasting": true })
    );
    let id = shown["dialog"].as_str().unwrap().to_owned();
    assert_eq!(id.len(), 12, "{id}");
    let answer = |args: &[&str]| {
        let mut cmd = serve.cmd();
        cmd.env("FAKE_REX_TAIL_REPLY", &screen)
            .args(["answer", key, "--json", "--dialog", &id])
            .args(args);
        cmd
    };
    let refused = |args: &[&str], why: &str, step: &str| {
        answer(args)
            .assert()
            .code(1)
            .stderr(
                predicate::str::contains("\"code\":\"REFUSED\"").and(predicate::str::contains(why)),
            )
            .stderr(predicate::str::contains(step));
    };
    refused(
        &["--pick", "7"],
        "there is no option 7; nothing sent; options: 1 Yes · 2 Yes, and always",
        &format!("rexboard answer {key} --pick 1 --dialog {id}"),
    );
    answer(&["--pick", "7"])
        .assert()
        .stderr(predicate::str::contains(
            "\"options\":[{\"digit\":1,\"label\":\"Yes\",\"lasting\":false}",
        ));
    refused(
        &["--pick", "2"],
        "option 2 (Yes, and always allow access to /work/project from this project) grants something for later; add --confirm",
        &format!("rexboard answer {key} --pick 2 --confirm --dialog {id}"),
    );
    refused(
        &["--text", "hi"],
        "a dialog is up and takes no text; pick a number; nothing sent; options: 1 Yes",
        &format!("rexboard answer {key} --pick 1 --dialog {id}"),
    );
    refused(
        &["--pick", "1", "--expect", "blocked:permission"],
        "mini/block:web-ask is blocked:question, not blocked:permission; nothing sent",
        &format!("\"next_steps\":[\"rexboard show {key}\"]"),
    );
    assert!(sends(&serve).is_empty(), "no refusal reached send.lua");
    answer(&["--pick", "1", "--text", "x"]).assert().code(2);
    answer(&[]).assert().code(2);
    answer(&["--pick", "0"]).assert().code(2);
    serve
        .cmd()
        .args(["answer", key, "--pick", "1"])
        .assert()
        .code(2)
        .stderr(predicate::str::contains("--dialog <ID>"));
    let out = answer(&["--pick", "1", "--expect", "blocked:question"])
        .assert()
        .success()
        .get_output()
        .stdout
        .clone();
    assert_eq!(
        serde_json::from_slice::<serde_json::Value>(&out).unwrap(),
        serde_json::json!({ "ok": true, "key": key, "sent": { "pick": 1, "label": "Yes" } })
    );
    let sent = sends(&serve);
    assert_eq!(sent.len(), 1);
    assert_eq!(
        sent[0]["action"],
        serde_json::json!({ "pick": "1" }),
        "a digit, no Enter"
    );
    assert_eq!(sent[0]["block_id"], "block:web-ask");
    assert_eq!(sent[0]["expect"]["state"], "blocked");
    assert_eq!(sent[0]["expect"]["kind"], "question");
    assert!(
        sent[0]["expect"]["fingerprint"]
            .as_str()
            .unwrap()
            .contains("Do you want to proceed?"),
        "the whole dialog is checked again on the pane"
    );
    assert!(
        serve
            .log_lines()
            .iter()
            .any(|l| l.starts_with("-S mini do -")),
        "sent on the row's host"
    );
    let row = serve
        .rows(&[])
        .into_iter()
        .find(|r| r["key"] == key)
        .unwrap();
    assert_eq!(row["seen"], true, "a reply marks it seen, as on the board");
    answer(&["--pick", "2", "--confirm"]).assert().success();
    answer(&["--pick", "1"])
        .env(
            "FAKE_REX_SEND_REPLY",
            r#"{"ok":false,"code":"prompt_changed"}"#,
        )
        .assert()
        .code(1)
        .stderr(predicate::str::contains(
            "the screen changed since it was read; nothing sent",
        ))
        .stderr(predicate::str::contains(format!(
            "rexboard show {key} --json"
        )));
}

#[test]
fn answer_goes_only_to_the_dialog_its_caller_read() {
    let serve = mixed_serve();
    let key = "mini/block:web-ask";
    let first = screen_reply("claude-permission.txt");
    let id = dialog_of(&serve, key, &first);
    let fixture = std::fs::read_to_string(fixture("screens/claude-permission.txt")).unwrap();
    let next = fixture.replace("touch zz-probe-file-2", "rm -rf build");
    assert_ne!(next, fixture);
    let second = serde_json::json!({ "ok": true, "text": next, "total": next.len(), "cut": false })
        .to_string();
    let other = shown_screen(&serve, key, &second);
    assert_eq!(
        other["options"],
        shown_screen(&serve, key, &first)["options"],
        "the same options"
    );
    assert_ne!(other["dialog"], id, "another dialog, another id");
    for args in [&["--pick", "1"][..], &["--pick", "2", "--confirm"][..]] {
        serve
            .cmd()
            .env("FAKE_REX_TAIL_REPLY", &second)
            .args([
                "answer",
                key,
                "--dialog",
                &id,
                "--expect",
                "blocked:question",
                "--json",
            ])
            .args(args)
            .assert()
            .code(1)
            .stderr(predicate::str::contains(
                "the dialog changed since you read it; nothing sent",
            ))
            .stderr(predicate::str::contains(format!(
                "rexboard show {key} --json"
            )));
    }
    assert!(sends(&serve).is_empty(), "send.lua never ran");
}

#[test]
fn answer_text_goes_only_to_an_empty_input_line() {
    let serve = mixed_serve();
    let key = "mini/block:web-done";
    let idle = screen_reply("claude-idle.txt");
    let id = dialog_of(&serve, key, &idle);
    let answer = |reply: &str, text: &str| {
        let mut cmd = serve.cmd();
        cmd.env("FAKE_REX_TAIL_REPLY", reply)
            .args(["answer", key, "--dialog", &id, "--text", text]);
        cmd
    };
    answer(&idle, "run the tests")
        .assert()
        .success()
        .stdout("sent \"run the tests\" to web › main › seat-d on mini\n");
    assert_eq!(
        sends(&serve)[0]["action"],
        serde_json::json!({ "text": "run the tests" })
    );
    answer(&idle, "  ").assert().code(2);
    answer(&screen_reply("claude-permission.txt"), "run the tests")
        .assert()
        .code(1)
        .stderr(predicate::str::contains(
            "the dialog changed since you read it",
        ));
    answer(&idle, "x")
        .env("REX_BLOCK", "block:web-done")
        .assert()
        .success();
    serve
        .cmd()
        .args([
            "answer",
            "mini/block:nope",
            "--text",
            "x",
            "--dialog",
            &id,
            "--json",
        ])
        .assert()
        .code(1)
        .stderr(predicate::str::contains("\"code\":\"NOT_FOUND\""));
}

#[test]
fn a_newer_report_changes_an_input_lines_id_but_not_a_dialogs() {
    let serve = mixed_serve();
    let (idle, ask) = ("mini/block:web-done", "mini/block:web-ask");
    let prompt = screen_reply("claude-idle.txt");
    let dialog = screen_reply("claude-permission.txt");
    let (prompt_id, dialog_id) = (
        dialog_of(&serve, idle, &prompt),
        dialog_of(&serve, ask, &dialog),
    );
    serve.cmd().args(["serve", "--stop"]).assert().success();
    let observer = mini_mixed(&serve);
    let later = std::fs::read_to_string(&observer)
        .unwrap()
        .replace("2026-01-01T00:00:00Z", "2026-01-01T00:05:00Z");
    std::fs::write(&observer, later).unwrap();
    serve_mini(&serve, &observer);
    serve
        .cmd()
        .env("FAKE_REX_TAIL_REPLY", &prompt)
        .args([
            "answer",
            idle,
            "--dialog",
            &prompt_id,
            "--text",
            "run the tests",
        ])
        .assert()
        .code(1)
        .stderr(predicate::str::contains(
            "the input line changed since you read it; nothing sent",
        ));
    assert!(
        sends(&serve).is_empty(),
        "a newer turn's prompt is not the one read"
    );
    assert_ne!(dialog_of(&serve, idle, &prompt), prompt_id);
    assert_eq!(
        dialog_of(&serve, ask, &dialog),
        dialog_id,
        "a second report of the same dialog keeps its id"
    );
}

#[test]
fn show_prints_the_row_when_its_screen_cannot_be_read() {
    let serve = mixed_serve();
    let failing = r#"{"ok":false,"step":"blob_read","error":"timeout"}"#;
    let shown = shown_screen(&serve, "mini/block:web-ask", failing);
    assert_eq!(shown["key"], "mini/block:web-ask");
    assert_eq!(shown["dialog"], serde_json::Value::Null);
    assert_eq!(shown["options"], serde_json::json!([]));
    assert!(
        shown["screen_error"].as_str().unwrap().contains("timeout"),
        "{shown}"
    );
    serve
        .cmd()
        .env("FAKE_REX_TAIL_REPLY", failing)
        .args(["show", "mini/block:web-ask", "--tail", "5", "--json"])
        .assert()
        .code(1)
        .stderr(predicate::str::contains("\"code\":\"REX\""));
}

#[test]
fn close_asks_on_a_terminal_and_needs_yes_without_one() {
    let serve = mixed_serve();
    serve
        .cmd()
        .args(["close", "mini/block:web-ask", "--json"])
        .assert()
        .code(2)
        .stderr(
            predicate::str::contains("\"code\":\"USAGE\"")
                .and(predicate::str::contains(
                    "close web › main › seat-q on mini, ending claude (blocked · question)? Without a terminal to ask on, --yes closes it",
                ))
                .and(predicate::str::contains("rexboard close mini/block:web-ask --yes")),
        );
    assert!(
        !serve.log_lines().iter().any(|l| l.contains("block close")),
        "nothing closed"
    );
    serve
        .cmd()
        .args(["close", "mini/block:web-ask", "--yes", "--json"])
        .assert()
        .success()
        .stdout("{\"ok\":true,\"key\":\"mini/block:web-ask\",\"closed\":true}\n");
    assert!(
        serve
            .log_lines()
            .iter()
            .any(|l| l == "-S mini block close block:web-ask"),
        "{:?}",
        serve.log_lines()
    );
    serve
        .cmd()
        .env("FAKE_REX_CLOSE_STDERR", "error: block not found")
        .args(["close", "mini/block:web-done", "--yes"])
        .assert()
        .code(1)
        .stderr(predicate::str::contains(
            "close failed: error: block not found",
        ));
    serve
        .cmd()
        .env("TMUX", "/tmp/tmux-501/default,1,0")
        .env("REX_BLOCK", "block:web-ask")
        .args(["close", "local/block:api-seat-a", "--yes", "--json"])
        .assert()
        .code(1)
        .stderr(predicate::str::contains(
            "you are inside tmux and this pane runs tmux, so it may be the one you are in; it stays open",
        ))
        .stderr(predicate::str::contains("\"next_steps\":[]"));
    assert!(
        !serve
            .log_lines()
            .iter()
            .any(|l| l.contains("block close block:api-seat-a")),
        "nothing closed"
    );
    serve
        .cmd()
        .env_remove("TMUX")
        .args(["close", "local/block:api-seat-a", "--yes"])
        .assert()
        .success();
}

#[test]
fn a_wrapped_tmux_pane_is_protected_on_close_and_not_answered() {
    let serve = Serve::new();
    let snapshot = serde_json::json!({ "v": 1, "type": "snapshot", "rex_version": "0.0.1-test",
        "sessions": [{ "session_id": "session:api", "label": "api", "windows": [{
            "window_id": "window:main", "label": "main", "blocks": [
                { "block_id": "block:api-wrapped", "label": "seat-w", "title": "seat-w@demo",
                  "process": { "name": "bash", "argv0": "/bin/sh", "pid": 4242 }, "records": {} },
                { "block_id": "block:api-wrapped-seat", "label": "seat-x", "title": "seat-x@demo",
                  "process": { "name": "bash", "argv0": "/bin/sh", "pid": 4243 },
                  "records": [{ "state": "blocked", "kind": "permission", "app": "claude-code",
                                "updated_at": "2026-01-01T00:00:00Z" }] }
            ] }] }] });
    let path = serve.dir.path().join("observer-studio-wrapped.ndjson");
    std::fs::write(&path, format!("{snapshot}\n")).unwrap();
    serve
        .cmd()
        .env("FAKE_REX_OBSERVER_studio", &path)
        .args(["serve"])
        .assert()
        .success();
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    while serve.rows(&["--all", "--host", "local"]).len() < 2 {
        assert!(std::time::Instant::now() < deadline, "the row never came");
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
    let rows = serve.rows(&["--all", "--host", "local"]);
    assert_eq!(
        row(&rows, "local/block:api-wrapped")["source"],
        "inferred",
        "no status record"
    );
    serve
        .cmd()
        .args([
            "answer",
            "local/block:api-wrapped-seat",
            "--pick",
            "1",
            "--dialog",
            "x",
            "--json",
        ])
        .assert()
        .code(1)
        .stderr(
            predicate::str::contains("cannot be answered from rexboard yet; nothing sent").and(
                predicate::str::contains("rexboard jump local/block:api-wrapped-seat"),
            ),
        );
    serve
        .cmd()
        .env("TMUX", "/tmp/tmux-501/default,1,0")
        .env("REX_BLOCK", "block:other")
        .args(["close", "local/block:api-wrapped", "--yes", "--json"])
        .assert()
        .code(1)
        .stderr(predicate::str::contains(
            "you are inside tmux and this pane runs tmux, so it may be the one you are in; it stays open",
        ));
    serve
        .cmd()
        .env_remove("TMUX")
        .args(["close", "local/block:api-wrapped", "--json"])
        .assert()
        .code(2)
        .stderr(predicate::str::contains("(tmux keeps running)"));
}

#[test]
fn hosts_says_each_hosts_state_rows_and_why_it_is_down() {
    let up = mixed_serve();
    let out = up
        .cmd()
        .args(["hosts", "--json"])
        .assert()
        .success()
        .get_output()
        .stdout
        .clone();
    let hosts: serde_json::Value = serde_json::from_slice(&out).unwrap();
    assert_eq!(
        hosts,
        serde_json::json!([
            { "host": "local", "state": "up", "rows": 1, "error": null },
            { "host": "mini", "state": "up", "rows": 3, "error": null },
        ])
    );
    up.cmd()
        .args(["hosts"])
        .assert()
        .success()
        .stdout(predicate::str::starts_with(
            "HOST   STATE     ROWS  ERROR\nlocal  up           1  -\n",
        ));
    let down = Serve::new();
    down.cmd()
        .envs([
            ("FAKE_REX_EXIT_AFTER", "0"),
            (
                "FAKE_REX_STDERR",
                &format!("observer.lua:3: boom {}", "x".repeat(2000)),
            ),
        ])
        .args(["serve"])
        .assert()
        .success();
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    loop {
        let out = down
            .cmd()
            .args(["hosts", "--json"])
            .assert()
            .success()
            .get_output()
            .stdout
            .clone();
        let hosts: serde_json::Value = serde_json::from_slice(&out).unwrap();
        let local = hosts
            .as_array()
            .unwrap()
            .iter()
            .find(|h| h["host"] == "local")
            .unwrap();
        if local["state"] == "down" {
            let error = local["error"].as_str().unwrap();
            assert!(
                error.starts_with("observer exited (exit status: 1): observer.lua:3: boom x"),
                "{error}"
            );
            assert_eq!(error.chars().count(), 500, "a long stderr line is cut");
            break;
        }
        assert!(std::time::Instant::now() < deadline, "{hosts}");
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
}

#[test]
fn usage_keeps_the_last_turn_by_pane_and_passes_the_json_on() {
    let serve = Serve::new();
    let line = std::fs::read_to_string(fixture("harness/usage/claude-statusline.json")).unwrap();
    let usage = |name: &str| serve.file(&format!("usage/{name}.json"));
    serve
        .cmd()
        .env_remove("TMUX")
        .env("REX_BLOCK", "block:01a1")
        .args(["usage", "claude"])
        .write_stdin(line.clone())
        .assert()
        .success()
        .stdout("");
    let kept: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(usage("block-01a1")).unwrap()).unwrap();
    assert_eq!(kept["key"], "block:01a1");
    assert_eq!(kept["harness"], "claude-code");
    assert_eq!(kept["model"], "Opus 5.5");
    assert_eq!(kept["ctx_pct"], 7);
    assert_eq!(kept["tok"], 67910);
    serve
        .cmd()
        .env("TMUX", "/tmp/tmux-501/seats,1234,0")
        .env("TMUX_PANE", "%7")
        .env("REX_BLOCK", "block:the-servers-pane")
        .args(["usage", "claude-code", "--", "cat"])
        .write_stdin(line.clone())
        .assert()
        .success()
        .stdout(line.clone());
    assert!(
        usage("tmux-seats-1234--7").exists(),
        "inside tmux, keyed by its server and pane"
    );
    assert!(!usage("block-the-servers-pane").exists());
    serve
        .cmd()
        .env_remove("TMUX")
        .env("REX_BLOCK", "block:01a2")
        .args([
            "usage",
            "codex",
            "--",
            "sh",
            "-c",
            "cat >/dev/null; echo mine; exit 3",
        ])
        .write_stdin("not json")
        .assert()
        .code(3)
        .stdout("mine\n");
    assert!(
        !usage("block-01a2").exists(),
        "nothing readable, nothing kept"
    );
    serve
        .cmd()
        .args(["usage", "nope"])
        .write_stdin("{}")
        .assert()
        .success()
        .stderr(predicate::str::contains(
            "harnesses: claude, codex, pi, grok",
        ));
}

#[test]
fn serve_keeps_a_local_panes_usage_while_it_lives_and_removes_a_gone_panes_file() {
    let serve = Serve::new();
    serve.rows(&[]);
    let dir = serve.file("usage");
    std::fs::create_dir_all(&dir).unwrap();
    let path = |key: &str| dir.join(format!("{}.json", key.replace(':', "-")));
    let half_hour_ago = std::time::SystemTime::now() - std::time::Duration::from_secs(30 * 60);
    let keep = |key: &str| {
        std::fs::write(
            path(key),
            serde_json::json!({
                "key": key, "ts": "2020-01-01T00:00:00.000Z", "harness": "claude-code",
                "model": "Opus 5.5", "ctx_pct": 82, "tok": 820000,
            })
            .to_string(),
        )
        .unwrap();
        std::fs::File::options()
            .write(true)
            .open(path(key))
            .unwrap()
            .set_modified(half_hour_ago)
            .unwrap();
    };
    keep("block:api-seat-a");
    keep("block:web-seat-b");
    keep("block:closed-pane");
    eventually_within("the local pane's usage, idle half an hour", 30, || {
        row(&serve.rows(&[]), SEAT)["usage"]
            == serde_json::json!({ "model": "Opus 5.5", "ctx_pct": 82, "tok": 820000 })
    });
    assert!(
        row(&serve.rows(&[]), "mini/block:web-seat-b")["usage"].is_null(),
        "a file on this host says nothing of mini's panes"
    );
    eventually_within("the files no local pane names to go", 30, || {
        !path("block:closed-pane").exists() && !path("block:web-seat-b").exists()
    });
    assert!(path("block:api-seat-a").exists(), "a live pane's stays");
}

#[test]
fn a_remote_rows_usage_comes_from_its_usage_record_and_a_local_file_wins_for_a_local_row() {
    let serve = Serve::new();
    serve.config("[models]\nremote = \"alias-r\"\n");
    let report = |model: &str, ctx: u32| {
        format!(
            r#"{{"v":1,"m":"{model}","e":"xhigh","c":{ctx},"t":{}}}"#,
            ctx * 1000
        )
    };
    let block = |id: &str, usage: &str| {
        serde_json::json!({ "block_id": id, "label": id.trim_start_matches("block:"),
            "title": "", "process": { "name": "2.1.0" },
            "records": [
                { "state": "working", "app": "claude-code", "updated_at": "2026-01-01T00:00:00Z" },
                { "id": "usage", "state": "done", "app": "claude-code", "msg": usage,
                  "updated_at": "2026-01-01T00:00:01Z" } ] })
    };
    let observer = |name: &str, host: &str, blocks: Vec<serde_json::Value>| {
        let snapshot = serde_json::json!({ "v": 1, "type": "snapshot", "rex_version": "0.0.1-test",
            "sessions": [{ "session_id": format!("session:{host}"), "label": host, "windows": [
                { "window_id": format!("window:{host}"), "label": "main", "blocks": blocks }] }] });
        let path = serve.dir.path().join(name);
        std::fs::write(&path, format!("{snapshot}\n")).unwrap();
        path
    };
    let studio = observer(
        "observer-studio-usage.ndjson",
        "api",
        vec![
            block("block:api-file", &report("record", 1)),
            block("block:api-record", &report("local-record", 2)),
        ],
    );
    let mini = observer(
        "observer-mini-usage.ndjson",
        "web",
        vec![
            block("block:web-remote", &report("remote", 3)),
            block("block:web-garbage", "not json"),
        ],
    );
    let dir = serve.file("usage");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(
        dir.join("block-api-file.json"),
        serde_json::json!({ "key": "block:api-file", "ts": "2020-01-01T00:00:00.000Z",
            "harness": "claude-code", "model": "file", "ctx_pct": 90 })
        .to_string(),
    )
    .unwrap();
    let rows = || {
        let out = serve
            .cmd()
            .env("FAKE_REX_OBSERVER_studio", &studio)
            .env("FAKE_REX_OBSERVER_mini", &mini)
            .args(["ls", "--json"])
            .assert()
            .success()
            .get_output()
            .stdout
            .clone();
        serde_json::from_slice::<Vec<serde_json::Value>>(&out).unwrap()
    };
    let usage = |rows: &[serde_json::Value], key: &str| {
        rows.iter()
            .find(|r| r["key"] == key)
            .map(|r| r["usage"].clone())
    };
    eventually_within("the remote row's usage", 30, || {
        usage(&rows(), "mini/block:web-remote").is_some_and(|u| !u.is_null())
    });
    let all = rows();
    assert_eq!(
        usage(&all, "mini/block:web-remote"),
        Some(serde_json::json!({
            "model": "remote", "model_display": "alias-r", "effort": "xhigh",
            "ctx_pct": 3, "tok": 3000,
        })),
        "a remote row has what its host's hook told Rex, and the alias [models] gives its model"
    );
    eventually_within("the local file's usage", 30, || {
        usage(&rows(), "local/block:api-file")
            == Some(serde_json::json!({ "model": "file", "ctx_pct": 90 }))
    });
    assert_eq!(
        usage(&all, "local/block:api-record"),
        Some(serde_json::json!({
            "model": "local-record", "effort": "xhigh", "ctx_pct": 2, "tok": 2000,
        })),
        "a local row with no file uses the record"
    );
    assert_eq!(
        usage(&all, "mini/block:web-garbage"),
        Some(serde_json::Value::Null),
        "a record that is not a report says nothing"
    );
}

/// Runs `ext run --yes` as a real process, interrupts it with `signal` once the action has
/// started, and says what became of the action: the CLI's exit code and stderr, and whether the
/// action got to write its marker after the CLI was gone.
fn interrupted(signal: libc::c_int) -> (Option<i32>, String, bool, bool) {
    use std::io::Read;
    let serve = Serve::new();
    let (ran, rows) = acting(
        &serve,
        "echo $$ > pid.tmp\nmv pid.tmp pid\nsleep 2\necho late > marker",
        "timeout = 30\n",
    );
    let mut child = std::process::Command::new(env!("CARGO_BIN_EXE_rexboard"))
        .env_remove("XDG_RUNTIME_DIR")
        .envs(serve.envs())
        .args([
            "ext",
            "run",
            "acts",
            "send",
            "mini/seat-a",
            "--text",
            "hi",
            "--yes",
            "--rows",
        ])
        .arg(&rows)
        .stderr(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    let dir = ran.parent().unwrap().to_owned();
    eventually("the action to start", || dir.join("pid").exists());
    let action: i32 = std::fs::read_to_string(dir.join("pid"))
        .unwrap()
        .trim()
        .parse()
        .unwrap();
    unsafe { libc::kill(child.id() as i32, signal) };
    let started = std::time::Instant::now();
    let status = child.wait().unwrap();
    let quick = started.elapsed() < std::time::Duration::from_secs(2);
    let mut err = String::new();
    child
        .stderr
        .take()
        .unwrap()
        .read_to_string(&mut err)
        .unwrap();
    std::thread::sleep(std::time::Duration::from_millis(2600));
    let alive = unsafe { libc::kill(action, 0) } == 0;
    (
        status.code().filter(|_| quick),
        err,
        dir.join("marker").exists(),
        alive,
    )
}

#[test]
fn ctrl_c_stops_the_action_the_cli_started_and_what_it_started() {
    let (code, err, marker, alive) = interrupted(libc::SIGINT);
    assert_eq!(code, Some(1), "{err}");
    assert!(
        err.contains("Send message failed: interrupted and was stopped"),
        "{err}"
    );
    assert!(!marker, "the action wrote after the CLI was interrupted");
    assert!(!alive, "the action outlived the CLI");
}

#[test]
fn a_term_signal_stops_the_action_the_cli_started_too() {
    let (code, err, marker, alive) = interrupted(libc::SIGTERM);
    assert_eq!(code, Some(1), "{err}");
    assert!(!marker && !alive, "the action outlived the CLI: {err}");
}

/// `ext test` on `acts` against its rows file, whose adapter answers `answer`.
fn ext_test_acts(serve: &Serve, rows: &std::path::Path, json: bool) -> std::process::Output {
    let mut cmd = serve.cmd();
    cmd.args(["ext", "test", "acts", "--rows"]).arg(rows);
    if json {
        cmd.arg("--json");
    }
    cmd.output().unwrap()
}

const SEAT_ANSWER: &str = r#"{"mini/seat-a": {"fields": {"session": "api-lead"}}}"#;

#[test]
fn ext_test_passes_an_action_that_could_run_and_does_not_run_it() {
    let serve = Serve::new();
    let (ran, rows) = acting_with(
        &serve,
        "",
        "",
        "when = [\"session\"]\n",
        &answers(SEAT_ANSWER),
    );
    let out = ext_test_acts(&serve, &rows, false);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(String::from_utf8_lossy(&out.stdout).contains("actions: send"));
    assert!(!ran.exists(), "ext test never runs an action");
}

#[test]
fn ext_test_fails_for_an_action_program_that_is_missing_or_not_executable() {
    use std::os::unix::fs::PermissionsExt;
    for broken in ["missing", "plain file"] {
        let serve = Serve::new();
        let (ran, rows) = acting_with(
            &serve,
            "",
            "",
            "when = [\"session\"]\n",
            &answers(SEAT_ANSWER),
        );
        let program = ran.parent().unwrap().join("send");
        if broken == "missing" {
            std::fs::remove_file(&program).unwrap();
        } else {
            std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o644)).unwrap();
        }
        let out = ext_test_acts(&serve, &rows, false);
        assert_eq!(out.status.code(), Some(1), "{broken}");
        let (stdout, stderr) = (
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr),
        );
        assert!(
            stdout.contains("problem: action send: ")
                && stdout.contains("is not an executable file"),
            "{broken}: {stdout}"
        );
        assert!(
            stderr.contains("acts's actions have 1 problem"),
            "{broken}: {stderr}"
        );
        let json: serde_json::Value =
            serde_json::from_slice(&ext_test_acts(&serve, &rows, true).stdout).unwrap();
        assert_eq!(json["ok"], false, "{broken}");
        assert!(
            json["problems"][0]
                .as_str()
                .unwrap()
                .contains("not an executable file")
        );
        assert!(!ran.exists());
    }
}

#[test]
fn ext_test_fails_for_a_placeholder_no_row_can_fill() {
    let serve = Serve::new();
    let (ran, rows) = acting_with(&serve, "", "", "", &answers("{}"));
    let out = ext_test_acts(&serve, &rows, false);
    assert_eq!(out.status.code(), Some(1));
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(
        stdout.contains("problem: action send: on mini/seat-a: this row has no session"),
        "{stdout}"
    );
    assert!(!ran.exists());
}

#[test]
fn ext_test_says_when_no_row_has_what_an_action_needs_and_still_passes() {
    let serve = Serve::new();
    let (_, rows) = acting_with(&serve, "", "", "when = [\"session\"]\n", &answers("{}"));
    let out = ext_test_acts(&serve, &rows, false);
    assert!(out.status.success());
    assert!(
        String::from_utf8_lossy(&out.stderr)
            .contains("note: no row has session to check action send against")
    );
}

#[test]
fn an_action_with_the_smallest_cap_passes_ext_test_and_runs() {
    let serve = Serve::new();
    let (ran, rows) = acting_with(
        &serve,
        "",
        "max = 1\n",
        "when = [\"session\"]\n",
        &answers(SEAT_ANSWER),
    );
    let out = ext_test_acts(&serve, &rows, false);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stdout)
    );
    ext_run(&serve, &rows, &["--text", "y", "--yes"]).success();
    assert!(ran.exists());
    ext_run(&serve, &rows, &["--text", "yy", "--yes"])
        .code(1)
        .stderr(predicate::str::contains(
            "the text is 2 bytes; the most is 1",
        ));
}

#[test]
fn a_program_path_is_the_extensions_not_the_callers_in_ext_test_and_ext_run() {
    let serve = Serve::new();
    let (ran, rows) = acting_with(
        &serve,
        "",
        "",
        "when = [\"session\"]\n",
        &answers(SEAT_ANSWER),
    );
    let dir = ran.parent().unwrap();
    std::fs::create_dir(dir.join("bin")).unwrap();
    std::fs::rename(dir.join("send"), dir.join("bin/send")).unwrap();
    let manifest = std::fs::read_to_string(dir.join("extension.toml")).unwrap();
    std::fs::write(
        dir.join("extension.toml"),
        manifest.replace("\"./send\"", "\"bin/send\""),
    )
    .unwrap();
    let out = ext_test_acts(&serve, &rows, false);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stdout)
    );
    ext_run(&serve, &rows, &["--text", "hi", "--yes"]).success();
    assert!(
        ran.exists(),
        "ext run started bin/send from the extension's directory"
    );
}

fn favorite_in_build(serve: &Serve, pane: &str) {
    let reply = ask(
        serve,
        serde_json::json!({"cmd": "favorite", "host": "mini", "session": "web", "tab": "build", "pane": pane, "on": true}),
    );
    assert_eq!(reply["favorite"], true, "{reply}");
}

/// A serve whose only host, mini, has these `(block, label)` panes in one tab of session `web`.
fn panes_serve(panes: &[(&str, &str)]) -> Serve {
    let serve = Serve::new();
    std::fs::write(
        serve.dir.path().join("observer-studio-quiet.ndjson"),
        "{\"v\":1,\"type\":\"snapshot\",\"rex_version\":\"0.0.1-test\",\"sessions\":[]}\n",
    )
    .unwrap();
    let blocks: Vec<_> = panes
        .iter()
        .map(|(id, label)| {
            serde_json::json!({ "block_id": id, "label": label, "title": "", "process": {},
            "records": [{ "state": "done", "app": "claude-code", "msg": "ok",
                          "updated_at": "2026-01-01T00:10:00Z" }] })
        })
        .collect();
    let snapshot = serde_json::json!({ "v": 1, "type": "snapshot", "rex_version": "0.0.1-test",
        "sessions": [{ "session_id": "session:web", "label": "web", "windows": [
            { "window_id": "window:web-a", "label": "build", "blocks": blocks }] }] });
    std::fs::write(
        serve.dir.path().join("observer-mini-needing.ndjson"),
        format!("{snapshot}\n"),
    )
    .unwrap();
    eventually("mini's rows", || serve.needing_rows().len() == panes.len());
    serve
}

impl Serve {
    /// `rexboard mark ARGS`, run in the pane `block` (REX_BLOCK) when given.
    fn mark(&self, block: Option<&str>, args: &[&str]) -> assert_cmd::assert::Assert {
        let mut cmd = self.needing_cmd();
        if let Some(block) = block {
            cmd.env("REX_BLOCK", block);
        }
        cmd.arg("--json").arg("mark").args(args).assert()
    }

    /// `mark ls --json`, as an array of `{letter, ...}`.
    fn letters(&self) -> Vec<serde_json::Value> {
        let out = self
            .mark(None, &["ls"])
            .success()
            .get_output()
            .stdout
            .clone();
        serde_json::from_slice(&out).unwrap()
    }

    fn held(&self, letter: &str) -> Option<String> {
        self.letters()
            .iter()
            .find(|entry| entry["letter"] == letter)
            .and_then(|entry| entry["key"].as_str().map(str::to_owned))
    }
}

#[test]
fn mark_set_gives_the_pane_it_runs_in_a_letter_kept_by_labels_across_a_restart() {
    let serve = needing();
    serve
        .mark(Some("block:seat-old"), &["set", "a"])
        .success()
        .stdout(predicate::str::contains(r#""letter":"a""#));
    assert_eq!(serve.held("a").as_deref(), Some(OLD));
    let file = std::fs::read_to_string(serve.file("letters.json")).unwrap();
    assert!(
        file.contains("seat-old") && file.contains("build"),
        "{file}"
    );
    assert!(
        !file.contains("block:"),
        "labels, not a block id that Rex hands out again: {file}"
    );
    let rows = serve.needing_rows();
    let old = row(&rows, OLD);
    assert_eq!(old["letter"], "a", "{old}");
    assert_eq!(old["marked"], true);
    assert_eq!(old["marked_by"], serde_json::json!(["letter"]));
    assert_eq!(row(&rows, NEW)["marked"], false);
    serve.cmd().args(["serve", "--stop"]).assert().success();
    eventually("the letter after a restart", || {
        serve.held("a").as_deref() == Some(OLD)
    });
}

#[test]
fn mark_set_takes_a_key_and_only_a_to_z() {
    let serve = needing();
    serve.mark(None, &["set", "b", "--key", NEW]).success();
    assert_eq!(serve.held("b").as_deref(), Some(NEW));
    for bad in ["A", "ab", "1", "-", ""] {
        serve
            .mark(Some("block:seat-old"), &["set", bad])
            .code(2)
            .stderr(predicate::str::contains("a letter from a to z"));
    }
    serve
        .mark(None, &["set", "c"])
        .code(2)
        .stderr(predicate::str::contains("REX_BLOCK"));
    serve
        .mark(None, &["set", "c", "--key", "mini/block:nope"])
        .code(1)
        .stderr(predicate::str::contains("no pane mini/block:nope"));
}

#[test]
fn a_letter_set_again_moves_to_the_new_pane_and_a_pane_holds_one_letter() {
    let serve = needing();
    serve.mark(Some("block:seat-old"), &["set", "a"]).success();
    serve.mark(Some("block:seat-new"), &["set", "a"]).success();
    assert_eq!(serve.held("a").as_deref(), Some(NEW), "it moved, as in vim");
    assert_eq!(serve.letters().len(), 1);
    assert_eq!(row(&serve.needing_rows(), OLD)["marked"], false);
    serve.mark(Some("block:seat-new"), &["set", "b"]).success();
    assert_eq!(serve.held("a"), None, "the pane's letter is now b");
    assert_eq!(serve.held("b").as_deref(), Some(NEW));
    assert_eq!(row(&serve.needing_rows(), NEW)["letter"], "b");
}

#[test]
fn mark_clear_frees_a_letter_and_one_nobody_holds_is_not_found() {
    let serve = needing();
    serve.mark(Some("block:seat-old"), &["set", "a"]).success();
    serve.mark(None, &["clear", "a"]).success();
    assert!(serve.letters().is_empty());
    assert_eq!(row(&serve.needing_rows(), OLD)["marked"], false);
    serve
        .mark(None, &["clear", "a"])
        .code(1)
        .stderr(predicate::str::contains(
            "no pane holds mark a · rexboard mark ls",
        ));
}

#[test]
fn mark_ls_lists_each_letter_with_its_labels_and_says_when_its_pane_is_not_on_the_board() {
    let serve = needing();
    let dir = serve.file("letters.json");
    std::fs::create_dir_all(dir.parent().unwrap()).unwrap();
    std::fs::write(
        &dir,
        r#"{"letters":[{"letter":"z","host":"mini","session":"web","tab":"build","pane":"closed","seen":4102444800}]}"#,
    )
    .unwrap();
    serve.cmd().args(["serve", "--stop"]).assert().success();
    serve.mark(Some("block:seat-new"), &["set", "b"]).success();
    serve.mark(Some("block:seat-old"), &["set", "a"]).success();
    let letters = serve.letters();
    let names: Vec<_> = letters
        .iter()
        .map(|l| l["letter"].as_str().unwrap())
        .collect();
    assert_eq!(names, ["a", "b", "z"], "in letter order");
    assert_eq!(letters[0]["pane"], "seat-old");
    assert_eq!(letters[0]["on_board"], true);
    assert_eq!(letters[2]["on_board"], false, "{}", letters[2]);
    assert_eq!(letters[2]["key"], serde_json::Value::Null);
    let text = serve.needing_cmd().args(["mark", "ls"]).assert().success();
    let text = String::from_utf8(text.get_output().stdout.clone()).unwrap();
    assert!(text.contains("a  mini › web › build › seat-old"), "{text}");
    assert!(text.contains("not on the board"), "{text}");
}

#[test]
fn a_pane_with_no_label_of_its_own_cannot_hold_a_letter() {
    let serve = panes_serve(&[("block:unnamed", "")]);
    serve
        .mark(Some("block:unnamed"), &["set", "a"])
        .code(2)
        .stderr(predicate::str::contains(
            "this pane has no label of its own; label it in Rex to give it a letter",
        ));
    assert!(!serve.file("letters.json").exists());
}

#[test]
fn panes_that_share_labels_all_show_the_letter_and_jump_goes_to_the_first() {
    let serve = panes_serve(&[("block:one", "seat-a"), ("block:two", "seat-a")]);
    serve.mark(Some("block:two"), &["set", "a"]).success();
    let rows = serve.needing_rows();
    assert!(rows.iter().all(|row| row["letter"] == "a"), "{rows:?}");
    serve.needing_cmd().args(["jump", "@a"]).assert().success();
    assert_eq!(last_jump(&serve).as_deref(), Some("block:one"));
}

#[test]
fn jump_at_a_goes_to_the_pane_holding_the_letter_and_marks_it_seen() {
    let serve = needing();
    serve.mark(Some("block:seat-new"), &["set", "q"]).success();
    serve
        .needing_cmd()
        .args(["jump", "@q"])
        .assert()
        .success()
        .stdout(predicate::str::starts_with("jumped to "));
    assert_eq!(last_jump(&serve).as_deref(), Some("block:seat-new"));
    assert!(seen(&serve, NEW));
    assert!(!seen(&serve, OLD));
    serve
        .needing_cmd()
        .args(["--json", "jump", "@q"])
        .assert()
        .success()
        .stdout(format!("{{\"ok\":true,\"key\":\"{NEW}\"}}\n"));
}

#[test]
fn jump_at_a_says_which_of_the_two_things_is_wrong() {
    let serve = needing();
    serve
        .needing_cmd()
        .args(["jump", "@a"])
        .assert()
        .code(1)
        .stderr("error: no pane holds mark a · rexboard mark ls\nnext: rexboard mark ls\n");
    let file = serve.file("letters.json");
    std::fs::create_dir_all(file.parent().unwrap()).unwrap();
    std::fs::write(
        &file,
        r#"{"letters":[{"letter":"a","host":"mini","session":"web","tab":"build","pane":"closed","seen":4102444800}]}"#,
    )
    .unwrap();
    serve.cmd().args(["serve", "--stop"]).assert().success();
    serve
        .needing_cmd()
        .args(["--json", "jump", "@a"])
        .assert()
        .code(1)
        .stderr(predicate::str::contains("NOT_FOUND"))
        .stderr(predicate::str::contains(
            "mark a's pane is not on the board",
        ));
    serve
        .needing_cmd()
        .args(["jump", "@a"])
        .assert()
        .code(1)
        .stderr(
            "error: mark a's pane is not on the board · rexboard mark ls\nnext: rexboard mark ls\n",
        );
    serve
        .needing_cmd()
        .args(["jump", "@ab"])
        .assert()
        .code(2)
        .stderr(predicate::str::contains("a letter from a to z"));
    assert!(serve.jumps().is_empty(), "nothing was jumped to");
}

#[test]
fn letter_is_a_mark_source_for_ls_the_filter_and_next() {
    let serve = needing();
    serve.mark(Some("block:seat-new"), &["set", "n"]).success();
    serve.mark(Some("block:seat-done"), &["set", "d"]).success();
    favorite_in_build(&serve, "seat-new");
    assert_eq!(
        ls_keys(&serve, &["--marked", "letter"]),
        ["seat-new", "seat-done"]
    );
    assert_eq!(
        ls_keys(&serve, &["--filter", "mark:letter"]),
        ["seat-new", "seat-done"]
    );
    assert_eq!(ls_keys(&serve, &["--marked", "favorite"]), ["seat-new"]);
    assert_eq!(
        row(&serve.needing_rows(), NEW)["marked_by"],
        serde_json::json!(["favorite", "letter"]),
    );
    assert_eq!(
        serve.next(&["--marked", "letter"], None),
        "mini/block:seat-new"
    );
    assert_eq!(
        serve.next(&["--marked", "letter"], None),
        "mini/block:seat-done"
    );
    assert_eq!(
        serve.next(&["--marked", "letter"], None),
        "mini/block:seat-new",
        "round again"
    );
}

#[test]
fn a_letter_comes_after_the_other_sources() {
    let serve = needing_with("[[mark]]\nblock = \"seat-old\"\n");
    favorite_in_build(&serve, "seat-old");
    serve.mark(Some("block:seat-old"), &["set", "a"]).success();
    assert_eq!(
        row(&serve.needing_rows(), OLD)["marked_by"],
        serde_json::json!(["config", "favorite", "letter"])
    );
}

#[test]
fn the_board_sets_a_letter_on_the_selected_row_with_a_quote_then_a_letter_and_a_dash_clears_it() {
    let serve = needing();
    let ran = on_pty(
        &["board"],
        Some(&serve),
        &["seat-old"],
        &["\"", "a"],
        Some(libc::SIGTERM),
        false,
    );
    assert!(
        ran.out.contains("\"… a-z"),
        "the footer shows the wait: {:?}",
        &ran.out[ran.out.len().saturating_sub(1500)..]
    );
    assert!(
        ran.out.contains("seat-old holds mark a"),
        "and then says so"
    );
    eventually("the letter", || serve.letters().len() == 1);
    let key = serve.held("a").expect("a is held");
    assert!(key.starts_with("mini/block:seat-"), "{key}");
    on_pty(
        &["board"],
        Some(&serve),
        &["seat-old"],
        &["\"", "-"],
        Some(libc::SIGTERM),
        false,
    );
    eventually("the letter cleared", || serve.letters().is_empty());
}

#[test]
fn a_quote_then_esc_or_a_key_that_is_no_letter_sets_nothing() {
    let serve = needing();
    let ran = on_pty(
        &["board"],
        Some(&serve),
        &["seat-old"],
        &["\"", "\x1b", "\"", "1"],
        Some(libc::SIGTERM),
        false,
    );
    assert!(
        ran.out.contains("\" takes a-z; - clears; esc cancels"),
        "{}",
        ran.out
    );
    std::thread::sleep(std::time::Duration::from_millis(500));
    assert!(serve.letters().is_empty());
}
