use std::collections::BTreeMap;
use std::fs::{self, File, OpenOptions};
use std::io::{Read, Seek, Write};
use std::os::fd::AsRawFd;
use std::os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use serde::{Deserialize, Serialize};
use serde_json::json;

use crate::board::{Memory, Transition};
use crate::error::{Error, Result};
use crate::rex;

/// `sun_path` is 104 bytes on macOS, including the closing NUL.
const SOCKET_MAX: usize = 103;
/// transitions.jsonl rolls over to transitions.jsonl.1 past this size.
pub const TRANSITIONS_MAX: u64 = 5 * 1024 * 1024;

pub struct Paths {
    pub socket: PathBuf,
    pub dir: PathBuf,
}

impl Paths {
    /// The socket sits beside serve.lock, so it depends only on what the lock depends on and
    /// every caller finds the one serve, whatever its TMPDIR or XDG_RUNTIME_DIR.
    pub fn find() -> Result<Self> {
        let dir = match std::env::var_os("XDG_STATE_HOME") {
            Some(dir) => PathBuf::from(dir).join("rexboard"),
            None => {
                let home = std::env::var_os("HOME")
                    .ok_or_else(|| Error::serve("neither XDG_STATE_HOME nor HOME is set"))?;
                PathBuf::from(home).join(".local/state/rexboard")
            }
        };
        let socket = dir.join("serve.sock");
        if socket.as_os_str().len() > SOCKET_MAX {
            return Err(Error::serve_with(
                format!(
                    "socket path {} is longer than {SOCKET_MAX} bytes; set a shorter XDG_STATE_HOME everywhere rexboard runs (it holds serve.lock, the socket and state.json)",
                    socket.display()
                ),
                &["rexboard ls --direct"],
            ));
        }
        Ok(Self { socket, dir })
    }

    pub fn create(&self) -> Result<()> {
        create_private_dir(&self.dir)
            .map_err(|err| Error::serve(format!("could not create {}: {err}", self.dir.display())))
    }

    /// Brings what an older rexboard left with looser modes down to the documented ones.
    pub fn tighten(&self) {
        if fs::symlink_metadata(&self.dir).is_ok_and(|m| m.is_symlink())
            && fs::metadata(&self.dir).is_ok_and(|m| m.permissions().mode() & 0o077 != 0)
        {
            eprintln!(
                "serve: {} is a symlink, so its mode stays wider than 0700",
                self.dir.display()
            );
        }
        tighten(&self.dir);
        let transitions = self.transitions();
        for file in [
            &self.log(),
            &older(&self.log()),
            &transitions,
            &older(&transitions),
        ] {
            tighten(file);
        }
        let usage = self.dir.join("usage");
        if fs::symlink_metadata(&usage).is_ok_and(|m| m.is_dir()) {
            tighten(&usage);
            for entry in fs::read_dir(&usage).into_iter().flatten().flatten() {
                tighten(&entry.path());
            }
        }
    }

    pub fn state(&self) -> PathBuf {
        self.dir.join("state.json")
    }

    pub fn transitions(&self) -> PathBuf {
        self.dir.join("transitions.jsonl")
    }

    pub fn log(&self) -> PathBuf {
        self.dir.join("serve.log")
    }

    pub fn lock(&self) -> PathBuf {
        self.dir.join("serve.lock")
    }

    /// Held by the one command replacing serve, so racing commands restart it once.
    pub fn restart(&self) -> PathBuf {
        self.dir.join("restart.lock")
    }

    /// The panes the user marked with `*`, kept by serve.
    pub fn favorites(&self) -> PathBuf {
        self.dir.join("favorites.json")
    }

    /// The letters a-z the user gave panes, kept by serve.
    pub fn letters(&self) -> PathBuf {
        self.dir.join("letters.json")
    }

    /// The board's own settings on this machine, such as whether the turn card is hidden.
    pub fn tui(&self) -> PathBuf {
        self.dir.join("tui.json")
    }
}

pub(crate) fn create_private_dir(dir: &Path) -> std::io::Result<()> {
    fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(dir)
}

fn tighten(path: &Path) {
    // Non-blocking, so opening a pipe does not wait for its writer.
    let done = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)
        .and_then(|file| {
            let meta = file.metadata()?;
            let mode = meta.permissions().mode() & 0o7777;
            let kept = mode & if meta.is_dir() { 0o700 } else { 0o600 };
            if kept == mode {
                return Ok(());
            }
            file.set_permissions(fs::Permissions::from_mode(kept))
        });
    // ELOOP is how O_NOFOLLOW refuses a symlink, which is left as it is.
    if let Err(err) = done
        && err.kind() != std::io::ErrorKind::NotFound
        && err.raw_os_error() != Some(libc::ELOOP)
    {
        eprintln!("serve: could not set the mode of {}: {err}", path.display());
    }
}

/// What serve.lock records: the serve and the observers it started.
#[derive(Debug, Default, Serialize, Deserialize)]
pub struct Record {
    pub pid: i32,
    #[serde(default)]
    pub rex: String,
    #[serde(default)]
    pub children: Vec<i32>,
}

/// The `flock` on serve.lock. Held for the life of serve; the kernel drops it if serve dies.
pub struct Lock {
    file: File,
}

impl Lock {
    /// Takes the lock, or returns None when another serve holds it. Also returns what the last
    /// holder recorded, for the startup sweep.
    pub fn take(path: &Path) -> Result<Option<(Self, Record)>> {
        let mut file = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .mode(0o600)
            .open(path)?;
        // A client's held() probe takes the lock for an instant, so a busy lock gets a few tries.
        let mut tries = 0;
        while unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } != 0 {
            let err = std::io::Error::last_os_error();
            if err.raw_os_error() != Some(libc::EWOULDBLOCK) {
                return Err(err.into());
            }
            tries += 1;
            if tries == 5 {
                return Ok(None);
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        let mut text = String::new();
        file.read_to_string(&mut text)?;
        let previous = serde_json::from_str(&text).unwrap_or_default();
        Ok(Some((Self { file }, previous)))
    }

    /// Waits up to `within` for the lock, or None when another holder keeps it that long;
    /// dropping it lets go.
    pub fn wait(path: &Path, within: std::time::Duration) -> Result<Option<Self>> {
        let file = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .mode(0o600)
            .open(path)?;
        let deadline = std::time::Instant::now() + within;
        while unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } != 0 {
            let err = std::io::Error::last_os_error();
            if err.raw_os_error() != Some(libc::EWOULDBLOCK) {
                return Err(err.into());
            }
            if std::time::Instant::now() >= deadline {
                return Ok(None);
            }
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        Ok(Some(Self { file }))
    }

    /// Whether a running serve holds the lock. A probe that gets it lets go at once.
    pub fn held(path: &Path) -> bool {
        let Ok(file) = File::open(path) else {
            return false;
        };
        let rc = unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_SH | libc::LOCK_NB) };
        rc != 0 && std::io::Error::last_os_error().raw_os_error() == Some(libc::EWOULDBLOCK)
    }

    /// One write at offset 0, then the length, so a reader never sees an empty file.
    pub fn write(&mut self, record: &Record) -> Result<()> {
        let body = serde_json::to_vec(record).map_err(std::io::Error::other)?;
        self.file.rewind()?;
        self.file.write_all(&body)?;
        self.file.set_len(body.len() as u64)?;
        Ok(())
    }
}

/// Stops observers a dead serve left behind. A recorded pid may have been reused, so each one
/// must still be a group leader running `rex ... do - --all --fail-fast`, orphaned or still a
/// child of the recorded serve.
pub fn sweep(previous: &Record) {
    for &pid in &previous.children {
        match observer(pid, previous) {
            Ok(()) => {
                unsafe { libc::kill(-pid, libc::SIGTERM) };
                eprintln!(
                    "sweep: stopped observer {pid} left by serve {}",
                    previous.pid
                );
            }
            Err(why) => eprintln!("sweep: skipped pid {pid}: {why}"),
        }
    }
}

fn ps(pid: i32, fields: &str) -> std::result::Result<String, String> {
    let mut cmd = Command::new("/bin/ps");
    cmd.args(["-o", fields, "-p", &pid.to_string()])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    let out = rex::spawn(&mut cmd)
        .and_then(std::process::Child::wait_with_output)
        .map_err(|err| format!("ps failed: {err}"))?;
    Ok(String::from_utf8_lossy(&out.stdout).trim().to_owned())
}

/// Under systemd an orphan goes to the user's own manager, not to init.
fn user_manager(pid: i32) -> bool {
    let uid = unsafe { libc::getuid() };
    ps(pid, "uid=,ppid=,comm=").is_ok_and(|line| is_user_manager(&line, uid))
}

fn is_user_manager(line: &str, uid: u32) -> bool {
    line.split_whitespace()
        .eq([uid.to_string().as_str(), "1", "systemd"])
}

fn observer(pid: i32, previous: &Record) -> std::result::Result<(), String> {
    let line = ps(pid, "ppid=,pgid=,command=")?;
    if line.is_empty() {
        return Err("no such process".into());
    }
    let mut fields = line.split_whitespace();
    let ppid: i32 = fields.next().and_then(|f| f.parse().ok()).unwrap_or(-1);
    let pgid: i32 = fields.next().and_then(|f| f.parse().ok()).unwrap_or(-1);
    let command = fields.collect::<Vec<_>>().join(" ");
    if pgid != pid {
        return Err(format!("not its own process group (pgid {pgid})"));
    }
    if ppid != 1 && ppid != previous.pid && !user_manager(ppid) {
        return Err(format!(
            "parent {ppid} is neither init, this user's systemd nor serve {}",
            previous.pid
        ));
    }
    if previous.rex.is_empty() || !command.starts_with(&previous.rex) {
        return Err(format!("command is not the recorded rex CLI: {command}"));
    }
    if !command.ends_with("do - --all --fail-fast") {
        return Err(format!("command is not an observer: {command}"));
    }
    Ok(())
}

/// state.json: what serve remembers of each pane, and the last two jumps, older first.
#[derive(Debug, Default, Deserialize)]
pub struct Saved {
    pub panes: BTreeMap<String, Memory>,
    #[serde(default)]
    pub jumps: Vec<String>,
}

pub fn load(path: &Path) -> Saved {
    match fs::read_to_string(path) {
        Ok(text) => serde_json::from_str::<Saved>(&text).unwrap_or_else(|err| {
            eprintln!("warning: ignoring {}: {err}", path.display());
            Saved::default()
        }),
        Err(_) => Saved::default(),
    }
}

/// Writes state.json through a temp file and a rename, so a crash never leaves half a file.
pub fn save(path: &Path, panes: &BTreeMap<String, Memory>, jumps: &[String]) -> Result<()> {
    let tmp = path.with_extension("json.tmp");
    let body = json!({ "v": 1, "panes": panes, "jumps": jumps });
    fs::write(&tmp, body.to_string())?;
    fs::set_permissions(&tmp, fs::Permissions::from_mode(0o600))?;
    fs::rename(&tmp, path)?;
    Ok(())
}

pub fn append(path: &Path, transitions: &[Transition]) -> Result<()> {
    if transitions.is_empty() {
        return Ok(());
    }
    let mut file = match roll(path, TRANSITIONS_MAX) {
        Ok(Some(new)) => new,
        _ => open_append(path)?,
    };
    let mut text = String::new();
    for transition in transitions {
        text.push_str(&serde_json::to_string(transition).map_err(std::io::Error::other)?);
        text.push('\n');
    }
    file.write_all(text.as_bytes())?;
    Ok(())
}

pub fn open_append(path: &Path) -> std::io::Result<File> {
    OpenOptions::new()
        .create(true)
        .append(true)
        .mode(0o600)
        .open(path)
}

/// The one older file kept beside a rolled one.
pub fn older(path: &Path) -> PathBuf {
    let mut name = path.as_os_str().to_owned();
    name.push(".1");
    name.into()
}

/// Over `max`, renames `path` to its older file and opens a new one; if that fails, renames back.
pub fn roll(path: &Path, max: u64) -> std::io::Result<Option<File>> {
    roll_with(path, max, open_append)
}

fn roll_with(
    path: &Path,
    max: u64,
    open: impl FnOnce(&Path) -> std::io::Result<File>,
) -> std::io::Result<Option<File>> {
    let over = || fs::metadata(path).ok().filter(|m| m.len() > max);
    let (Some(_), Ok(current)) = (over(), File::open(path)) else {
        return Ok(None);
    };
    if unsafe { libc::flock(current.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } != 0 {
        let err = std::io::Error::last_os_error();
        return match err.kind() {
            std::io::ErrorKind::WouldBlock => Ok(None),
            _ => Err(err),
        };
    }
    let held = current.metadata()?;
    if over().is_none_or(|m| m.ino() != held.ino()) {
        return Ok(None);
    }
    let older = older(path);
    fs::rename(path, &older)?;
    open(path).map(Some).inspect_err(|_| {
        let _ = fs::rename(&older, path);
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn gone() -> Transition {
        Transition {
            at: "2026-01-01T00:00:00Z".into(),
            host: "local".into(),
            block_id: "block:a".into(),
            from: "working".into(),
            to: "done".into(),
            kind: None,
        }
    }

    #[test]
    fn a_history_that_cannot_be_rolled_still_takes_the_line() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("transitions.jsonl");
        let old = "x".repeat(usize::try_from(TRANSITIONS_MAX).unwrap() + 1);
        fs::write(&path, &old).unwrap();
        // A file cannot be renamed over a folder, so the roll fails.
        fs::create_dir_all(older(&path).join("kept")).unwrap();
        append(&path, &[gone()]).unwrap();
        let text = fs::read_to_string(&path).unwrap();
        assert!(text.len() > old.len() && text.contains("block:a"));
    }

    #[test]
    fn only_this_users_own_systemd_may_have_adopted_an_observer() {
        assert!(is_user_manager(" 1000     1 systemd", 1000));
        for other in [
            "1001 1 systemd",
            "0 0 systemd",
            "1000 4242 systemd",
            "1000 1 rexboard",
            "1000 1 systemd-run",
            "",
        ] {
            assert!(!is_user_manager(other, 1000), "{other:?}");
        }
    }

    #[test]
    fn two_rolls_at_once_keep_the_lines() {
        for _ in 0..500 {
            let dir = tempfile::tempdir().unwrap();
            let path = dir.path().join("serve.log");
            fs::write(&path, "the last lines").unwrap();
            let start = std::sync::Barrier::new(2);
            std::thread::scope(|scope| {
                for _ in 0..2 {
                    scope.spawn(|| {
                        start.wait();
                        let _ = roll(&path, 1);
                    });
                }
            });
            assert_eq!(fs::read_to_string(older(&path)).unwrap(), "the last lines");
        }
    }

    #[test]
    fn a_roll_that_cannot_make_the_new_file_puts_the_old_one_back() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("serve.log");
        fs::write(&path, "the last lines").unwrap();
        let failed = roll_with(&path, 1, |_| Err(std::io::ErrorKind::StorageFull.into()));
        assert!(failed.is_err());
        assert_eq!(fs::read_to_string(&path).unwrap(), "the last lines");
        assert!(!older(&path).exists());
    }
}
