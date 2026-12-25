use std::os::unix::fs::{PermissionsExt, symlink};
use std::path::PathBuf;
use std::process::Command;
use std::time::{Duration, Instant};

const PAST_ONE_LOG_CHECK: Duration = Duration::from_millis(1500);
const LOG_MAX: usize = 1024 * 1024;
const HISTORY_MAX: usize = 5 * 1024 * 1024;

struct Place {
    dir: tempfile::TempDir,
}

impl Place {
    /// `rex` links to the shell, so `rex do -` runs the file `do` and keeps the rex path in ps.
    fn new() -> Self {
        let dir = tempfile::Builder::new().prefix("rb").tempdir().unwrap();
        let place = Self { dir };
        symlink("/bin/sh", place.at("rex")).unwrap();
        std::fs::write(
            place.at("do"),
            "cat \"$RB_PLACE/snapshot\"\nwhile [ -d \"$RB_PLACE\" ]; do sleep 0.2; done\n",
        )
        .unwrap();
        place.snapshot("");
        place
    }

    fn snapshot(&self, then: &str) {
        let snapshot =
            "{\"v\":1,\"type\":\"snapshot\",\"rex_version\":\"0.0.1-test\",\"sessions\":[]}\n";
        std::fs::write(self.at("snapshot"), format!("{snapshot}{then}")).unwrap();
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
            .current_dir(self.dir.path())
            .env_clear()
            .env("PATH", "/usr/bin:/bin")
            .env("HOME", self.dir.path())
            .env("XDG_STATE_HOME", self.at("state"))
            .env("XDG_CONFIG_HOME", self.at("config"))
            .env("REXBOARD_REX", self.at("rex"))
            .env("RB_PLACE", self.dir.path());
        cmd
    }

    fn read(&self, name: &str) -> String {
        std::fs::read_to_string(self.file(name)).unwrap_or_default()
    }

    fn append_filler(&self, name: &str, bytes: usize) {
        use std::io::Write;
        std::fs::create_dir_all(self.file("")).unwrap();
        let mut file = std::fs::File::options()
            .create(true)
            .append(true)
            .open(self.file(name))
            .unwrap();
        let mut text = format!("{}\n", "x".repeat(99)).repeat(bytes / 100);
        text.push_str(&"x".repeat(bytes % 100));
        file.write_all(text.as_bytes()).unwrap();
    }

    fn pid(&self) -> i32 {
        i32::try_from(self.record()["pid"].as_i64().unwrap()).unwrap()
    }

    fn kill_serve(&self) {
        let serve = self.pid();
        assert_eq!(unsafe { libc::kill(serve, libc::SIGKILL) }, 0);
        wait_for("the killed serve to be gone", || unsafe {
            libc::kill(serve, 0) != 0
        });
    }

    fn ok(&self, args: &[&str]) {
        let out = self.command(args).output().unwrap();
        assert!(out.status.success(), "{args:?}: {out:?}");
    }

    fn log(&self) -> String {
        std::fs::read_to_string(self.file("serve.log")).unwrap_or_default()
    }

    fn record(&self) -> serde_json::Value {
        let lock = std::fs::read_to_string(self.file("serve.lock")).unwrap_or_default();
        serde_json::from_str(&lock).unwrap_or_default()
    }

    #[cfg(target_os = "linux")]
    fn observer(&self) -> i32 {
        wait_for("an observer in serve.lock", || {
            self.record()["children"][0].is_i64()
        });
        self.record()["children"][0].as_i64().unwrap() as i32
    }
}

impl Drop for Place {
    fn drop(&mut self) {
        let _ = self.command(&["serve", "--stop"]).output();
    }
}

fn wait_for(what: &str, check: impl Fn() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(20);
    while !check() {
        assert!(Instant::now() < deadline, "no {what}");
        std::thread::sleep(Duration::from_millis(20));
    }
}

fn answers(place: &Place) -> bool {
    let mut ls = place
        .command(&["ls"])
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .unwrap();
    let deadline = Instant::now() + Duration::from_secs(8);
    while ls.try_wait().unwrap().is_none() {
        if Instant::now() > deadline {
            ls.kill().unwrap();
            ls.wait().unwrap();
            return false;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    true
}

#[test]
fn a_lock_another_program_holds_on_the_log_does_not_freeze_serve() {
    use std::os::fd::AsRawFd;
    let place = Place::new();
    place.ok(&["serve"]);
    let held = std::fs::File::open(place.file("serve.log")).unwrap();
    assert_eq!(unsafe { libc::flock(held.as_raw_fd(), libc::LOCK_SH) }, 0);
    for size in ["small", "over its limit"] {
        std::thread::sleep(PAST_ONE_LOG_CHECK);
        assert!(answers(&place), "ls with a locked log that is {size}");
        place.append_filler("serve.log", LOG_MAX);
    }
    assert!(
        !place.file("serve.log.1").exists(),
        "not rolled while locked"
    );
    drop(held);
    wait_for("the roll once the lock is gone", || {
        place.file("serve.log.1").exists()
    });
}

fn mode(path: PathBuf) -> u32 {
    std::fs::metadata(path).unwrap().permissions().mode() & 0o777
}

#[test]
fn a_log_that_passes_its_limit_while_serve_runs_rolls_and_serve_writes_on() {
    let place = Place::new();
    place.append_filler("serve.log", LOG_MAX - 40);
    place.ok(&["serve"]);
    let pid = place.pid();
    wait_for("serve.log.1", || place.file("serve.log.1").exists());
    assert!(place.read("serve.log.1").contains(" listening on "));
    assert_eq!(mode(place.file("serve.log.1")), 0o600);
    assert_eq!(mode(place.file("serve.log")), 0o600);
    #[cfg(target_os = "linux")]
    {
        use std::os::unix::fs::MetadataExt;
        let log = std::fs::metadata(place.file("serve.log")).unwrap().ino();
        for fd in [1, 2] {
            let open = std::fs::metadata(format!("/proc/{pid}/fd/{fd}")).unwrap();
            assert_eq!(open.ino(), log, "serve's fd {fd} moved to the new log");
        }
    }
    place.ok(&["serve", "--stop"]);
    let stopped = format!("serve {pid} stopped");
    assert!(place.log().contains(&stopped), "{}", place.log());
}

#[test]
fn a_log_renamed_under_a_live_serve_gets_its_lines_back() {
    let place = Place::new();
    place.ok(&["serve"]);
    let pid = place.pid();
    std::fs::rename(place.file("serve.log"), place.file("serve.log.1")).unwrap();
    let new = std::fs::File::options()
        .create(true)
        .append(true)
        .open(place.file("serve.log"))
        .unwrap();
    let second = place
        .command(&["serve", "--foreground"])
        .stderr(new)
        .status()
        .unwrap();
    assert!(!second.success());
    place.append_filler("serve.log", LOG_MAX);
    wait_for("the running serve to roll the new log", || {
        place
            .read("serve.log.1")
            .contains("serve is already running")
    });
    place.ok(&["serve", "--stop"]);
    let stopped = format!("serve {pid} stopped");
    assert!(place.log().contains(&stopped), "{}", place.log());
}

#[test]
fn a_serve_started_on_the_older_log_dates_its_lines_and_moves_to_the_log() {
    let place = Place::new();
    place.append_filler("serve.log", 0);
    let older = std::fs::File::options()
        .create(true)
        .append(true)
        .open(place.file("serve.log.1"))
        .unwrap();
    let mut serve = place
        .command(&["serve", "--foreground"])
        .stdout(older.try_clone().unwrap())
        .stderr(older)
        .spawn()
        .unwrap();
    let pid = serve.id();
    let exit = std::thread::spawn(move || serve.wait().unwrap());
    wait_for("the first line", || {
        place.read("serve.log.1").contains(" listening on ")
    });
    let first = place.read("serve.log.1");
    assert!(
        first.contains(&format!("Z serve {pid} listening on ")),
        "{first}"
    );

    place.append_filler("serve.log", LOG_MAX + 1);
    wait_for("serve to roll the log it moved to", || {
        place.read("serve.log.1").len() > LOG_MAX
    });
    place.ok(&["serve", "--stop"]);
    assert!(exit.join().unwrap().success());
    let stopped = format!("Z serve {pid} stopped");
    assert!(place.log().contains(&stopped), "{}", place.log());
}

#[test]
fn the_restart_after_a_crash_keeps_an_over_limit_log() {
    let place = Place::new();
    place.ok(&["serve"]);
    let pid = place.pid();
    place.kill_serve();
    place.append_filler("serve.log", LOG_MAX);
    place.ok(&["serve"]);
    let older = place.read("serve.log.1");
    assert!(older.contains(&format!("serve {pid} listening on ")));
    let ended = format!("serve {pid} ended without stopping");
    assert!(place.log().contains(&ended), "{}", place.log());
}

#[test]
fn a_history_that_passes_its_limit_while_serve_runs_rolls() {
    let place = Place::new();
    let status = |state: &str| {
        format!(
            "{{\"v\":1,\"type\":\"status\",\"session_id\":\"session:api\",\"block_id\":\"block:a\",\
             \"record_id\":\"\",\"record\":{{\"app\":\"claude-code\",\"state\":\"{state}\",\
             \"updated_at\":\"2026-01-01T00:00:01Z\"}}}}\n"
        )
    };
    let block = r#"{"block_id":"block:a","label":"seat-a","title":"","process":{},"records":[{"app":"claude-code","state":"working","updated_at":"2026-01-01T00:00:00Z"}]}"#;
    let snapshot = format!(
        "{{\"v\":1,\"type\":\"snapshot\",\"rex_version\":\"0\",\"sessions\":[{{\"session_id\":\"session:api\",\
         \"label\":\"api\",\"windows\":[{{\"window_id\":\"window:w\",\"label\":\"main\",\"blocks\":[{block}]}}]}}]}}\n"
    );
    let events = [status("done"), status("working"), status("blocked")].concat();
    std::fs::write(place.at("snapshot"), snapshot + &events).unwrap();
    place.append_filler("transitions.jsonl", HISTORY_MAX - 10);
    place.ok(&["serve"]);
    wait_for("the last change", || {
        place
            .read("transitions.jsonl")
            .contains(r#""to":"blocked""#)
    });
    let older = place.read("transitions.jsonl.1");
    assert!(older.len() > HISTORY_MAX && older.contains(r#""to":"done""#));
    assert_eq!(place.read("transitions.jsonl").lines().count(), 2);
    assert_eq!(mode(place.file("transitions.jsonl")), 0o600);
}

#[cfg(target_os = "linux")]
fn running(pid: i32) -> bool {
    let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).unwrap_or_default();
    stat.rsplit_once(") ")
        .is_some_and(|(_, rest)| !rest.starts_with('Z'))
}

#[cfg(target_os = "linux")]
#[test]
fn the_serve_after_a_crash_stops_the_observer_the_dead_one_left() {
    let place = Place::new();
    place.ok(&["serve"]);
    let observer = place.observer();
    let serve = place.record()["pid"].as_i64().unwrap() as i32;
    assert_eq!(unsafe { libc::kill(serve, libc::SIGKILL) }, 0);
    wait_for("the killed serve to be gone", || !running(serve));
    assert!(running(observer), "it outlives its serve for a while");

    place.ok(&["serve"]);
    let stopped = format!("sweep: stopped observer {observer} left by serve {serve}");
    wait_for("the sweep line", || place.log().contains("sweep: "));
    assert!(place.log().contains(&stopped), "{}", place.log());
    wait_for("the old observer to end", || !running(observer));
}

#[cfg(target_os = "linux")]
#[test]
fn an_observer_of_another_live_serve_is_left_alone() {
    let other = Place::new();
    other.ok(&["serve"]);
    let theirs = other.observer();

    let place = Place::new();
    std::fs::create_dir_all(place.file("")).unwrap();
    let record =
        serde_json::json!({ "pid": 999_999, "rex": other.at("rex"), "children": [theirs] });
    std::fs::write(place.file("serve.lock"), record.to_string()).unwrap();
    place.ok(&["serve"]);
    wait_for("the sweep line", || place.log().contains("sweep: "));
    let skipped = format!("sweep: skipped pid {theirs}: parent ");
    assert!(place.log().contains(&skipped), "{}", place.log());
    assert!(running(theirs), "the other serve's observer still runs");
}
