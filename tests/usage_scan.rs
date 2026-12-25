//! serve keeps the usage file of every live tmux pane. Each test has its own state dir, a
//! stand-in for rex and its own tmux servers, all ended with it.

use std::fs::File;
use std::io::Read;
use std::os::fd::{AsRawFd, FromRawFd};
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::UnixStream;
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::Mutex;
use std::time::{Duration, Instant, SystemTime};

use serde_json::{Value, json};

/// Ends when nobody reads it, so no observer is left behind.
const REX: &str = r#"#!/bin/sh
case "$*" in
  "hosts --json") echo '{"hosts":[]}' ;;
  "do - --all"*)
    cat >/dev/null
    cat "$(dirname "$0")/panes.ndjson"
    while echo '{"v":1,"type":"tick"}'; do sleep 0.2; done
    ;;
  *) exit 64 ;;
esac
"#;

/// The tmux that serve runs. A server named `fails` or `cut` answers badly, and one named `ten-*`
/// has pid 10, as in a container of its own.
const TMUX: &str = r#"#!/bin/sh
echo "$2" >>"$(dirname "$0")/tmux.log"
unset XDG_STATE_HOME XDG_CONFIG_HOME
case "$2" in
  */fails) exit 1 ;;
  */cut) REAL "$@" | grep -v -e end -e '^pane [0-9]* %1'; exit 0 ;;
  */ten-*) REAL "$@" | sed -E 's/^(client|pane) [0-9]+ /\1 10 /'; exit 0 ;;
esac
exec REAL "$@"
"#;

const PS: &str = r#"#!/bin/sh
echo "$*" >>"$(dirname "$0")/ps.log"
exec /bin/ps "$@"
"#;

struct Place {
    dir: tempfile::TempDir,
    servers: Vec<Server>,
    panes: Vec<Value>,
    running: Vec<Child>,
}

#[derive(Clone)]
struct Server {
    name: &'static str,
    pid: i32,
}

impl Place {
    fn new() -> Self {
        let place = Self {
            dir: tempfile::Builder::new().prefix("rb").tempdir().unwrap(),
            servers: Vec::new(),
            panes: Vec::new(),
            running: Vec::new(),
        };
        let found = Command::new("sh")
            .args(["-c", "command -v tmux"])
            .output()
            .unwrap();
        let real = String::from_utf8(found.stdout).unwrap();
        assert!(!real.is_empty(), "these tests need tmux");
        for (name, script) in [
            ("rex", REX.to_owned()),
            ("tmux", TMUX.replace("REAL", real.trim())),
            ("ps", PS.to_owned()),
        ] {
            let path = place.dir.path().join(name);
            std::fs::write(&path, script).unwrap();
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        std::fs::create_dir_all(place.dir.path().join("state/rexboard/usage")).unwrap();
        place
    }

    fn command(&self, exe: &str) -> Command {
        let mut cmd = Command::new(exe);
        cmd.env("TMUX_TMPDIR", self.dir.path())
            .env("TERM", "xterm-256color")
            .env_remove("TMUX")
            .env_remove("TMUX_PANE")
            .env_remove("XDG_RUNTIME_DIR")
            .env_remove("REX_BLOCK");
        cmd
    }

    fn rexboard(&self) -> Command {
        let dir = self.dir.path();
        let mut cmd = self.command(env!("CARGO_BIN_EXE_rexboard"));
        cmd.env("XDG_STATE_HOME", dir.join("state"))
            .env("XDG_CONFIG_HOME", dir.join("config"))
            .env("REXBOARD_REX", dir.join("rex"));
        cmd
    }

    /// A server with a pane in each of two windows, `%0` and `%1`, which shows `%1`.
    fn server(&mut self, name: &'static str) -> Server {
        let out = self
            .command("tmux")
            .args([
                "-L",
                name,
                "-f",
                "/dev/null",
                "new-session",
                "-d",
                "sleep 300",
            ])
            .args([";", "new-window", "sleep 300"])
            .args([";", "display-message", "-p", "#{pid}"])
            .output()
            .unwrap();
        let pid = String::from_utf8(out.stdout).unwrap();
        let pid = pid
            .trim()
            .parse()
            .unwrap_or_else(|_| panic!("no server: {}", String::from_utf8_lossy(&out.stderr)));
        let server = Server { name, pid };
        self.servers.push(server.clone());
        server
    }

    /// A Rex pane with a tmux client in it, under a wrapper as OpenRig runs one, or alone.
    fn client(&mut self, server: &Server, wrapped: bool) {
        self.client_by(server.name, server.name, wrapped);
    }

    fn client_by(&mut self, socket: &str, label: &str, wrapped: bool) {
        let (after, process) = if wrapped {
            ("; exit", "sh")
        } else {
            ("", "tmux")
        };
        let exec = if wrapped { "" } else { "exec " };
        let line = format!("{exec}tmux -L {socket} attach{after}");
        let mut cmd = self.command("/bin/sh");
        cmd.args(["-c", &line]);
        let attached = || {
            let out = self
                .command("tmux")
                .args(["-L", socket, "list-clients"])
                .output()
                .unwrap();
            out.stdout.iter().filter(|&&b| b == b'\n').count()
        };
        let before = attached();
        let child = on_a_terminal(cmd);
        eventually("the client to attach", || attached() > before);
        self.pane(label, process, child.id());
        self.running.push(child);
    }

    fn pane(&mut self, label: &str, process: &str, pid: u32) {
        let id = format!("block:{}", self.panes.len());
        self.panes
            .push(json!({ "block_id": id, "label": label, "title": "",
            "process": { "name": process, "pid": pid }, "records": [] }));
    }

    fn serve(&mut self) {
        let snapshot = json!({ "v": 1, "type": "snapshot", "rex_version": "0.0.1-test",
            "sessions": [{ "session_id": "session:api", "label": "api", "windows": [{
                "window_id": "window:api", "label": "main", "blocks": self.panes }] }] });
        std::fs::write(
            self.dir.path().join("panes.ndjson"),
            format!("{snapshot}\n"),
        )
        .unwrap();
        let path = std::env::var("PATH").unwrap();
        let serve = self
            .rexboard()
            .args(["serve", "--foreground"])
            .env("PATH", format!("{}:{path}", self.dir.path().display()))
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        self.running.push(serve);
        // Before it listens, `ls` would start a serve of its own, without the stand-ins.
        let socket = self.dir.path().join("state/rexboard/serve.sock");
        eventually("serve to listen", || UnixStream::connect(&socket).is_ok());
    }

    fn file(&self, key: &str) -> PathBuf {
        let name = key.replace([':', '%'], "-");
        self.dir
            .path()
            .join(format!("state/rexboard/usage/{name}.json"))
    }

    /// The usage of a pane whose agent has been idle for half an hour.
    fn idle(&self, key: &str, ctx: u8) {
        let path = self.file(key);
        let usage = json!({ "key": key, "ts": "2020-01-01T00:00:00.000Z",
            "harness": "claude-code", "ctx_pct": ctx });
        let fresh = path.with_extension("fresh");
        std::fs::write(&fresh, usage.to_string()).unwrap();
        File::options()
            .write(true)
            .open(&fresh)
            .unwrap()
            .set_modified(SystemTime::now() - Duration::from_secs(30 * 60))
            .unwrap();
        std::fs::rename(fresh, path).unwrap();
    }

    fn has(&self, key: &str) -> bool {
        self.file(key).exists()
    }

    /// How many files serve has open between two scans.
    fn open_files(&self) -> usize {
        let serve = self.running.last().unwrap().id();
        let count = || match std::fs::read_dir(format!("/proc/{serve}/fd")) {
            Ok(files) => files.count(),
            Err(_) => {
                let list = Command::new("/usr/sbin/lsof")
                    .args(["-p", &serve.to_string()])
                    .output()
                    .unwrap();
                assert!(list.status.success(), "lsof of serve");
                list.stdout.iter().filter(|&&b| b == b'\n').count()
            }
        };
        let samples = (0..20).map(|_| {
            std::thread::sleep(Duration::from_millis(50));
            count()
        });
        samples.min().unwrap()
    }

    fn calls(&self, program: &str, about: &str) -> usize {
        std::fs::read_to_string(self.dir.path().join(format!("{program}.log")))
            .unwrap_or_default()
            .lines()
            .filter(|line| line.ends_with(about))
            .count()
    }

    /// The context figure of the row with this label.
    fn ctx(&self, label: &str) -> Value {
        let out = self
            .rexboard()
            .args(["ls", "--all", "--json"])
            .output()
            .unwrap();
        let rows: Vec<Value> = serde_json::from_slice(&out.stdout).unwrap_or_default();
        rows.iter()
            .find(|row| row["pane"] == label)
            .map_or(Value::Null, |row| row["usage"]["ctx_pct"].clone())
    }
}

impl Drop for Place {
    fn drop(&mut self) {
        for child in self.running.iter_mut().rev() {
            let _ = child.kill();
            let _ = child.wait();
        }
        for server in &self.servers {
            unsafe { libc::kill(server.pid, libc::SIGKILL) };
        }
    }
}

impl Server {
    fn key(&self, pane: &str) -> String {
        format!("tmux:{}:{}:{pane}", self.name, self.pid)
    }
}

/// Runs `cmd` on a pty that something reads.
fn on_a_terminal(mut cmd: Command) -> Child {
    static PTSNAME: Mutex<()> = Mutex::new(());
    let open = |name: &std::ffi::CStr| {
        let flags = libc::O_RDWR | libc::O_NOCTTY | libc::O_CLOEXEC;
        let fd = unsafe { libc::open(name.as_ptr(), flags) };
        assert!(fd >= 0, "no pty");
        unsafe { File::from_raw_fd(fd) }
    };
    let mut master = open(c"/dev/ptmx");
    // ptsname returns a static buffer that parallel tests would share.
    let guard = PTSNAME
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let slave = unsafe {
        assert_eq!(libc::grantpt(master.as_raw_fd()), 0);
        assert_eq!(libc::unlockpt(master.as_raw_fd()), 0);
        open(std::ffi::CStr::from_ptr(libc::ptsname(master.as_raw_fd())))
    };
    drop(guard);
    let size = libc::winsize {
        ws_row: 24,
        ws_col: 80,
        ws_xpixel: 0,
        ws_ypixel: 0,
    };
    unsafe { libc::ioctl(slave.as_raw_fd(), libc::TIOCSWINSZ, &raw const size) };
    let stdio = || Stdio::from(slave.try_clone().unwrap());
    let child = cmd
        .stdin(stdio())
        .stdout(stdio())
        .stderr(stdio())
        .spawn()
        .unwrap();
    std::thread::spawn(move || {
        let mut chunk = [0; 4096];
        while let Ok(1..) = master.read(&mut chunk) {}
    });
    child
}

fn eventually(what: &str, check: impl Fn() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(40);
    while !check() {
        assert!(Instant::now() < deadline, "timed out waiting for {what}");
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// The pid of a process that has ended.
fn ended() -> u32 {
    let mut child = Command::new("true").spawn().unwrap();
    child.wait().unwrap();
    child.id()
}

#[test]
fn an_idle_tmux_panes_usage_stays_while_the_pane_lives() {
    let mut place = Place::new();
    for (name, wrapped) in [("wrapped", true), ("plain", false)] {
        let server = place.server(name);
        place.client(&server, wrapped);
        place.idle(&server.key("%1"), 41);
        place.idle(&server.key("%0"), 42);
        place.idle(&server.key("%9"), 43);
    }
    let gone = format!("tmux:seats:{}:%0", ended());
    place.idle(&gone, 44);
    place.serve();
    let servers = place.servers.clone();
    eventually("the files of closed panes to go", || {
        !place.has(&gone) && servers.iter().all(|server| !place.has(&server.key("%9")))
    });
    for server in &servers {
        let name = server.name;
        assert!(place.has(&server.key("%1")), "{name}: the pane it shows");
        assert!(place.has(&server.key("%0")), "{name}: a pane not shown");
        eventually("the row's own figure", || place.ctx(name) == 41);
    }
}

#[test]
fn clients_that_reach_one_server_by_two_socket_names_both_show_their_figures() {
    let mut place = Place::new();
    let server = place.server("seats");
    let sockets = std::fs::read_dir(place.dir.path())
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .find(|path| path.join("seats").exists())
        .unwrap();
    std::os::unix::fs::symlink("seats", sockets.join("via-link")).unwrap();
    place.client_by("seats", "by-name", true);
    place.client_by("via-link", "by-link", true);
    place.idle(&server.key("%1"), 45);
    place.serve();
    for label in ["by-name", "by-link"] {
        eventually(label, || place.ctx(label) == 45);
    }
}

#[test]
fn a_row_never_shows_the_figures_of_an_ended_server_whose_pid_its_own_has_now() {
    let mut place = Place::new();
    let server = place.server("seats");
    place.client(&server, true);
    place.idle(&server.key("%1"), 41);
    for ended in ["older", "zold"] {
        place.idle(&format!("tmux:{ended}:{}:%1", server.pid), 99);
    }
    place.serve();
    eventually("the row's figure", || place.ctx("seats") != Value::Null);
    assert_eq!(place.ctx("seats"), 41);
}

#[test]
fn two_servers_with_one_pid_keep_their_own_figures_and_files() {
    let mut place = Place::new();
    let [a, b] = ["ten-a", "ten-b"].map(|name| place.server(name));
    // `%2`, which only this one has.
    let window = ["-L", "ten-a", "new-window", "-d", "sleep 300"];
    assert!(
        place
            .command("tmux")
            .args(window)
            .status()
            .unwrap()
            .success()
    );
    for (server, ctx) in [(&a, 41), (&b, 77)] {
        place.client(server, true);
        for pane in ["%1", "%2"] {
            place.idle(&format!("tmux:{}:10:{pane}", server.name), ctx);
        }
    }
    place.serve();
    eventually("the closed pane's file to go", || {
        !place.has("tmux:ten-b:10:%2")
    });
    let seen = place.calls("tmux", "/ten-b");
    eventually("another scan", || place.calls("tmux", "/ten-b") > seen + 1);
    assert_eq!(
        (place.ctx("ten-a"), place.ctx("ten-b")),
        (json!(41), json!(77))
    );
    for key in ["tmux:ten-a:10:%1", "tmux:ten-a:10:%2", "tmux:ten-b:10:%1"] {
        assert!(place.has(key), "{key}: its pane lives");
    }
}

#[test]
fn a_stuck_tmux_server_costs_serve_no_open_file_per_scan() {
    let mut place = Place::new();
    let server = place.server("stuck");
    place.client(&server, true);
    place.idle(&server.key("%1"), 51);
    place.serve();
    eventually("its figure", || place.ctx("stuck") == 51);
    let before = place.open_files();
    unsafe { libc::kill(server.pid, libc::SIGSTOP) };
    let seen = place.calls("tmux", "/stuck");
    eventually("three scans", || place.calls("tmux", "/stuck") >= seen + 4);
    let after = place.open_files();
    // One more for the call that waits now.
    assert!(after <= before + 1, "{before} open files, then {after}");
}

#[test]
fn a_tmux_server_that_does_not_answer_in_full_loses_no_file_and_holds_up_no_other() {
    let mut place = Place::new();
    let [healthy, stuck, fails, cut, alone] =
        ["healthy", "stuck", "fails", "cut", "alone"].map(|name| place.server(name));
    for server in [&healthy, &stuck, &fails, &cut] {
        place.client(server, true);
    }
    place.idle(&stuck.key("%1"), 51);
    place.serve();
    eventually("the stuck server's figure, before it is", || {
        place.ctx("stuck") == 51
    });
    unsafe { libc::kill(stuck.pid, libc::SIGSTOP) };
    for server in [&stuck, &fails, &cut, &alone, &healthy] {
        for pane in ["%0", "%1", "%9"] {
            place.idle(&server.key(pane), 52);
        }
    }
    // As from a server whose pid is of another namespace: no process here has it.
    let elsewhere = |server: &Server| format!("tmux:{}:{}:%0", server.name, ended());
    let unseen = [&stuck, &fails, &cut].map(elsewhere);
    unseen.iter().for_each(|key| place.idle(key, 53));
    eventually("the healthy server's closed pane's file to go", || {
        !place.has(&healthy.key("%9"))
    });
    let seen = place.calls("tmux", "/healthy");
    eventually("two more scans", || {
        place.calls("tmux", "/healthy") >= seen + 2
    });
    for server in [&stuck, &fails, &cut, &alone] {
        for pane in ["%0", "%1", "%9"] {
            assert!(place.has(&server.key(pane)), "{} {pane}", server.name);
        }
    }
    assert!(place.has(&healthy.key("%0")) && place.has(&healthy.key("%1")));
    for key in &unseen {
        assert!(place.has(key), "{key}: its server did not answer");
    }
    assert_eq!(place.ctx("stuck"), 52, "its client still shows that pane");
    assert_eq!(place.ctx("healthy"), 52);
    assert_eq!(place.calls("tmux", "/alone"), 0, "no client leads to it");
}

#[test]
fn a_scan_runs_one_tmux_for_a_server_and_no_process_for_each_pane() {
    let mut place = Place::new();
    let server = place.server("seats");
    for _ in 0..4 {
        place.client(&server, true);
    }
    place.idle(&server.key("%1"), 61);
    place.serve();
    eventually("three scans", || place.calls("tmux", "/seats") >= 3);
    let (ps, tmux) = (place.calls("ps", ""), place.calls("tmux", ""));
    if cfg!(target_os = "linux") {
        assert_eq!(ps, 0);
    } else {
        assert!(ps <= tmux + 1, "{ps} ps, {tmux} tmux");
    }
    assert_eq!(tmux, place.calls("tmux", "/seats"));
    std::thread::sleep(Duration::from_secs(4));
    let more = place.calls("tmux", "") - tmux;
    assert!((1..=3).contains(&more), "{more} in four seconds");
}

#[test]
fn with_only_agents_in_front_serve_does_not_look_for_tmux_and_keeps_its_files() {
    let mut place = Place::new();
    place.pane("agent", "claude", std::process::id());
    let gone = format!("tmux:seats:{}:%0", ended());
    place.idle(&gone, 71);
    place.idle("block:0", 72);
    place.idle("block:closed", 73);
    place.serve();
    eventually("the closed plain pane's file to go", || {
        !place.has("block:closed")
    });
    assert!(place.has(&gone), "nobody looked, so nothing is known of it");
    eventually("the agent's own figure", || place.ctx("agent") == 72);
    assert_eq!((place.calls("ps", ""), place.calls("tmux", "")), (0, 0));
}
