//! `rexboard hook`: an agent's hooks tell Rex its status. Rex learns it from OSC 7501, which
//! Claude Code and Codex send on their own straight in a Rex pane; inside tmux the sequence
//! stops at tmux, so the hook wraps it in tmux passthrough and writes it to the agent's pane.
//! It never fails the hook it runs in.

pub mod install;
pub mod report;

use std::io::{ErrorKind, Read, Write};
use std::os::unix::process::CommandExt;
use std::process::{Child, Command, ExitStatus, Stdio};
use std::time::{Duration, Instant};

use serde_json::Value;

use crate::error::Result;
use crate::extension::runner::kill_group;
use crate::harness::usage::{REPORT_ID as USAGE, Usage};
use report::{fields, osc, turn_record, wrap};

/// `rexboard hook HARNESS [EVENT]`, with the hook's JSON on stdin. EVENT fills in
/// `hook_event_name` when the JSON has none.
pub fn run(name: &str, event: Option<&str>) -> Result<()> {
    let harness = crate::harness::usage::named(name)?;
    let mut input = Vec::new();
    std::io::stdin().take(1 << 20).read_to_end(&mut input)?;
    let parsed: Option<Value> = if input.iter().all(u8::is_ascii_whitespace) {
        Some(Value::Object(Default::default()))
    } else {
        serde_json::from_slice::<Value>(&input).ok()
    };
    let Some(mut payload) = parsed else {
        log(None, None, "skipped: not JSON");
        return Ok(());
    };
    if !payload.is_object() {
        payload = Value::Object(Default::default());
    }
    if let Some(event) = event
        && payload["hook_event_name"].is_null()
    {
        payload["hook_event_name"] = event.into();
    }
    let name = payload["hook_event_name"].as_str().map(str::to_owned);
    let started = Instant::now();
    tell(harness.id(), name.as_deref(), &payload);
    // The status is told first. The usage file is kept either way, but the report to Rex only
    // while the hook is still quick: with tmux slow, two more commands could run it past the 5 s
    // its agent gives a hook.
    if harness
        .usage_hook()
        .is_some_and(|hook| Some(hook) == name.as_deref())
    {
        let quick = quick(status_took(started));
        crate::harness::usage::keep(harness, &payload, true, quick);
    }
    Ok(())
}

/// A hook reports usage to Rex only if the status took less than this: what is left of the 5 s an
/// agent gives a hook must cover the lock and two tmux commands of up to 2 s.
const REPORT_ONLY_IF_QUICK: Duration = Duration::from_millis(500);

fn quick(took: Duration) -> bool {
    took < REPORT_ONLY_IF_QUICK
}

/// How long the status took. Debug builds, which the tests run, let a test say it in
/// `REXBOARD_TEST_STATUS_TOOK_MS`, so the quick or slow path never depends on the machine; a
/// release build has no such input.
fn status_took(started: Instant) -> Duration {
    #[cfg(debug_assertions)]
    if let Some(ms) = env("REXBOARD_TEST_STATUS_TOOK_MS").and_then(|ms| ms.parse().ok()) {
        return Duration::from_millis(ms);
    }
    started.elapsed()
}

/// Writes the status to the agent's pane: wrapped for tmux and kept on the tmux pane for a
/// client that attaches later, or straight to the agent's tty in a Rex pane where the agent does
/// not report its own.
fn tell(app: &str, name: Option<&str>, event: &Value) {
    let pane = seat_pane();
    if pane.is_none() && env("REX_BLOCK").is_none() {
        return log(name, None, "skipped: not in tmux or Rex");
    }
    let Some(mut status) = report::status(event, app) else {
        return log(name, pane.as_deref(), "skipped: no status for this event");
    };
    let owns_status = pane.is_some() || app == "pi";
    let ask = (owns_status && name == Some("Stop"))
        .then(|| decision(event, &mut status))
        .flatten();
    let clearing = matches!(name, Some("UserPromptSubmit" | "SessionEnd"));
    let clear_ask = clearing || (owns_status && name == Some("Stop") && ask.is_none());
    let ask_record = if clear_ask {
        Some(fields(app, "clear", None, None, Some("ask")))
    } else {
        ask.as_deref()
            .map(|label| fields(app, "blocked", None, Some(label), Some("ask")))
    };
    let mut extra: Vec<String> = Vec::new();
    if owns_status {
        if clearing {
            extra.extend(name.and_then(|name| turn_record(app, name, &status)));
        }
        extra.extend(ask_record.clone());
    }
    let pairs = || fields(app, status.state, status.kind, status.msg.as_deref(), None);
    let Some(pane) = pane else {
        match app {
            "codex" => log(name, None, "skipped: codex reports to a Rex pane itself"),
            // Native pi reports may supersede this hook's report in a plain Rex pane.
            "pi" => match agent_tty() {
                Some((_, tty)) => {
                    let sequences: String = std::iter::once(pairs())
                        .chain(extra)
                        .map(|pairs| osc(&pairs))
                        .collect();
                    let wrote = if write(&tty, &sequences) {
                        "wrote"
                    } else {
                        "could not write"
                    };
                    log(
                        name,
                        None,
                        &format!("{wrote} {} to the Rex pane", status.state),
                    );
                }
                None => log(name, None, "skipped: no tty"),
            },
            // Claude reports its own state; its final message goes to a `turn` record.
            _ => {
                let record = name.and_then(|name| turn_record(app, name, &status));
                let what = match record.map(|record| (record, agent_tty())) {
                    None => "",
                    Some((_, None)) => "; no tty for its turn record",
                    Some((record, Some((_, tty)))) => {
                        if write(&tty, &osc(&record)) {
                            " and its turn record"
                        } else {
                            "; could not write its turn record"
                        }
                    }
                };
                log(
                    name,
                    None,
                    &format!("left the Rex pane {}{what}", status.state),
                );
            }
        }
        return;
    };
    let pairs = pairs();
    let mut options = vec![(
        "@rex_status",
        (status.state != "clear").then_some(pairs.as_str()),
    )];
    if let Some(ask) = &ask_record {
        options.push(("@rex_ask", (!clear_ask).then_some(ask.as_str())));
    }
    let Some(tty) = set_options(&pane, &options) else {
        return log(name, Some(&pane), "skipped: tmux gave no tty");
    };
    let sequences: String = std::iter::once(&pairs)
        .chain(&extra)
        .map(|p| wrap(p))
        .collect();
    let written = write(&tty, &sequences);
    let said = if written {
        format!("wrote {}", status.state)
    } else {
        format!("could not write {} to the pane", status.state)
    };
    log(name, Some(&pane), &said);
}

fn decision(event: &Value, status: &mut report::Status) -> Option<String> {
    let config = match crate::config::try_load() {
        Ok(config) => config,
        Err(bad) => {
            note(&bad.short);
            return None;
        }
    };
    let rule = config.hooks.ask?;
    let label = rule.label.as_deref().unwrap_or("decision");
    if rule.pattern.trim().is_empty() || report::one_line(label).trim().is_empty() {
        note("hooks.ask needs a non-blank pattern and label");
        return None;
    }
    let first = event["last_assistant_message"]
        .as_str()?
        .lines()
        .find(|line| !line.trim().is_empty())?;
    if !first.starts_with(&rule.pattern) {
        return None;
    }
    let msg = match rule.reply {
        Some(reply) if !reply.trim().is_empty() => format!("{first}\n{reply}"),
        _ => first.to_owned(),
    };
    status.state = "blocked";
    status.kind = Some("question");
    status.msg = Some(report::one_line(&msg));
    Some(report::one_line(label))
}

/// Tells Rex what the agent's last turn used: a `usage` sub-record beside its own status, so
/// serve on any host reads it with the row. Where it goes is where `tell` sends a status.
pub fn report_usage(app: &str, usage: &Usage) -> bool {
    let pairs = fields(app, "done", None, Some(&usage.to_report()), Some(USAGE));
    send_usage(&pairs)
}

/// The record's pairs to the agent's pane: wrapped for tmux, and kept on the tmux pane for a
/// client that attaches later, or straight to the agent's tty in a plain Rex pane. Anywhere else
/// it goes nowhere. Whether it reached the tty.
fn send_usage(pairs: &str) -> bool {
    if let Some(pane) = seat_pane() {
        set_options(&pane, &[("@rex_usage", Some(pairs))])
            .is_some_and(|tty| write(&tty, &wrap(pairs)))
    } else if env("REX_BLOCK").is_some()
        && let Some((_, tty)) = agent_tty()
    {
        write(&tty, &osc(pairs))
    } else {
        false
    }
}

/// `rexboard hooks replay SESSION`: re-sends the status, usage and ask label for a tmux
/// client that just attached to SESSION.
pub fn replay(session: &str) -> Result<()> {
    let rows = tmux(&[
        "list-panes",
        "-s",
        "-t",
        session,
        "-F",
        "#{pane_tty}|#{@rex_status}|#{@rex_usage}|#{@rex_ask}",
    ]);
    for row in rows.unwrap_or_default().lines() {
        let mut parts = row.splitn(4, '|');
        let Some(tty) = parts.next().filter(|tty| !tty.is_empty()) else {
            continue;
        };
        let sequences: String = parts.filter(|pairs| !pairs.is_empty()).map(wrap).collect();
        if !sequences.is_empty() {
            write(tty, &sequences);
        }
    }
    Ok(())
}

fn env(name: &str) -> Option<String> {
    std::env::var(name).ok().filter(|value| !value.is_empty())
}

/// The agent's tmux pane: TMUX_PANE, else, under a tmux TERM, the one pane on the agent's tty. A
/// launcher can start the agent without TMUX and TMUX_PANE while it still runs in a pane.
fn seat_pane() -> Option<String> {
    if let (Some(_), Some(pane)) = (env("TMUX"), env("TMUX_PANE")) {
        return Some(pane);
    }
    let term = env("TERM").unwrap_or_default();
    if !(term.starts_with("tmux") || term.starts_with("screen")) {
        return None;
    }
    let (_, tty) = agent_tty()?;
    let rows = tmux(&["list-panes", "-a", "-F", "#{pane_tty} #{pane_id}"])?;
    let panes: Vec<&str> = rows
        .lines()
        .filter_map(|row| row.strip_prefix(&format!("{tty} ")))
        .collect();
    (panes.len() == 1).then(|| panes[0].to_owned())
}

/// Hooks have no tty, so walk up to one, but never past an agent without one: a nested run.
fn agent_tty() -> Option<(u32, String)> {
    let mut pid = std::os::unix::process::parent_id();
    while pid > 1 {
        let row = output(
            &["ps", "/bin/ps"],
            &["-ww", "-o", "ppid=,tty=,args=", "-p", &pid.to_string()],
        )?;
        let mut words = row.split_whitespace();
        let (parent, tty) = (words.next()?, words.next()?);
        // `ps` names no terminal `??` on macOS and `?` on Linux.
        if !matches!(tty, "?" | "??") {
            return Some((pid, format!("/dev/{tty}")));
        }
        if is_agent(words) {
            return None;
        }
        pid = parent.parse().ok()?;
    }
    None
}

/// `codex app-server` is Codex's own helper, which may sit between a hook and the pane's Codex.
fn is_agent<'a>(mut args: impl Iterator<Item = &'a str>) -> bool {
    let base = |word: &'a str| word.rsplit('/').next().unwrap_or(word);
    let Some(mut program) = args.next().map(base) else {
        return false;
    };
    if program == "node" {
        let Some(script) = args.find(|arg| !arg.starts_with('-')) else {
            return false;
        };
        // Claude Code renames itself `claude`, but not with CLAUDE_CODE_DISABLE_TERMINAL_TITLE set.
        if script.contains("/@anthropic-ai/claude-code/")
            || script.contains("/@anthropic-ai/claude-agent-sdk/")
        {
            return true;
        }
        program = base(script);
    }
    match program {
        // Options and their values can come before the subcommand.
        "codex" => {
            let mut takes_name = false;
            args.find(|arg| {
                let named = matches!(*arg, "-p" | "--profile" | "-C" | "--cd");
                !std::mem::replace(&mut takes_name, named)
                    && matches!(*arg, "app-server" | "exec" | "e" | "review")
            }) != Some("app-server")
        }
        "pi" | "grok" => true,
        _ => {
            crate::harness::by_name("claude").is_some_and(|claude| claude.is_process(program))
                || program
                    .strip_prefix("grok-")
                    .is_some_and(|version| version.starts_with(|c: char| c.is_ascii_digit()))
        }
    }
}

const TMUX: [&str; 3] = ["tmux", "/opt/homebrew/bin/tmux", "/usr/local/bin/tmux"];

pub(crate) fn tmux(args: &[&str]) -> Option<String> {
    output(&TMUX, args)
}

/// The tty is asked first, so it survives an option that fails while running.
fn set_options(pane: &str, options: &[(&str, Option<&str>)]) -> Option<String> {
    let ask = ["display-message", "-p", "-t", pane, "#{pane_tty}"];
    let mut args = ask.to_vec();
    for &(name, value) in options {
        match value {
            Some(value) => args.extend([";", "set-option", "-p", "-t", pane, name, value]),
            None => args.extend([";", "set-option", "-p", "-u", "-t", pane, name]),
        }
    }
    let (done, out) = run_first(&TMUX, &args)?;
    let tty = out.lines().next().unwrap_or_default();
    if done || !tty.is_empty() {
        return Some(tty.to_owned());
    }
    // tmux refused the whole call: before 3.0 there is no `set-option -p`, or it is too long.
    tmux(&ask)
}

/// The first of `exes` that starts, its output without the final newline if it succeeds within
/// two seconds, as a hook must not hang its agent.
pub(crate) fn output(exes: &[&str], args: &[&str]) -> Option<String> {
    run_first(exes, args).and_then(|(done, out)| done.then_some(out))
}

fn run_first(exes: &[&str], args: &[&str]) -> Option<(bool, String)> {
    for exe in exes {
        let Ok(mut child) = Command::new(exe)
            .args(args)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .process_group(0)
            .spawn()
        else {
            continue;
        };
        let ended = wait_and_read(&mut child);
        if ended.is_none() {
            // `tmux` may be a script that runs the real one as its child.
            kill_group(child.id() as i32);
            let _ = child.wait();
        }
        let (status, out) = ended?;
        let out = String::from_utf8(out).ok()?;
        let out = out.strip_suffix('\n').unwrap_or(&out).to_owned();
        return Some((status.success(), out));
    }
    None
}

/// How `child` ended and all it wrote, or None after two seconds. The read never blocks: the pipe
/// of a tmux client is also held by its server, which may be stuck, so it may not end.
fn wait_and_read(child: &mut Child) -> Option<(ExitStatus, Vec<u8>)> {
    use std::os::fd::AsRawFd;
    let mut pipe = child.stdout.take()?;
    unsafe { libc::fcntl(pipe.as_raw_fd(), libc::F_SETFL, libc::O_NONBLOCK) };
    let mut deadline = Instant::now() + Duration::from_secs(2);
    let (mut out, mut open, mut status) = (Vec::new(), true, None);
    let mut chunk = [0; 16 * 1024];
    loop {
        if open {
            match pipe.read(&mut chunk) {
                Ok(0) => open = false,
                Ok(n) => out.extend_from_slice(&chunk[..n]),
                Err(err)
                    if matches!(err.kind(), ErrorKind::WouldBlock | ErrorKind::Interrupted) => {}
                Err(_) => return None,
            }
        }
        if status.is_none() {
            status = child.try_wait().ok()?;
            if status.is_some() {
                deadline = deadline.max(Instant::now() + Duration::from_millis(500));
            }
        }
        match status {
            Some(status) if !open => return Some((status, out)),
            _ if Instant::now() >= deadline => return None,
            _ if open => {
                let mut wait = libc::pollfd {
                    fd: pipe.as_raw_fd(),
                    events: libc::POLLIN,
                    revents: 0,
                };
                unsafe { libc::poll(&raw mut wait, 1, 5) };
            }
            // It closes the pipe just before it exits.
            _ => std::thread::sleep(Duration::from_millis(1)),
        }
    }
}

/// How long a write to a pane's tty may wait for room before it is dropped.
const WRITE_WAIT: Duration = Duration::from_millis(250);

/// Writes `text` to a pane's tty, appended as a terminal takes it, without ever blocking: a
/// terminal nobody reads fills up, and a hook or a status line must not stall its agent on it.
/// What does not fit within WRITE_WAIT is dropped. Whether all of it was written.
fn write(tty: &str, text: &str) -> bool {
    use std::os::fd::AsRawFd;
    use std::os::unix::fs::OpenOptionsExt;
    let Ok(file) = std::fs::OpenOptions::new()
        .append(true)
        .custom_flags(libc::O_NONBLOCK | libc::O_NOCTTY)
        .open(tty)
    else {
        return false;
    };
    let deadline = Instant::now() + WRITE_WAIT;
    let mut rest = text.as_bytes();
    while !rest.is_empty() {
        let n = unsafe { libc::write(file.as_raw_fd(), rest.as_ptr().cast(), rest.len()) };
        if n > 0 {
            rest = &rest[n as usize..];
            continue;
        }
        let room = deadline.saturating_duration_since(Instant::now());
        let full = matches!(
            std::io::Error::last_os_error().raw_os_error(),
            Some(libc::EAGAIN | libc::EINTR)
        );
        if !full || room.is_zero() {
            return false;
        }
        let mut wait = libc::pollfd {
            fd: file.as_raw_fd(),
            events: libc::POLLOUT,
            revents: 0,
        };
        unsafe { libc::poll(&raw mut wait, 1, room.as_millis().max(1) as i32) };
    }
    true
}

/// Notes an error in REXBOARD_HOOK_LOG, for the hook and status line commands that never fail.
pub fn note(error: &str) {
    log(None, None, &format!("error: {error}"));
}

/// With REXBOARD_HOOK_LOG set, one line per hook call: the event, which of TMUX, TMUX_PANE and
/// REX_BLOCK were set, the pane found, and what it did; never the hook's text.
fn log(event: Option<&str>, pane: Option<&str>, action: &str) {
    let Some(path) = env("REXBOARD_HOOK_LOG") else {
        return;
    };
    let set: Vec<&str> = ["TMUX", "TMUX_PANE", "REX_BLOCK"]
        .into_iter()
        .filter(|name| env(name).is_some())
        .collect();
    let set = if set.is_empty() {
        "-".to_owned()
    } else {
        set.join(",")
    };
    let line = format!(
        "{} {} env={set} pane={} {action}\n",
        chrono::Utc::now().format("%Y-%m-%dT%H:%M:%SZ"),
        event.unwrap_or("-"),
        pane.unwrap_or("-"),
    );
    if let Ok(mut file) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
    {
        let _ = file.write_all(line.as_bytes());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_command_past_its_limit_leaves_no_child_of_its_own() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        // One that waits for its child, and one that leaves it holding the pipe.
        for (name, then) in [("waits", "wait"), ("leaves", "exit 0")] {
            let (exe, pid) = (
                dir.path().join(name),
                dir.path().join(format!("{name}.pid")),
            );
            let script = format!(
                "#!/bin/sh\nsleep 30 &\necho $! >{}\n{then}\n",
                pid.display()
            );
            std::fs::write(&exe, script).unwrap();
            std::fs::set_permissions(&exe, std::fs::Permissions::from_mode(0o755)).unwrap();
            assert_eq!(output(&[exe.to_str().unwrap()], &[]), None, "{name}");
            let child: i32 = std::fs::read_to_string(pid)
                .unwrap()
                .trim()
                .parse()
                .unwrap();
            let runs = || unsafe { libc::kill(child, 0) == 0 };
            let deadline = Instant::now() + Duration::from_secs(5);
            while runs() && Instant::now() < deadline {
                std::thread::sleep(Duration::from_millis(20));
            }
            let left = runs();
            unsafe { libc::kill(child, libc::SIGKILL) };
            assert!(!left, "{name}: its child still runs");
        }
    }

    #[test]
    fn a_hook_is_quick_only_under_500_ms() {
        assert!(quick(Duration::from_millis(0)));
        assert!(quick(Duration::from_millis(499)));
        assert!(!quick(Duration::from_millis(500)));
        assert!(!quick(Duration::from_secs(2)));
    }

    #[test]
    fn a_write_to_a_terminal_nobody_reads_gives_up_within_its_short_wait() {
        use std::os::fd::AsRawFd;
        use std::os::unix::fs::OpenOptionsExt;
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("tty");
        let c_path = std::ffi::CString::new(path.to_str().unwrap()).unwrap();
        assert_eq!(unsafe { libc::mkfifo(c_path.as_ptr(), 0o600) }, 0);
        // A reader that never reads, and a writer that has filled the pipe.
        let _reader = std::fs::OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_NONBLOCK)
            .open(&path)
            .unwrap();
        let filler = std::fs::OpenOptions::new()
            .write(true)
            .custom_flags(libc::O_NONBLOCK)
            .open(&path)
            .unwrap();
        let chunk = [b'x'; 4096];
        while unsafe { libc::write(filler.as_raw_fd(), chunk.as_ptr().cast(), chunk.len()) } > 0 {}
        // The write alone is timed, not a process start: it waits its WRITE_WAIT and no longer.
        let started = Instant::now();
        assert!(!write(path.to_str().unwrap(), "more"));
        let took = started.elapsed();
        assert!(took >= WRITE_WAIT, "it waited for room: {took:?}");
        assert!(took < Duration::from_secs(3), "and gave up: {took:?}");
        // What a hook and its tmux commands leave of the 5 s an agent gives it is spent in two
        // writes at most (the status and the usage), so one wait must be a small part of it.
        assert!(WRITE_WAIT * 2 <= Duration::from_secs(1), "{WRITE_WAIT:?}");
    }
}
