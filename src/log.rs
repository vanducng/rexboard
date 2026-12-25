use std::backtrace::{Backtrace, BacktraceStatus};
use std::io::Write;
use std::os::fd::AsFd;
use std::os::unix::fs::MetadataExt;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};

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

fn is_stderr(log: &Path) -> bool {
    let Ok(stderr) = std::io::stderr().as_fd().try_clone_to_owned() else {
        return false;
    };
    match (
        std::fs::File::from(stderr).metadata(),
        std::fs::metadata(log),
    ) {
        (Ok(a), Ok(b)) => (a.dev(), a.ino()) == (b.dev(), b.ino()),
        _ => false,
    }
}
