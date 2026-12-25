use std::fs;
use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::time::{Duration, Instant};

use serde_json::{Value, json};

fn sessions(blocks: &[&str]) -> Value {
    let blocks: Vec<_> = blocks
        .iter()
        .map(|pane| {
            json!({
                "block_id": format!("block:{pane}"), "label": pane, "title": "",
                "process": { "name": "claude" },
                "records": [{ "state": "blocked", "kind": "permission", "app": "claude-code",
                    "updated_at": "2026-01-01T00:00:00Z" }],
            })
        })
        .collect();
    json!([{ "session_id": "session:web", "label": "web", "windows": [
        { "window_id": "window:a", "label": "build", "blocks": blocks }
    ] }])
}

struct Home {
    dir: tempfile::TempDir,
}

impl Home {
    fn new(remotes: &[&str]) -> Self {
        let dir = tempfile::Builder::new().prefix("rb").tempdir().unwrap();
        fs::create_dir(dir.path().join("rex")).unwrap();
        let home = Self { dir };
        home.remotes(remotes);
        home
    }

    fn at(&self, path: &str) -> PathBuf {
        self.dir.path().join(path)
    }

    fn remotes(&self, names: &[&str]) {
        let text: String = names.iter().map(|name| format!("{name}\n")).collect();
        fs::write(self.at("rex/hosts"), text).unwrap();
    }

    fn serves(&self, name: &str, server: Option<&str>, panes: &[&str]) {
        let mut line = json!({ "v": 1, "type": "snapshot", "rex_version": "0.0.1",
            "sessions": sessions(panes) });
        if let Some(server) = server {
            line["server"] = server.into();
        }
        fs::write(self.at(&format!("rex/{name}.ndjson")), format!("{line}\n")).unwrap();
    }

    fn serves_done(&self, name: &str, panes: &[&str]) {
        let line = json!({ "v": 1, "type": "snapshot", "server": "there",
            "sessions": done(panes) });
        fs::write(self.at(&format!("rex/{name}.ndjson")), format!("{line}\n")).unwrap();
    }

    fn row(&self, key: &str) -> Value {
        let rows = self.json(&["ls", "--json"]);
        let rows = rows.as_array().unwrap();
        rows.iter().find(|row| row["key"] == key).unwrap().clone()
    }

    fn saved(&self, key: &str, seen: bool, since: &str) {
        let state = self.at("state/rexboard");
        fs::create_dir_all(&state).unwrap();
        let marks = json!({ "state": "done", "kind": null, "since": since,
            "since_estimated": false, "turn_started": null, "last_turn": null, "seen": seen });
        let text = json!({ "v": 1, "panes": { key: marks }, "jumps": [] });
        fs::write(state.join("state.json"), text.to_string()).unwrap();
    }

    fn down(&self, name: &str, down: bool) {
        let file = self.at(&format!("rex/{name}.down"));
        if down {
            fs::write(file, "").unwrap();
        } else {
            fs::remove_file(file).unwrap();
        }
    }

    fn command(&self, args: &[&str]) -> Command {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_rexboard"));
        cmd.args(args)
            .env_clear()
            .env("PATH", "/usr/bin:/bin")
            .env("HOME", self.dir.path())
            .env("XDG_STATE_HOME", self.at("state"))
            .env("XDG_CONFIG_HOME", self.at("config"))
            .env("FAKE_HOSTS", self.at("rex"))
            .env(
                "REXBOARD_REX",
                Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/fake-rex-hosts"),
            );
        cmd
    }

    fn run(&self, args: &[&str]) -> Output {
        let out = self.command(args).output().unwrap();
        assert!(out.status.success(), "{args:?}: {out:?}");
        out
    }

    fn json(&self, args: &[&str]) -> Value {
        serde_json::from_slice(&self.run(args).stdout).unwrap()
    }

    fn panes(&self) -> Vec<String> {
        keys(&self.json(&["ls", "--json"]))
    }

    fn wait_for_panes(&self, want: &[&str]) {
        let deadline = Instant::now() + Duration::from_secs(20);
        loop {
            // `ls` fails while no name is connected, as between one going down and the next.
            let out = self.command(&["ls", "--json"]).output().unwrap();
            let have = out
                .status
                .success()
                .then(|| keys(&serde_json::from_slice(&out.stdout).unwrap()));
            if have.as_ref().is_some_and(|have| have == want) {
                return;
            }
            assert!(Instant::now() < deadline, "want {want:?}, have {have:?}");
            std::thread::sleep(Duration::from_millis(50));
        }
    }

    fn log(&self) -> String {
        fs::read_to_string(self.at("state/rexboard/serve.log")).unwrap_or_default()
    }

    fn ask(&self, request: Value) -> Value {
        let mut stream = UnixStream::connect(self.at("state/rexboard/serve.sock")).unwrap();
        writeln!(stream, "{request}").unwrap();
        let mut reply = String::new();
        BufReader::new(stream).read_line(&mut reply).unwrap();
        serde_json::from_str(&reply).unwrap()
    }
}

impl Drop for Home {
    fn drop(&mut self) {
        let _ = self.command(&["serve", "--stop"]).output();
    }
}

fn keys(rows: &Value) -> Vec<String> {
    let mut keys: Vec<_> = rows
        .as_array()
        .unwrap()
        .iter()
        .map(|row| row["key"].as_str().unwrap().to_owned())
        .collect();
    keys.sort();
    keys
}

fn done(panes: &[&str]) -> Value {
    let mut done = sessions(panes);
    for block in done[0]["windows"][0]["blocks"].as_array_mut().unwrap() {
        block["records"][0]["state"] = "done".into();
        block["records"][0]["kind"] = Value::Null;
    }
    done
}

fn host<'a>(hosts: &'a Value, name: &str) -> &'a Value {
    let hosts = hosts.as_array().unwrap();
    hosts.iter().find(|h| h["host"] == name).unwrap()
}

#[test]
fn this_machine_listed_as_a_remote_shows_each_pane_once_and_says_why_once() {
    let home = Home::new(&["studio"]);
    home.serves("local", Some("one"), &["seat-a"]);
    home.serves("studio", Some("one"), &["seat-a"]);

    home.wait_for_panes(&["local/block:seat-a"]);

    let hosts = home.json(&["hosts", "--json"]);
    let hidden = host(&hosts, "studio");
    assert_eq!(hidden["state"], "up");
    assert_eq!(hidden["rows"], 0);
    assert_eq!(hidden["error"], "same Rex server as local");
    let next = json!({ "cmd": "next", "after": "local/block:seat-a" });
    assert_eq!(
        home.ask(next)["row"]["key"],
        "local/block:seat-a",
        "the only one"
    );
    home.down("studio", true);
    std::thread::sleep(Duration::from_millis(300));
    home.down("studio", false);
    std::thread::sleep(Duration::from_millis(1500));
    assert_eq!(home.panes(), ["local/block:seat-a"]);
    let log = home.log();
    assert_eq!(
        log.matches("studio reaches the same Rex server as local")
            .count(),
        1,
        "{log}"
    );
}

#[test]
fn an_open_board_is_told_when_a_hidden_name_comes_back() {
    let home = Home::new(&["studio"]);
    home.serves("local", Some("one"), &["seat-a"]);
    home.serves("studio", Some("one"), &["seat-a"]);
    home.wait_for_panes(&["local/block:seat-a"]);
    let mut stream = UnixStream::connect(home.at("state/rexboard/serve.sock")).unwrap();
    writeln!(stream, "{}", json!({ "cmd": "subscribe" })).unwrap();
    let mut lines = BufReader::new(stream).lines();
    let mut told = |state: &str| {
        let deadline = Instant::now() + Duration::from_secs(20);
        loop {
            let line: Value = serde_json::from_str(&lines.next().unwrap().unwrap()).unwrap();
            if line["hosts"]["studio"] == state {
                return;
            }
            assert!(Instant::now() < deadline, "never told studio is {state}");
        }
    };

    told("up");
    home.down("studio", true);
    told("down");
    home.down("studio", false);
    told("up");
}

#[test]
fn one_machine_under_two_names_shows_under_the_first() {
    let home = Home::new(&["studio", "mini"]);
    home.serves("local", Some("here"), &["seat-l"]);
    home.serves("studio", Some("there"), &["seat-a"]);
    home.serves("mini", Some("there"), &["seat-a"]);

    home.wait_for_panes(&["local/block:seat-l", "mini/block:seat-a"]);
}

#[test]
fn machines_that_do_not_say_they_are_one_are_never_merged() {
    let home = Home::new(&["mini", "studio", "tower"]);
    home.serves("local", Some("one"), &["seat-a"]);
    home.serves("mini", Some("two"), &["seat-a"]);
    home.serves("studio", None, &["seat-a"]);
    home.serves("tower", None, &["seat-a"]);

    home.wait_for_panes(&[
        "local/block:seat-a",
        "mini/block:seat-a",
        "studio/block:seat-a",
        "tower/block:seat-a",
    ]);
}

#[test]
fn a_first_name_that_reports_late_takes_the_panes_over() {
    let home = Home::new(&["mini", "studio"]);
    home.serves("local", Some("here"), &[]);
    home.serves("mini", Some("there"), &["seat-a"]);
    home.serves("studio", Some("there"), &["seat-a"]);
    fs::write(home.at("rex/mini.delay"), "3").unwrap();
    let out = home
        .command(&["serve"])
        .env("REXBOARD_TEST_READY_WITHIN_SECS", "1")
        .output()
        .unwrap();
    assert!(out.status.success(), "{out:?}");

    assert_eq!(home.panes(), ["studio/block:seat-a"]);
    home.wait_for_panes(&["mini/block:seat-a"]);
}

#[test]
fn a_first_name_that_goes_down_hands_the_panes_over_and_takes_them_back() {
    let home = Home::new(&["mini", "studio"]);
    home.serves("local", Some("here"), &[]);
    home.serves("mini", Some("there"), &["seat-a"]);
    home.serves("studio", Some("there"), &["seat-a"]);
    home.wait_for_panes(&["mini/block:seat-a"]);

    home.down("mini", true);
    home.wait_for_panes(&["studio/block:seat-a"]);
    let by_name = home.json(&["ls", "--json", "--host", "mini"]);
    assert_eq!(keys(&by_name), ["studio/block:seat-a"]);
    home.down("mini", false);
    home.wait_for_panes(&["mini/block:seat-a"]);
}

#[test]
fn seen_marks_and_ages_move_with_the_panes_both_ways() {
    let home = Home::new(&["mini", "studio"]);
    home.serves("local", Some("here"), &[]);
    home.serves_done("mini", &["seat-a", "seat-l"]);
    home.serves_done("studio", &["seat-a", "seat-l"]);
    let since = "2025-12-01T00:00:00.000Z";
    home.saved("mini/block:seat-a", false, since);
    home.wait_for_panes(&["mini/block:seat-a", "mini/block:seat-l"]);
    home.run(&["seen", "mini/block:seat-a"]);

    home.down("mini", true);
    home.wait_for_panes(&["studio/block:seat-a", "studio/block:seat-l"]);
    let moved = home.row("studio/block:seat-a");
    assert_eq!(
        (&moved["seen"], &moved["since"]),
        (&json!(true), &json!(since))
    );
    assert_eq!(home.row("studio/block:seat-l")["seen"], false);
    home.run(&["seen", "studio/block:seat-l"]);

    home.down("mini", false);
    home.wait_for_panes(&["mini/block:seat-a", "mini/block:seat-l"]);
    let back = home.row("mini/block:seat-a");
    assert_eq!(
        (&back["seen"], &back["since"]),
        (&json!(true), &json!(since))
    );
    assert_eq!(home.row("mini/block:seat-l")["seen"], true);
}

#[test]
fn a_first_name_that_connects_late_takes_the_marks_made_on_the_other() {
    let home = Home::new(&["mini", "studio"]);
    home.serves("local", Some("here"), &[]);
    home.serves_done("mini", &["seat-a"]);
    home.serves_done("studio", &["seat-a"]);
    home.saved("mini/block:seat-a", false, "2025-12-01T00:00:00.000Z");
    fs::write(home.at("rex/mini.delay"), "3").unwrap();
    let out = home
        .command(&["serve"])
        .env("REXBOARD_TEST_READY_WITHIN_SECS", "1")
        .output()
        .unwrap();
    assert!(out.status.success(), "{out:?}");
    assert_eq!(home.panes(), ["studio/block:seat-a"]);
    home.run(&["seen", "studio/block:seat-a"]);

    home.wait_for_panes(&["mini/block:seat-a"]);
    assert_eq!(home.row("mini/block:seat-a")["seen"], true);
}

#[test]
fn a_hidden_names_old_marks_do_not_come_back_when_it_takes_over() {
    let home = Home::new(&["studio"]);
    home.serves_done("local", &["seat-a"]);
    home.serves_done("studio", &["seat-a"]);
    home.saved("studio/block:seat-a", true, "2025-12-01T00:00:00.000Z");
    fs::write(home.at("rex/studio.delay"), "1").unwrap();
    home.wait_for_panes(&["local/block:seat-a"]);
    assert_eq!(home.row("local/block:seat-a")["seen"], false);

    home.down("local", true);
    home.wait_for_panes(&["studio/block:seat-a"]);
    let row = home.row("studio/block:seat-a");
    assert_eq!(row["seen"], false, "{row}");
    assert_ne!(row["since"], "2025-12-01T00:00:00.000Z");
}

#[test]
fn old_marks_of_a_name_that_was_off_do_not_hide_a_new_result() {
    let home = Home::new(&["studio"]);
    home.serves("local", Some("one"), &["seat-a"]);
    // The same server, whose pane has a result by the time the second name takes over.
    let result =
        json!({ "v": 1, "type": "snapshot", "server": "one", "sessions": done(&["seat-a"]) });
    fs::write(home.at("rex/studio.ndjson"), format!("{result}\n")).unwrap();
    home.saved("studio/block:seat-a", true, "2025-12-01T00:00:00.000Z");
    home.down("studio", true);
    home.wait_for_panes(&["local/block:seat-a"]);

    home.down("local", true);
    home.down("studio", false);
    home.wait_for_panes(&["studio/block:seat-a"]);
    let row = home.row("studio/block:seat-a");
    assert_eq!(row["seen"], false, "{row}");
}

#[test]
fn an_excluded_name_is_not_taken_for_this_machine() {
    let home = listed_twice();
    fs::create_dir_all(home.at("config/rexboard")).unwrap();
    fs::write(
        home.at("config/rexboard/config.toml"),
        "[hosts]\nexclude = [\"studio\"]\n",
    )
    .unwrap();

    let out = home
        .command(&["ls", "--direct", "--json", "--host", "studio"])
        .output()
        .unwrap();
    let said = String::from_utf8_lossy(&out.stderr);
    assert!(!said.contains("shows under local"), "{said}");
}

#[test]
fn a_first_name_that_leaves_rex_hosts_hands_the_panes_over() {
    let home = Home::new(&["mini", "studio"]);
    home.serves("local", Some("here"), &[]);
    home.serves("mini", Some("there"), &["seat-a"]);
    home.serves("studio", Some("there"), &["seat-a"]);
    let out = home
        .command(&["serve"])
        .env("REXBOARD_TEST_RESCAN_SECS", "1")
        .output()
        .unwrap();
    assert!(out.status.success(), "{out:?}");
    home.wait_for_panes(&["mini/block:seat-a"]);
    home.run(&["seen", "mini/block:seat-a"]);

    home.remotes(&["studio"]);
    home.wait_for_panes(&["studio/block:seat-a"]);
    assert_eq!(home.row("studio/block:seat-a")["seen"], true);
}

#[test]
fn a_remote_named_local_is_not_asked_and_that_is_said() {
    let home = Home::new(&["local"]);
    home.serves("local", Some("one"), &["seat-a"]);
    fs::write(
        home.at("rex/snapshot.json"),
        json!({ "hosts": [{ "host": "local", "server": "one", "sessions": sessions(&["seat-a"]) }],
            "local_listed": true })
        .to_string(),
    )
    .unwrap();

    home.wait_for_panes(&["local/block:seat-a"]);
    assert!(home.log().contains("is named local"), "{}", home.log());
    let out = home.run(&["ls", "--direct", "--json"]);
    let said = String::from_utf8_lossy(&out.stderr);
    assert!(said.contains("is named local"), "{said}");
}

#[test]
fn what_was_saved_under_the_hidden_name_finds_the_pane() {
    let home = Home::new(&["studio"]);
    home.serves("local", Some("one"), &["seat-a", "seat-l"]);
    home.serves("studio", Some("one"), &["seat-a", "seat-l"]);
    let state = home.at("state/rexboard");
    fs::create_dir_all(&state).unwrap();
    let saved = json!({ "host": "studio", "session": "web", "tab": "build", "pane": "seat-a",
        "seen": 4102444800u64 });
    fs::write(
        state.join("favorites.json"),
        json!({ "favorites": [saved] }).to_string(),
    )
    .unwrap();
    let mut letter = saved.clone();
    letter["letter"] = "a".into();
    fs::write(
        state.join("letters.json"),
        json!({ "letters": [letter] }).to_string(),
    )
    .unwrap();
    fs::write(
        state.join("state.json"),
        json!({ "v": 1, "panes": {}, "jumps": ["studio/block:seat-a", "local/block:seat-l"] })
            .to_string(),
    )
    .unwrap();
    home.wait_for_panes(&["local/block:seat-a", "local/block:seat-l"]);
    let seat_a = || {
        let rows = home.json(&["ls", "--json"]);
        let rows = rows.as_array().unwrap();
        rows.iter()
            .find(|row| row["pane"] == "seat-a")
            .unwrap()
            .clone()
    };

    assert_eq!(seat_a()["marked_by"], json!(["favorite", "letter"]));
    assert_eq!(seat_a()["letter"], "a");
    let held = home.json(&["mark", "ls", "--json"]);
    assert!(held.to_string().contains("local/block:seat-a"), "{held}");
    assert_eq!(
        home.ask(json!({ "cmd": "back" }))["row"]["key"],
        "local/block:seat-a"
    );

    home.run(&["mark", "set", "b", "--key", "local/block:seat-a"]);
    let letters = fs::read_to_string(state.join("letters.json")).unwrap();
    assert_eq!(
        letters.matches("\"letter\"").count(),
        1,
        "one letter a pane: {letters}"
    );
    let off = json!({ "cmd": "favorite", "host": "local", "session": "web", "tab": "build",
        "pane": "seat-a", "on": false });
    assert_eq!(home.ask(off)["ok"], true);
    assert_eq!(seat_a()["marked_by"], json!(["letter"]));
}

fn listed_twice() -> Home {
    let home = Home::new(&["studio"]);
    let done = done(&["seat-a", "seat-l"]);
    for name in ["local", "studio"] {
        let line = json!({ "v": 1, "type": "snapshot", "server": "one", "sessions": done });
        fs::write(home.at(&format!("rex/{name}.ndjson")), format!("{line}\n")).unwrap();
    }
    fs::write(
        home.at("rex/snapshot.json"),
        json!({ "hosts": [
            { "host": "local", "server": "one", "sessions": done },
            { "host": "studio", "server": "one", "sessions": done },
        ] })
        .to_string(),
    )
    .unwrap();
    fs::write(home.at("rex/same.json"), r#"{"same":true}"#).unwrap();
    home
}

const BOTH: [&str; 2] = ["local/block:seat-a", "local/block:seat-l"];

#[test]
fn the_hidden_name_still_works_with_host() {
    let home = listed_twice();
    home.wait_for_panes(&BOTH);

    for args in [
        &["ls", "--json", "--host", "studio"][..],
        &["ls", "--direct", "--json", "--host", "studio"],
    ] {
        let out = home.run(args);
        assert_eq!(
            keys(&serde_json::from_slice(&out.stdout).unwrap()),
            BOTH,
            "{args:?}"
        );
        let said = String::from_utf8_lossy(&out.stderr);
        assert!(
            said.contains("studio shows under local"),
            "{args:?}: {said}"
        );
    }
    for args in [
        &["watch", "--json", "--host", "studio", "--for", "2"][..],
        &[
            "watch", "--direct", "--json", "--host", "studio", "--for", "2",
        ],
    ] {
        let out = home.run(args);
        let text = String::from_utf8_lossy(&out.stdout);
        let last = text.lines().last().unwrap();
        assert_eq!(keys(&serde_json::from_str(last).unwrap()), BOTH, "{args:?}");
    }
    let out = home.run(&["watch", "--raw", "--host", "studio", "--for", "2"]);
    let raw = String::from_utf8_lossy(&out.stdout);
    assert!(raw.contains(r#""host":"studio""#), "{raw}");
    assert!(!raw.contains(r#""host":"local""#), "{raw}");
    let seen = home.json(&["seen", "--all-done", "--host", "studio", "--json"]);
    assert_eq!(seen["keys"].as_array().unwrap().len(), 2, "{seen}");
}

#[test]
fn a_mark_rule_naming_the_hidden_name_marks_the_rows() {
    for pattern in ["studio", "stu*"] {
        let home = listed_twice();
        fs::create_dir_all(home.at("config/rexboard")).unwrap();
        fs::write(
            home.at("config/rexboard/config.toml"),
            format!("[[mark]]\nhost = \"{pattern}\"\n"),
        )
        .unwrap();
        home.wait_for_panes(&BOTH);

        for args in [&["ls", "--json"][..], &["ls", "--direct", "--json"]] {
            let rows = home.json(args);
            for row in rows.as_array().unwrap() {
                assert_eq!(row["marked_by"], json!(["config"]), "{pattern} {args:?}");
            }
        }
        let out = home.run(&["watch", "--direct", "--json", "--for", "2"]);
        let text = String::from_utf8_lossy(&out.stdout);
        assert!(
            text.lines()
                .last()
                .unwrap()
                .contains(r#""marked_by":["config"]"#),
            "{text}"
        );
    }
}

#[test]
fn a_key_naming_the_hidden_name_finds_its_pane() {
    let home = listed_twice();
    home.wait_for_panes(&BOTH);
    let key = "studio/block:seat-a";
    let row = || home.json(&["ls", "--json"]);

    assert_eq!(
        home.json(&["show", key, "--json"])["key"],
        "local/block:seat-a"
    );
    home.run(&["mark", "set", "a", "--key", key]);
    let marked = row();
    let marked = marked
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["letter"] == "a");
    assert_eq!(marked.unwrap()["key"], "local/block:seat-a");
    home.run(&["mark", "clear", "a"]);
    home.run(&["seen", key]);
    let seen = row();
    let seen = seen.as_array().unwrap().iter().find(|r| r["seen"] == true);
    assert_eq!(seen.unwrap()["key"], "local/block:seat-a");
    assert_eq!(
        home.json(&["jump", "studio/block:seat-l", "--json"])["key"],
        "local/block:seat-l"
    );
}

#[test]
fn the_direct_paths_show_each_pane_once() {
    let home = Home::new(&["studio", "mini"]);
    home.serves("local", Some("one"), &["seat-a"]);
    home.serves("studio", Some("one"), &["seat-a"]);
    home.serves("mini", Some("two"), &["seat-a"]);
    let entry = |name: &str, server: &str| json!({ "host": name, "server": server, "sessions": sessions(&["seat-a"]) });
    fs::write(
        home.at("rex/snapshot.json"),
        json!({ "hosts": [entry("local", "one"), entry("studio", "one"), entry("mini", "two")] })
            .to_string(),
    )
    .unwrap();
    let want = ["local/block:seat-a", "mini/block:seat-a"];

    let out = home.run(&["ls", "--direct", "--json"]);
    assert_eq!(keys(&serde_json::from_slice(&out.stdout).unwrap()), want);
    let said = String::from_utf8_lossy(&out.stderr);
    assert!(
        said.contains("studio is the same Rex server as local"),
        "{said}"
    );

    let out = home.run(&["watch", "--direct", "--json", "--for", "2"]);
    let last = String::from_utf8_lossy(&out.stdout)
        .lines()
        .last()
        .unwrap()
        .to_owned();
    assert_eq!(keys(&serde_json::from_str(&last).unwrap()), want);
}

#[test]
fn both_lua_snapshots_say_which_server_they_reached() {
    let lua = ["lua", "lua5.4", "luajit"]
        .into_iter()
        .find(|bin| Command::new(bin).arg("-v").output().is_ok())
        .expect("this test runs the snapshot scripts and needs a Lua interpreter");
    let dir = tempfile::tempdir().unwrap();
    let harness = dir.path().join("harness.lua");
    fs::write(
        &harness,
        r#"
local src, script = arg[1], arg[2]
local function api(id)
  return {
    block = { call = function() return {} end },
    call = function(method)
      if method == "server.status" then return { instance_id = id } end
      return {}
    end,
  }
end
rex = api("one")
rex.on, rex.every = function() end, function() end
rex.servers = function() return { "local", "mini" } end
rex.server = function() return api("two") end
rex.json = { encode = function(line) return "observer " .. line.server end }
local source = {}
for _, name in ipairs({ "lib.lua", script }) do
  local file = assert(io.open(src .. "/" .. name))
  source[#source + 1] = file:read("*a")
  file:close()
end
rex.args = script == "same.lua" and { name = "mini" } or nil
local out = assert(load(table.concat(source, "\n")))()
if script == "same.lua" then
  print("same " .. tostring(out.same))
elseif out then
  for _, host in ipairs(out.hosts) do print(host.host .. " " .. host.server) end
  print("local_listed " .. tostring(out.local_listed))
end
"#,
    )
    .unwrap();
    let said = |script: &str| {
        let out = Command::new(lua)
            .arg(&harness)
            .arg(Path::new(env!("CARGO_MANIFEST_DIR")).join("src/lua"))
            .arg(script)
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8(out.stdout).unwrap()
    };

    assert_eq!(said("observer.lua"), "observer one\n");
    assert_eq!(said("same.lua"), "same false\n");
    assert_eq!(
        said("snapshot.lua"),
        "local one\nmini two\nlocal_listed true\n"
    );
}
