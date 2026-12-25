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
            let have = self.panes();
            if have == want {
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
    home.down("mini", false);
    home.wait_for_panes(&["mini/block:seat-a"]);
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

    home.remotes(&["studio"]);
    home.wait_for_panes(&["studio/block:seat-a"]);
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
local out = assert(load(table.concat(source, "\n")))()
if out then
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
    assert_eq!(
        said("snapshot.lua"),
        "local one\nmini two\nlocal_listed true\n"
    );
}
