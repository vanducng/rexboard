//! A board that is open when serve goes away: it joins the next serve that runs, starts one only
//! after a crash, and never touches one that runs. Every board runs on a pty with its own state
//! dir and a stand-in for rex.

use std::fs::File;
use std::io::{BufRead, BufReader, Read, Write};
use std::os::fd::{AsRawFd, FromRawFd};
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::UnixListener;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// The seat's label before and after serve goes away.
const FIRST: &str = "seat-first";
const SECOND: &str = "seat-second";

const ROWS: usize = 24;
const COLS: usize = 80;

/// Longer than the first wait before a start, with room for a loaded machine.
const PAST_THE_FIRST_START: Duration = Duration::from_secs(4);

/// Stands in for the rex CLI. Its observer sends a tick five times a second and ends when nobody
/// reads it, as the real one does at its next line, so a serve that is killed leaves none behind.
const REX: &str = r#"#!/bin/sh
host=studio
if [ "$1" = -S ]; then host=$2; shift 2; fi
case "$*" in
  "hosts --json") echo '{"hosts":[{"host":{"label":"mini"}}]}' ;;
  "do - --all"*)
    cat >/dev/null
    cat "$(dirname "$0")/$host.ndjson"
    while echo '{"v":1,"type":"tick"}'; do sleep 0.2; done
    ;;
  *) exit 64 ;;
esac
"#;

/// A state dir of its own. Whatever runs on it is ended with the test, passed or failed.
struct Place {
    dir: tempfile::TempDir,
}

impl Place {
    fn new() -> Self {
        let place = Self {
            dir: tempfile::Builder::new().prefix("rb").tempdir().unwrap(),
        };
        place.seat(FIRST);
        let rex = place.dir.path().join("rex");
        std::fs::write(&rex, REX).unwrap();
        std::fs::set_permissions(&rex, std::fs::Permissions::from_mode(0o755)).unwrap();
        std::fs::write(
            place.dir.path().join("studio.ndjson"),
            "{\"v\":1,\"type\":\"snapshot\",\"rex_version\":\"0.0.1-test\",\"sessions\":[]}\n",
        )
        .unwrap();
        place
    }

    /// The label of mini's one pane, as the next serve will see it. A board that shows a label
    /// given after serve went away has live rows, not the ones it had.
    fn seat(&self, label: &str) {
        let snapshot = serde_json::json!({ "v": 1, "type": "snapshot", "rex_version": "0.0.1-test",
            "sessions": [{ "session_id": "session:web", "label": "web", "windows": [{
                "window_id": "window:web", "label": "main", "blocks": [
                    { "block_id": "block:seat", "label": label, "title": "", "process": {},
                      "records": [{ "state": "blocked", "kind": "permission", "app": "claude-code",
                                    "msg": "Allow Bash?", "updated_at": "2026-01-01T00:00:00Z" }] }
                ] }] }] });
        std::fs::write(self.dir.path().join("mini.ndjson"), format!("{snapshot}\n")).unwrap();
    }

    fn file(&self, name: &str) -> PathBuf {
        self.dir.path().join("state/rexboard").join(name)
    }

    fn command(&self, exe: &Path) -> Command {
        let dir = self.dir.path();
        let mut cmd = Command::new(exe);
        cmd.env("XDG_STATE_HOME", dir.join("state"))
            .env("XDG_CONFIG_HOME", dir.join("config"))
            .env("TMPDIR", dir)
            .env("REXBOARD_REX", dir.join("rex"))
            .env("REXBOARD_NO_USAGE_REPORT", "1")
            .env("TERM", "xterm-256color")
            .env_remove("XDG_RUNTIME_DIR")
            .env_remove("REX_BLOCK")
            .env_remove("REX_CLIENT");
        cmd
    }

    fn run(&self, args: &[&str]) -> String {
        let out = self.command(rexboard()).args(args).output().unwrap();
        String::from_utf8(out.stdout).unwrap()
    }

    fn log(&self) -> String {
        std::fs::read_to_string(self.file("serve.log")).unwrap_or_default()
    }

    fn starts(&self) -> usize {
        self.log().matches(" listening on ").count()
    }

    fn pid(&self) -> i32 {
        recorded(&self.file("serve.lock"))["pid"].as_i64().unwrap() as i32
    }

    fn observers(&self) -> Vec<i32> {
        let record = recorded(&self.file("serve.lock"));
        let pids = record["children"].as_array().unwrap().iter();
        pids.map(|pid| pid.as_i64().unwrap() as i32).collect()
    }

    fn held(&self) -> bool {
        held(&self.file("serve.lock"))
    }

    /// Kills serve as the system does when memory runs out.
    fn crash(&self) {
        let pid = self.pid();
        unsafe { libc::kill(pid, libc::SIGKILL) };
        eventually("serve to be gone", || !self.held() || self.pid() != pid);
    }

    fn no_start_for(&self, time: Duration, starts: usize) {
        let until = Instant::now() + time;
        while Instant::now() < until {
            assert_eq!(self.starts(), starts, "{}", self.log());
            std::thread::sleep(Duration::from_millis(50));
        }
    }
}

impl Drop for Place {
    fn drop(&mut self) {
        let _ = self
            .command(rexboard())
            .args(["serve", "--stop"])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
        // A board may have started a serve just before it was killed. With a file where the state
        // dir was, one that comes now ends by itself, and one that has the lock is ended here.
        let (state, gone) = (self.dir.path().join("state"), self.dir.path().join("gone"));
        if std::fs::rename(&state, &gone).is_ok() {
            let _ = std::fs::write(&state, "");
            let lock = gone.join("rexboard/serve.lock");
            if held(&lock) {
                unsafe {
                    libc::kill(
                        recorded(&lock)["pid"].as_i64().unwrap() as i32,
                        libc::SIGKILL,
                    )
                };
            }
        }
    }
}

fn recorded(lock: &Path) -> serde_json::Value {
    serde_json::from_str(&std::fs::read_to_string(lock).unwrap()).unwrap()
}

/// Whether some process holds this lock file.
fn held(lock: &Path) -> bool {
    let Ok(file) = File::open(lock) else {
        return false;
    };
    unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_SH | libc::LOCK_NB) != 0 }
}

fn runs(pid: i32) -> bool {
    unsafe { libc::kill(pid, 0) == 0 }
}

/// A child killed when the test ends, stopped (SIGSTOP) or not.
struct Killed(Child);

impl Drop for Killed {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn rexboard() -> &'static Path {
    Path::new(env!("CARGO_BIN_EXE_rexboard"))
}

fn eventually(what: &str, check: impl Fn() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(30);
    while !check() {
        assert!(Instant::now() < deadline, "timed out waiting for {what}");
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// An open `rexboard board`, killed when the test ends.
struct Board {
    child: Child,
    keys: File,
    out: Arc<Mutex<Vec<u8>>>,
}

impl Board {
    fn open(place: &Place) -> Self {
        let board = Self::open_as(place, rexboard());
        board.shows(FIRST);
        board
    }

    fn open_as(place: &Place, exe: &Path) -> Self {
        let size = libc::winsize {
            ws_row: ROWS as u16,
            ws_col: COLS as u16,
            ws_xpixel: 0,
            ws_ypixel: 0,
        };
        let open = |name: &std::ffi::CStr| {
            let fd = unsafe {
                libc::open(
                    name.as_ptr(),
                    libc::O_RDWR | libc::O_NOCTTY | libc::O_CLOEXEC,
                )
            };
            assert!(fd >= 0, "no pty");
            unsafe { File::from_raw_fd(fd) }
        };
        let master = open(c"/dev/ptmx");
        let slave = {
            // ptsname returns a static buffer that parallel tests would share.
            static PTSNAME: Mutex<()> = Mutex::new(());
            let _guard = PTSNAME
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            unsafe {
                assert_eq!(libc::grantpt(master.as_raw_fd()), 0);
                assert_eq!(libc::unlockpt(master.as_raw_fd()), 0);
                open(std::ffi::CStr::from_ptr(libc::ptsname(master.as_raw_fd())))
            }
        };
        unsafe { libc::ioctl(slave.as_raw_fd(), libc::TIOCSWINSZ, &raw const size) };
        let stdio = || Stdio::from(slave.try_clone().unwrap());
        let child = place
            .command(exe)
            .arg("board")
            .stdin(stdio())
            .stdout(stdio())
            .stderr(stdio())
            .spawn()
            .unwrap();
        let out = Arc::new(Mutex::new(Vec::new()));
        let (sink, mut reader) = (out.clone(), master.try_clone().unwrap());
        std::thread::spawn(move || {
            let mut chunk = [0; 4096];
            while let Ok(n @ 1..) = reader.read(&mut chunk) {
                sink.lock().unwrap().extend_from_slice(&chunk[..n]);
            }
        });
        Self {
            child,
            keys: master,
            out,
        }
    }

    /// The screen as the terminal has it now. The board sends only the cells that changed, so its
    /// output alone can miss a letter that was there before.
    fn screen(&self) -> String {
        let out = String::from_utf8_lossy(&self.out.lock().unwrap()).into_owned();
        let mut cells = vec![vec![' '; COLS]; ROWS];
        let (mut row, mut col) = (0, 0);
        let mut chars = out.chars();
        while let Some(c) = chars.next() {
            if c != '\x1b' {
                if !c.is_control() && row < ROWS && col < COLS {
                    cells[row][col] = c;
                    col += 1;
                }
                continue;
            }
            if chars.next() != Some('[') {
                continue;
            }
            let mut args = String::new();
            let end = chars.by_ref().find(|c| {
                let end = ('@'..='~').contains(c);
                if !end {
                    args.push(*c);
                }
                end
            });
            match end {
                Some('H') => {
                    let mut at = args.split(';').map(|n| n.parse().unwrap_or(1));
                    row = at.next().unwrap_or(1) - 1;
                    col = at.next().unwrap_or(1) - 1;
                }
                Some('J') => cells = vec![vec![' '; COLS]; ROWS],
                _ => {}
            }
        }
        let lines = cells.iter().map(|line| line.iter().collect::<String>());
        lines.collect::<Vec<_>>().join("\n")
    }

    fn shows(&self, text: &str) {
        let deadline = Instant::now() + Duration::from_secs(30);
        while !self.screen().contains(text) {
            assert!(
                Instant::now() < deadline,
                "no {text:?} on:\n{}",
                self.screen()
            );
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    fn press(&mut self, keys: &str) {
        self.keys.write_all(keys.as_bytes()).unwrap();
    }
}

impl Drop for Board {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

#[test]
fn a_board_starts_serve_again_after_a_crash_and_shows_live_rows() {
    let place = Place::new();
    let board = Board::open(&place);
    place.seat(SECOND);
    place.crash();
    board.shows(SECOND);
    assert_eq!(place.starts(), 2);
    assert!(place.log().contains("serve died without stopping"));
}

#[test]
fn a_restart_leaves_one_set_of_observers() {
    let place = Place::new();
    let board = Board::open(&place);
    let both = || place.observers().len() == 2;
    eventually("an observer for each host", both);
    let first = place.observers();
    place.seat(SECOND);
    place.crash();
    board.shows(SECOND);
    eventually("the killed serve's observers to end", || {
        !first.iter().any(|&pid| runs(pid))
    });
    eventually("an observer for each host again", both);
    assert!(place.observers().iter().all(|&pid| runs(pid)));
}

#[test]
fn a_board_joins_a_serve_that_a_command_started() {
    let place = Place::new();
    let board = Board::open(&place);
    place.seat(SECOND);
    assert_eq!(place.run(&["serve", "--stop"]), "serve stopped\n");
    board.shows("serve stopped");
    place.run(&["ls"]);
    board.shows(SECOND);
    assert_eq!(place.starts(), 2, "the command's, and no other");
}

#[test]
fn a_serve_that_was_stopped_stays_stopped_until_r() {
    let place = Place::new();
    let mut board = Board::open(&place);
    place.seat(SECOND);
    place.run(&["serve", "--stop"]);
    board.shows("serve stopped");
    place.no_start_for(PAST_THE_FIRST_START, 1);
    assert!(!place.held());
    board.press("R");
    board.shows(SECOND);
}

#[test]
fn a_serve_ended_by_sigterm_stays_stopped() {
    let place = Place::new();
    let board = Board::open(&place);
    unsafe { libc::kill(place.pid(), libc::SIGTERM) };
    board.shows("serve stopped");
    place.no_start_for(PAST_THE_FIRST_START, 1);
}

#[test]
fn serve_stop_after_a_crash_keeps_serve_down_and_says_what_it_said() {
    let place = Place::new();
    let board = Board::open(&place);
    drop(board);
    place.crash();
    let record = std::fs::read_to_string(place.file("serve.lock")).unwrap();
    assert!(place.file("serve.sock").exists(), "a crash leaves it");
    assert_eq!(place.run(&["serve", "--stop"]), "serve is not running\n");
    assert!(!place.file("serve.sock").exists());
    assert_eq!(
        std::fs::read_to_string(place.file("serve.lock")).unwrap(),
        record,
        "the record does not name the command"
    );
    assert_eq!(
        place.run(&["--json", "serve", "--stop"]),
        "{\"ok\":true,\"running\":false}\n"
    );
    place.run(&["ls"]);
    assert!(place.held(), "and the next command starts serve as before");
}

#[test]
fn a_board_leaves_serve_down_when_it_is_stopped_after_a_crash() {
    let place = Place::new();
    let board = Board::open(&place);
    place.crash();
    place.run(&["serve", "--stop"]);
    let starts = place.starts();
    assert!(!place.held());
    board.shows("serve stopped");
    place.no_start_for(PAST_THE_FIRST_START, starts);
}

#[test]
fn several_boards_and_one_crash_give_one_serve() {
    let place = Place::new();
    let boards: Vec<Board> = (0..4).map(|_| Board::open(&place)).collect();
    place.seat(SECOND);
    place.crash();
    for board in &boards {
        board.shows(SECOND);
    }
    place.no_start_for(PAST_THE_FIRST_START, 2);
}

/// It holds the lock, its record names it, and it never binds its socket: `connect_or_start`
/// ends such a serve with SIGTERM.
#[test]
fn a_serve_that_holds_the_lock_and_does_not_answer_is_never_signalled() {
    let place = Place::new();
    let board = Board::open(&place);
    place.run(&["serve", "--stop"]);
    board.shows("serve stopped");
    // serve asks ps about each child of the last one before it binds: time to stop it there.
    let record =
        serde_json::json!({ "pid": 999_999, "rex": "rex", "children": vec![999_999; 400] });
    std::fs::write(place.file("serve.lock"), record.to_string()).unwrap();
    drop(UnixListener::bind(place.file("serve.sock")).unwrap());
    let mut stuck = Killed(
        place
            .command(rexboard())
            .args(["serve", "--foreground"])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap(),
    );
    let pid = i32::try_from(stuck.0.id()).unwrap();
    eventually("the lock to be taken", || {
        place.held() && place.pid() == pid
    });
    unsafe { libc::kill(pid, libc::SIGSTOP) };
    let starts = place.starts();
    place.no_start_for(PAST_THE_FIRST_START, starts);
    unsafe { libc::kill(pid, libc::SIGCONT) };
    std::thread::sleep(Duration::from_millis(500));
    let ended = stuck.0.try_wait().unwrap();
    assert!(ended.is_none(), "a signal was waiting for it: {ended:?}");
}

/// The running board's own file is gone, as after an upgrade in place.
#[test]
fn a_board_whose_binary_is_gone_says_once_that_it_cannot_start_serve_and_still_joins() {
    let place = Place::new();
    let beside = tempfile::tempdir_in(rexboard().parent().unwrap()).unwrap();
    let exe = beside.path().join("rexboard");
    std::fs::hard_link(rexboard(), &exe).unwrap();
    place.run(&["serve"]);
    let board = Board::open_as(&place, &exe);
    board.shows(FIRST);
    std::fs::remove_file(&exe).unwrap();
    place.seat(SECOND);
    place.crash();
    board.shows("could not restart serve");
    // A note stays for 3 s, and the next start is tried after 2: said again, it would still show.
    std::thread::sleep(PAST_THE_FIRST_START);
    assert!(!board.screen().contains("could not restart serve"));
    assert_eq!(place.starts(), 1);
    place.run(&["ls"]);
    board.shows(SECOND);
}

#[test]
fn a_serve_that_refuses_the_board_is_not_asked_again_and_again() {
    let place = Place::new();
    let board = Board::open(&place);
    place.run(&["serve", "--stop"]);
    board.shows("serve stopped");
    let listener = UnixListener::bind(place.file("serve.sock")).unwrap();
    let asked = Arc::new(Mutex::new(0));
    let count = asked.clone();
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            *count.lock().unwrap() += 1;
            // As serve does: a whole line read, the answer sent, the end left to the client.
            let stream = stream.unwrap();
            let mut lines = BufReader::new(&stream).lines();
            let _ = lines.next();
            let _ = (&stream).write_all(b"{\"v\":99,\"rows\":[]}\n");
            let _ = lines.next();
        }
    });
    board.shows("protocol version 99");
    std::thread::sleep(Duration::from_secs(5));
    let asked = *asked.lock().unwrap();
    assert!((1..=3).contains(&asked), "asked {asked} times");
}
