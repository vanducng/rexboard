use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::time::{Duration, Instant};

struct Place {
    dir: tempfile::TempDir,
}

impl Place {
    fn new() -> Self {
        let dir = tempfile::Builder::new().prefix("rb").tempdir().unwrap();
        Self { dir }
    }

    fn at(&self, path: &str) -> PathBuf {
        self.dir.path().join(path)
    }

    fn file(&self, name: &str) -> PathBuf {
        self.at("state/rexboard").join(name)
    }

    fn command(&self, args: &[&str]) -> Command {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_rexboard"));
        cmd.args(args)
            .env_clear()
            .env("PATH", "/usr/bin:/bin")
            .env("HOME", self.dir.path())
            .env("XDG_STATE_HOME", self.at("state"))
            .env("XDG_CONFIG_HOME", self.at("config"))
            .env(
                "REXBOARD_REX",
                Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/ending-rex"),
            )
            .env("REXBOARD_TEST_PLACE", self.dir.path());
        cmd
    }

    fn run(&self, args: &[&str]) -> Output {
        self.command(args).output().unwrap()
    }

    fn ok(&self, args: &[&str]) -> Output {
        let out = self.run(args);
        assert!(out.status.success(), "{args:?}: {out:?}");
        out
    }

    fn log(&self) -> String {
        std::fs::read_to_string(self.file("serve.log")).unwrap_or_default()
    }

    fn pid(&self) -> i32 {
        let lock = std::fs::read_to_string(self.file("serve.lock")).unwrap();
        let record: serde_json::Value = serde_json::from_str(&lock).unwrap();
        record["pid"].as_i64().unwrap() as i32
    }

    fn says(&self, text: &str) -> usize {
        self.log()
            .lines()
            .filter(|line| line.contains(text))
            .count()
    }
}

impl Drop for Place {
    fn drop(&mut self) {
        let _ = self.run(&["serve", "--stop"]);
    }
}

fn wait_for(what: &str, check: impl Fn() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(40);
    while !check() {
        assert!(Instant::now() < deadline, "no {what}");
        std::thread::sleep(Duration::from_millis(50));
    }
}

fn dated(line: &str) -> bool {
    const SHAPE: &[u8] = b"0000-00-00T00:00:00.000Z ";
    line.len() >= SHAPE.len()
        && line.bytes().zip(SHAPE).all(|(got, &want)| match want {
            b'0' => got.is_ascii_digit(),
            _ => got == want,
        })
}

#[track_caller]
fn every_line_is_dated(log: &str) {
    let bare: Vec<&str> = log.lines().filter(|line| !dated(line)).collect();
    assert!(bare.is_empty(), "lines with no time: {bare:#?}\n{log}");
}

#[test]
fn every_line_is_dated_and_a_failing_extension_is_said_once_until_something_changes() {
    let place = Place::new();
    let ext = place.at("config/rexboard/extensions/fake");
    std::fs::create_dir_all(&ext).unwrap();
    std::fs::write(
        place.at("config/rexboard/config.toml"),
        "[extensions]\nenabled = [\"fake\"]\n",
    )
    .unwrap();
    std::fs::write(
        ext.join("extension.toml"),
        "name = \"fake\"\ncontract = 1\ncmd = [\"./adapter\"]\nevery = 3\ntimeout = 2\n\
         [[fields]]\nname = \"rig\"\ntitle = \"RIG\"\n",
    )
    .unwrap();
    let (mode, runs) = (place.at("mode"), place.at("runs"));
    let adapter = ext.join("adapter");
    std::fs::write(
        &adapter,
        format!(
            "#!/bin/sh\ncat >/dev/null\nread mode <'{}'\ncase \"$mode\" in\n\
             fail-a) echo 'boom a' >&2; code=3 ;;\n\
             fail-a-more) echo 'boom a, and more' >&2; code=3 ;;\n\
             fail-b) echo 'boom b' >&2; code=4 ;;\n\
             *) echo 'a note' >&2; echo '{{\"contract\": 1, \"rows\": {{}}}}'; code=0 ;;\n\
             esac\necho \"$mode\" >>'{}'\nexit $code\n",
            mode.display(),
            runs.display()
        ),
    )
    .unwrap();
    std::fs::set_permissions(&adapter, std::fs::Permissions::from_mode(0o755)).unwrap();
    let ran_twice = |as_mode: &str| {
        std::fs::write(&mode, format!("{as_mode}\n")).unwrap();
        wait_for(&format!("two runs as {as_mode}"), || {
            let runs = std::fs::read_to_string(&runs).unwrap_or_default();
            runs.lines().filter(|line| *line == as_mode).count() >= 2
        });
    };

    std::fs::write(&mode, "fail-a\n").unwrap();
    let out = place
        .command(&["serve"])
        .env("REXBOARD_TEST_VERSION", "0.0.1")
        .env("REXBOARD_TEST_PANIC", "1")
        .env("RUST_BACKTRACE", "1")
        .output()
        .unwrap();
    assert!(out.status.success(), "{out:?}");
    ran_twice("fail-a");
    ran_twice("fail-a-more");
    ran_twice("ok");
    ran_twice("fail-b");
    place.ok(&["ls", "--all"]);
    place.ok(&["serve", "--stop"]);

    let log = place.log();
    every_line_is_dated(&log);
    let blank = log.lines().filter(|line| line.ends_with("Z ")).count();
    assert_eq!(blank, 0, "lines with a time and nothing else: {log}");
    assert_eq!(place.says("ext fake: boom a, and more"), 1, "{log}");
    assert_eq!(place.says("ext fake: boom a"), 2, "{log}");
    assert_eq!(
        place.says("ext fake: exited with exit status: 3"),
        1,
        "{log}"
    );
    assert_eq!(place.says("ext fake: working again after "), 1, "{log}");
    assert!(place.says("ext fake: a note") >= 2, "each good run: {log}");
    assert!(place.says("ext fake: boom b") >= 1, "{log}");
    assert_eq!(
        place.says("ext fake: exited with exit status: 4"),
        1,
        "{log}"
    );
    assert_eq!(place.says("thread '"), 1, "{log}");
    assert_eq!(place.says("asked to by a test"), 1, "{log}");
    assert_eq!(place.says("and on a second line"), 1, "{log}");
    assert_eq!(place.says("restarted serve 0.0.1 -> "), 1, "{log}");
}

#[test]
fn a_serve_that_cannot_find_rex_dates_its_error() {
    let place = Place::new();
    std::fs::create_dir(place.at("bin")).unwrap();
    let out = place
        .command(&["serve"])
        .env_remove("REXBOARD_REX")
        .env("PATH", place.at("bin"))
        .output()
        .unwrap();
    assert!(!out.status.success(), "{out:?}");
    let log = place.log();
    every_line_is_dated(&log);
    assert!(place.says("error: no rex CLI") >= 1, "{log}");
    assert!(place.says("next: ") >= 1, "{log}");
}

#[test]
fn only_stderr_that_is_the_log_itself_is_dated() {
    let place = Place::new();
    place.ok(&["serve"]);
    let second = place.run(&["serve", "--foreground"]);
    let said = String::from_utf8(second.stderr).unwrap();
    assert!(
        said.starts_with("error: serve is already running"),
        "{said}"
    );

    let log = std::fs::File::options()
        .append(true)
        .open(place.file("serve.log"))
        .unwrap();
    let third = place
        .command(&["serve", "--foreground"])
        .stderr(log)
        .status()
        .unwrap();
    assert!(!third.success());
    every_line_is_dated(&place.log());
    assert_eq!(place.says("serve is already running"), 1, "{}", place.log());
}

#[test]
fn a_start_says_once_that_the_last_serve_did_not_stop() {
    let place = Place::new();
    let ended = "ended without stopping";
    place.ok(&["serve"]);
    assert_eq!(place.says(ended), 0, "a first start: {}", place.log());
    place.ok(&["serve", "--stop"]);
    place.ok(&["serve"]);
    assert_eq!(place.says(ended), 0, "after a stop: {}", place.log());

    let pid = place.pid();
    assert_eq!(unsafe { libc::kill(pid, libc::SIGKILL) }, 0);
    wait_for("the killed serve to be gone", || unsafe {
        libc::kill(pid, 0) != 0
    });
    // Starts that fail on their own are not crashes.
    std::fs::create_dir(place.at("bin")).unwrap();
    for _ in 0..2 {
        let failed = place
            .command(&["serve"])
            .env_remove("REXBOARD_REX")
            .env("PATH", place.at("bin"))
            .output()
            .unwrap();
        assert!(!failed.status.success(), "{failed:?}");
    }
    place.ok(&["serve"]);
    assert_eq!(
        place.says(&format!("serve {pid} {ended}")),
        1,
        "{}",
        place.log()
    );
    assert_eq!(place.says(ended), 1, "{}", place.log());

    place.ok(&["serve", "--stop"]);
    let older = place
        .command(&["serve"])
        .env("REXBOARD_TEST_VERSION", "0.0.1")
        .output()
        .unwrap();
    assert!(older.status.success(), "{older:?}");
    place.ok(&["ls"]);
    assert_eq!(
        place.says("restarted serve 0.0.1 -> "),
        1,
        "{}",
        place.log()
    );
    assert_eq!(place.says(ended), 1, "an upgrade: {}", place.log());
    every_line_is_dated(&place.log());
}
