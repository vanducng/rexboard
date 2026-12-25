use std::backtrace::{Backtrace, BacktraceStatus};
use std::fs::File;
use std::io::Write;
use std::mem::ManuallyDrop;
use std::os::fd::{AsRawFd, FromRawFd, RawFd};
use std::os::unix::fs::MetadataExt;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};

use crate::state;

/// serve.log rolls over to serve.log.1 past this size.
pub(crate) const MAX: u64 = 1024 * 1024;

static DATED: AtomicBool = AtomicBool::new(false);

// Shadows std's so that this crate's eprintln! lines are dated when stderr is serve.log.
macro_rules! eprintln {
    ($($arg:tt)*) => {
        $crate::log::stderr(format_args!($($arg)*))
    };
}

pub(crate) fn stderr(message: std::fmt::Arguments) {
    if DATED.load(Ordering::Relaxed) {
        let _ = std::io::stderr().write_all(dated(&message.to_string()).as_bytes());
    } else {
        ::std::eprintln!("{message}");
    }
}

/// Each line of `message`, the UTC time to the millisecond before it and a newline after.
pub(crate) fn dated(message: &str) -> String {
    let at = chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, true);
    message
        .strip_suffix('\n')
        .unwrap_or(message)
        .split('\n')
        .map(|line| format!("{at} {line}\n"))
        .collect()
}

/// Dates what this process says on stderr, panics included, when its stderr is `log` itself.
pub(crate) fn date_if_stderr_is(log: &Path) {
    if !is_stderr(log) {
        return;
    }
    DATED.store(true, Ordering::Relaxed);
    std::panic::set_hook(Box::new(|panic| {
        let thread = std::thread::current();
        let name = thread.name().unwrap_or("<unnamed>");
        let trace = Backtrace::capture();
        if trace.status() == BacktraceStatus::Captured {
            eprintln!("thread '{name}' {panic}\n{trace}");
        } else {
            eprintln!("thread '{name}' {panic}");
        }
    }));
}

/// Keeps serve's stderr on `log` and within MAX, even after a rename, if it was the log at start.
pub(crate) fn keep_within_limit(log: &Path) {
    static SAID: AtomicBool = AtomicBool::new(false);
    if DATED.load(Ordering::Relaxed)
        && let Err(err) = repoint_or_roll(log, MAX, libc::STDERR_FILENO)
        && !SAID.swap(true, Ordering::Relaxed)
    {
        eprintln!(
            "serve: could not keep {} within its limit: {err}",
            log.display()
        );
    }
}

fn repoint_or_roll(log: &Path, max: u64, fd: RawFd) -> std::io::Result<()> {
    let writing = open_as(fd);
    let new = if writing.is_some() && named(log) == writing {
        state::roll(log, max)?
    } else {
        Some(state::open_append(log)?)
    };
    let Some(new) = new else {
        return Ok(());
    };
    if fd == libc::STDERR_FILENO && writing.is_some() && open_as(libc::STDOUT_FILENO) == writing {
        move_to(&new, libc::STDOUT_FILENO)?;
    }
    move_to(&new, fd)
}

/// macOS refuses a write that meets dup2, so serve's writes wait on the stderr lock meanwhile.
fn move_to(file: &File, fd: RawFd) -> std::io::Result<()> {
    let _held = std::io::stderr().lock();
    if unsafe { libc::dup2(file.as_raw_fd(), fd) } < 0 {
        return Err(std::io::Error::last_os_error());
    }
    Ok(())
}

fn open_as(fd: RawFd) -> Option<(u64, u64)> {
    let file = ManuallyDrop::new(unsafe { File::from_raw_fd(fd) });
    file.metadata().ok().map(|m| (m.dev(), m.ino()))
}

fn named(path: &Path) -> Option<(u64, u64)> {
    std::fs::metadata(path).ok().map(|m| (m.dev(), m.ino()))
}

fn is_stderr(log: &Path) -> bool {
    let stderr = open_as(libc::STDERR_FILENO);
    stderr.is_some() && (named(log) == stderr || named(&state::older(log)) == stderr)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;
    use std::sync::atomic::AtomicUsize;

    #[test]
    fn every_line_written_during_a_roll_is_in_one_of_the_two_files() {
        let dir = tempfile::tempdir().unwrap();
        let log = dir.path().join("serve.log");
        let stderr = state::open_append(&log).unwrap();
        let fd = stderr.as_raw_fd();
        let written = Arc::new(AtomicUsize::new(0));
        let count = Arc::clone(&written);
        let writer = std::thread::spawn(move || {
            let mut stderr = ManuallyDrop::new(unsafe { File::from_raw_fd(fd) });
            for n in 0..20_000 {
                let _held = std::io::stderr().lock();
                stderr.write_all(format!("line {n}\n").as_bytes()).unwrap();
                count.store(n + 1, Ordering::SeqCst);
            }
        });
        while written.load(Ordering::SeqCst) < 1000 {
            std::thread::yield_now();
        }
        repoint_or_roll(&log, 1000, fd).unwrap();
        writer.join().unwrap();
        let older = std::fs::read_to_string(state::older(&log)).unwrap();
        let newer = std::fs::read_to_string(&log).unwrap();
        let all: Vec<&str> = older.lines().chain(newer.lines()).collect();
        assert_eq!(all.len(), 20_000);
        assert!(
            all.iter()
                .enumerate()
                .all(|(n, line)| *line == format!("line {n}"))
        );
        assert!(
            !older.is_empty() && !newer.is_empty(),
            "the roll fell among the writes"
        );
    }

    #[test]
    fn a_log_that_cannot_be_rolled_is_written_on() {
        let dir = tempfile::tempdir().unwrap();
        let log = dir.path().join("serve.log");
        let mut stderr = state::open_append(&log).unwrap();
        stderr.write_all(b"before\n").unwrap();
        std::fs::create_dir_all(state::older(&log).join("kept")).unwrap();
        assert!(repoint_or_roll(&log, 1, stderr.as_raw_fd()).is_err());
        stderr.write_all(b"after\n").unwrap();
        assert_eq!(std::fs::read_to_string(&log).unwrap(), "before\nafter\n");
    }
}
