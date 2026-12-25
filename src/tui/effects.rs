//! What the board's effects do, off its loop: reads of panes, jumps, closes, answers, seen, and
//! the messages that come back to the board, and serve's rows as they change.

use super::*;

use super::prefs::DEFAULT_TAIL as PEEK_LINES;

/// A peek of PEEK_LINES lines reads at most this much of the end of a pane (more lines scale it),
/// and gives up after PEEK_WITHIN.
const PEEK_BYTES: usize = 48 * 1024;

/// The same end with its colours: about 2x the bytes per line (2.0x on a Claude Code pane, 2.5x
/// on a coloured diff), so PEEK_LINES still fit at up to about 490 bytes a line.
const PEEK_VT_BYTES: usize = 96 * 1024;

const PEEK_WITHIN: Duration = Duration::from_secs(3);

/// Each peek takes the next number; one whose number is no longer the latest stops.
static PEEK_GEN: AtomicU64 = AtomicU64::new(0);

pub(super) enum Msg {
    Rows(Rows),
    Gone(String),
    Peek(String, std::result::Result<Vec<String>, String>),
    Say(String),
    /// A failure the footer shows in the alert role until the next key.
    Failed(String),
    Went(std::result::Result<String, String>),
    /// A jump asked the Rex app again: the app's name.
    Waiting(String),
    /// The pane `-` goes back to under `--once`, or why there is none.
    Back(std::result::Result<Box<Row>, String>),
    Screen(String, std::result::Result<Screen, String>),
    Sent {
        key: String,
        what: String,
        result: std::result::Result<(), String>,
    },
}

/// A message from a thread; a refused answer asks for the pane to be read again.
pub(super) fn apply(app: &mut App, msg: Msg) -> Option<Effect> {
    match msg {
        Msg::Rows(rows) => {
            app.config_bad = rows.config_problem.map(|bad| bad.short);
            app.set_extensions(rows.fields, rows.extensions);
            app.offered = rows.actions;
            app.set_rows(rows.rows, rows.hosts);
        }
        Msg::Gone(why) => {
            app.say(format!("{why} · R reconnects"));
            app.link = Link::Lost(why);
        }
        Msg::Peek(key, lines) => app.peeked(&key, lines),
        Msg::Say(text) => app.say(text),
        Msg::Failed(why) => app.failed = Some(why),
        Msg::Went(result) => app.went(result),
        Msg::Waiting(app_name) => app.waiting_for(&app_name),
        Msg::Back(Ok(row)) => app.chosen = Some(*row),
        Msg::Back(Err(why)) => app.went(Err(why)),
        Msg::Screen(key, screen) => app.screen(&key, screen),
        Msg::Sent { key, what, result } => return app.sent(&key, &what, result),
    }
    None
}

/// A jump from the board: it tells the board when the Rex app is slow, and `esc` can stop it
/// (whoever starts it calls `jump::rearm` first, so a stop that comes at once is not lost).
pub(super) fn go(row: &Row, tx: &Sender<Msg>) -> Result<()> {
    jump::go_with(
        row,
        &jump::Hooks {
            waiting: &|app| {
                let _ = tx.send(Msg::Waiting(app.to_owned()));
            },
            cancelled: &jump::given_up,
        },
    )
}

/// A jump given up with `esc` is a note, not a failure.
fn stopped(err: Error) -> Result<String> {
    match err {
        Error::Cancelled => Ok("stopped waiting for the Rex app".to_owned()),
        err => Err(err),
    }
}

pub(super) fn act(effect: Effect, tx: &Sender<Msg>, generation: &Arc<AtomicU64>) {
    let tx = tx.clone();
    match effect {
        Effect::Seen { key, label, state } => {
            thread::spawn(move || {
                let text = match client::call(&json!({ "cmd": "seen", "key": key })) {
                    Ok(_) => seen_message(&label, &state),
                    Err(err) => format!("seen failed: {err}"),
                };
                let _ = tx.send(Msg::Say(text));
            });
        }
        Effect::SeenAll(keys) => {
            thread::spawn(move || {
                let mut marked = 0;
                let mut failed = None;
                for key in keys {
                    match client::call(&json!({ "cmd": "seen", "key": key })) {
                        Ok(_) => marked += 1,
                        Err(err) => failed = Some(err),
                    }
                }
                let rows = if marked == 1 { "row" } else { "rows" };
                let text = match failed {
                    None => format!("{marked} done {rows} marked seen"),
                    Some(err) => format!("{marked} done {rows} marked seen; seen failed: {err}"),
                };
                let _ = tx.send(Msg::Say(text));
            });
        }
        Effect::Jump(row) => {
            jump::rearm();
            thread::spawn(move || {
                let result = go(&row, &tx)
                    .map(|()| format!("jumped to {}", path(&labels(&row, true), usize::MAX)))
                    .or_else(stopped)
                    .map_err(|err| err.to_string());
                let _ = tx.send(Msg::Went(result));
            });
        }
        Effect::GiveUp => jump::give_up(),
        Effect::Back => {
            jump::rearm();
            thread::spawn(move || {
                let result = jump::previous()
                    .and_then(|row| go(&row, &tx).map(|()| row))
                    .map(|row| format!("back to {}", path(&labels(&row, true), usize::MAX)))
                    .or_else(stopped)
                    .map_err(|err| err.to_string());
                let _ = tx.send(Msg::Went(result));
            });
        }
        Effect::Close(row) => {
            thread::spawn(move || {
                let place = path(&labels(&row, false), usize::MAX);
                let result = rex::locate()
                    .map_err(|err| format!("close failed: {err}"))
                    .and_then(|rex| send::close(&rex, &row.pane))
                    .map(|()| format!("closed {place} on {}", row.pane.host));
                let _ = tx.send(Msg::Went(result));
            });
        }
        Effect::Run { plan, title } => {
            thread::spawn(move || {
                let result = crate::extension::action::run(&plan)
                    .map(|out| format!("{title}: {}", if out.is_empty() { "done" } else { &out }))
                    .map_err(|why| format!("{title} failed: {why}"));
                let _ = tx.send(Msg::Went(result));
            });
        }
        Effect::Copy { text, shown } => {
            thread::spawn(move || {
                let _ = tx.send(match clipboard::copy(&text) {
                    Ok(()) => Msg::Say(format!("copied {shown}")),
                    Err(why) => Msg::Failed(format!("could not copy: {why}")),
                });
            });
        }
        Effect::Peek {
            key,
            host,
            session,
            block,
            vt,
            lines,
        } => {
            let mine = PEEK_GEN.fetch_add(1, Ordering::SeqCst) + 1;
            thread::spawn(move || {
                let current = || PEEK_GEN.load(Ordering::SeqCst) == mine;
                let lines = match rex::locate() {
                    Ok(rex) => peek(&rex, &host, &session, &block, (vt, lines), &|| !current()),
                    Err(err) => Some(Err(format!("peek failed: {err}"))),
                };
                if let Some(lines) = lines.filter(|_| current()) {
                    let _ = tx.send(Msg::Peek(key, lines));
                }
            });
        }
        Effect::Read {
            key,
            host,
            session,
            block,
        } => {
            thread::spawn(move || {
                let screen = rex::locate()
                    .map_err(|err| format!("reading the pane failed: {err}"))
                    .and_then(|rex| read(&rex, &host, &session, &block));
                let _ = tx.send(Msg::Screen(key, screen));
            });
        }
        Effect::Send {
            key,
            pane,
            expect,
            action,
            what,
        } => {
            thread::spawn(move || {
                let result = rex::locate()
                    .map_err(|err| format!("send failed: {err}; nothing sent"))
                    .and_then(|rex| send::send(&rex, &pane, &expect, &action));
                // A reply marks the row seen, as a jump does.
                if result.is_ok() {
                    let _ = client::call(&json!({ "cmd": "seen", "key": key }));
                }
                let _ = tx.send(Msg::Sent { key, what, result });
            });
        }
        Effect::SavePrefs(prefs) => {
            let saved = tui_json()
                .ok_or_else(|| "no state dir".to_owned())
                .and_then(|path| {
                    prefs::save(&path, &prefs).map_err(|err| format!("{}: {err}", path.display()))
                });
            if let Err(why) = saved {
                let _ = tx.send(Msg::Say(format!("could not keep the card setting: {why}")));
            }
        }
        Effect::SavePick(prefs) => {
            let saved = pick_json()
                .ok_or_else(|| "no state dir".to_owned())
                .and_then(|path| {
                    kept::save(&path, &prefs).map_err(|err| format!("{}: {err}", path.display()))
                });
            if let Err(why) = saved {
                let _ = tx.send(Msg::Say(format!(
                    "could not keep the picker's view and sort: {why}"
                )));
            }
        }
        Effect::SaveBoard(changes) => {
            let saved = board_json()
                .ok_or_else(|| "no state dir".to_owned())
                .and_then(|path| {
                    kept::save_changes(&path, &changes)
                        .map_err(|err| format!("{}: {err}", path.display()))
                });
            if let Err(why) = saved {
                let _ = tx.send(Msg::Say(format!(
                    "could not keep the board's view, sort and filters: {why}"
                )));
            }
        }
        Effect::Favorite { id, on, label } => {
            thread::spawn(move || {
                let reply = client::call(&json!({
                    "cmd": "favorite", "host": id.host, "session": id.session,
                    "tab": id.tab, "pane": id.pane, "on": on,
                }));
                let text = match reply {
                    Ok(reply) => favorite_message(&label, on, &reply),
                    Err(err) => format!("could not keep the favorite: {err}"),
                };
                let _ = tx.send(Msg::Say(text));
            });
        }
        Effect::Letter { key, letter, label } => {
            thread::spawn(move || {
                let request = match letter {
                    Some(letter) => json!({
                        "cmd": "letter", "op": "set", "letter": letter.to_string(), "key": key,
                    }),
                    None => json!({ "cmd": "letter", "op": "clear", "key": key }),
                };
                let text = match client::call(&request) {
                    Ok(reply) => letter_message(&label, letter, &reply),
                    Err(err) => format!("could not keep the letter: {err}"),
                };
                let _ = tx.send(Msg::Say(text));
            });
        }
        Effect::Reconnect => listen(&tx, generation),
        Effect::Quit => {}
    }
}

/// `seat-a holds mark a`, `mark a moved from seat-b to seat-a`, or `seat-a holds no letter now`.
fn letter_message(label: &str, letter: Option<char>, reply: &serde_json::Value) -> String {
    match (letter, reply["moved_from"].as_str()) {
        (Some(letter), Some(from)) => format!("mark {letter} moved from {from} to {label}"),
        (Some(letter), None) => format!("{label} holds mark {letter}"),
        (None, _) => format!("{label} holds no letter now"),
    }
}

/// `seat-a is a favorite`, or `seat-a is not a favorite · still marked by config`.
fn favorite_message(label: &str, on: bool, reply: &serde_json::Value) -> String {
    let still: Vec<&str> = reply["still"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(serde_json::Value::as_str)
        .collect();
    match (on, still.is_empty()) {
        (true, _) => format!("{label} is a favorite"),
        (false, true) => format!("{label} is not a favorite"),
        (false, false) => format!(
            "{label} is not a favorite · still marked by {}",
            still.join(", ")
        ),
    }
}

pub(super) fn tui_json() -> Option<std::path::PathBuf> {
    Paths::find().ok().map(|paths| paths.tui())
}

pub(super) fn pick_json() -> Option<std::path::PathBuf> {
    Paths::find().ok().map(|paths| paths.dir.join("pick.json"))
}

pub(super) fn board_json() -> Option<std::path::PathBuf> {
    Paths::find().ok().map(|paths| paths.dir.join("board.json"))
}

/// How often a board without serve looks for one that is running, which is one connect.
const JOIN_EVERY: Duration = Duration::from_millis(500);
/// The wait before a crashed serve is started again: this, doubled after each failure up to
/// RETRY_MAX.
const RETRY_FIRST: Duration = Duration::from_secs(1);
const RETRY_MAX: Duration = Duration::from_secs(300);
/// A serve that has given rows for this long works, so its next crash is a first one.
const SETTLED: Duration = Duration::from_secs(60);

/// When a board that lost serve may start one again.
struct Retry {
    failures: u32,
    /// This board has counted the serve now starting or running, so its death adds no failure.
    counted: bool,
    at: Instant,
}

impl Retry {
    fn new(now: Instant) -> Self {
        Self {
            failures: 0,
            counted: false,
            at: now + RETRY_FIRST,
        }
    }

    fn due(&self, now: Instant) -> bool {
        now >= self.at
    }

    /// A start was tried, or a serve that runs refused this board.
    fn tried(&mut self, now: Instant) {
        self.failures += 1;
        self.counted = true;
        self.wait(now);
    }

    /// Serve went away `up` after its first rows, or without any. Every board counts the death,
    /// whoever started that serve, so several boards wait as long as one.
    fn lost(&mut self, now: Instant, up: Duration) {
        if up >= SETTLED {
            *self = Self::new(now);
            return;
        }
        if !self.counted {
            self.failures += 1;
        }
        self.counted = false;
        self.wait(now);
    }

    fn wait(&mut self, now: Instant) {
        let doubled = RETRY_FIRST.saturating_mul(1 << self.failures.min(16));
        self.at = now + doubled.min(RETRY_MAX);
    }
}

/// Starts a subscriber thread. A newer `listen` makes the older one stop at its next tick. When
/// serve goes away the thread joins the next one that runs, and starts one only after a crash.
pub(super) fn listen(tx: &Sender<Msg>, generation: &Arc<AtomicU64>) {
    let mine = generation.fetch_add(1, Ordering::SeqCst) + 1;
    let (tx, generation) = (tx.clone(), generation.clone());
    thread::spawn(move || {
        let current = || generation.load(Ordering::SeqCst) == mine;
        let show = |rows: Option<Rows>| {
            if let Some(rows) = rows
                && (!current() || tx.send(Msg::Rows(rows)).is_err())
            {
                return false;
            }
            current()
        };
        let result = client::subscribe(show);
        if !current() {
            return;
        }
        let mut said = gone(result.err());
        let _ = tx.send(Msg::Gone(said.clone()));
        let mut retry = Retry::new(Instant::now());
        let mut join_at = Instant::now();
        let mut start_failed = false;
        loop {
            thread::sleep(JOIN_EVERY);
            if !current() {
                return;
            }
            if Instant::now() < join_at {
                continue;
            }
            let mut first_rows = None;
            let joined = client::join(|rows| {
                if rows.is_some() {
                    first_rows.get_or_insert_with(Instant::now);
                }
                show(rows)
            });
            if !current() {
                return;
            }
            let now = Instant::now();
            if matches!(joined, Ok(false)) {
                if !retry.due(now) {
                    continue;
                }
                match client::restart_crashed(current) {
                    Ok(false) => {}
                    Ok(true) => retry.tried(now),
                    Err(err) => {
                        retry.tried(now);
                        if !std::mem::replace(&mut start_failed, true) {
                            let _ = tx.send(Msg::Say(format!("could not restart serve: {err}")));
                        }
                    }
                }
                continue;
            }
            let refused = first_rows.is_none() && joined.as_ref().is_err_and(refuses);
            let why = gone(joined.err());
            if refused {
                // It runs, and the next try can only say the same.
                retry.tried(now);
                join_at = retry.at;
            } else {
                retry.lost(now, first_rows.map_or(Duration::ZERO, |at| now - at));
            }
            if first_rows.is_some() || refused && why != said {
                let _ = tx.send(Msg::Gone(why.clone()));
            }
            said = why;
        }
    });
}

const STOPPED: &str = "serve stopped";

/// Whether a serve that runs turned the board away, rather than dying on it.
fn refuses(err: &Error) -> bool {
    !matches!(err, Error::Serve { message, .. }
        if message == STOPPED || message.starts_with("serve went away"))
}

/// Why a subscription ended, for the board.
fn gone(err: Option<Error>) -> String {
    match err {
        Some(Error::Serve { message, .. }) if message == STOPPED => message,
        Some(err) => format!("serve: {err}"),
        None => STOPPED.to_owned(),
    }
}

/// What a peek shows: the pane's last lines, or why there are none. None when a newer peek
/// cancelled it, which then owns the slot.
fn peek(
    rex: &std::path::Path,
    host: &str,
    session: &str,
    block: &str,
    (vt, lines): (bool, usize),
    cancelled: &dyn Fn() -> bool,
) -> Option<std::result::Result<Vec<String>, String>> {
    let (base, format) = if vt {
        (PEEK_VT_BYTES, "vt")
    } else {
        (PEEK_BYTES, "text")
    };
    let bytes = base * lines / PEEK_LINES;
    let args =
        json!({ "session_id": session, "block_id": block, "max_bytes": bytes, "format": format });
    match capture(rex, host, &args, rex::TAIL, cancelled) {
        Ok(reply) => Some(Ok(peek_lines(
            reply["text"].as_str().unwrap_or_default(),
            vt,
            lines,
        ))),
        Err(Error::Cancelled) => None,
        Err(err) => Some(Err(said(err, "peek failed"))),
    }
}

/// `show --tail`: the last `lines` of a row's pane as the card reads them, through the board's
/// own bounded read.
pub(crate) fn tail(row: &Row, lines: usize) -> Result<Vec<String>> {
    let rex = rex::locate()?;
    let p = &row.pane;
    match peek(
        &rex,
        &p.host,
        &p.session_id,
        &p.block_id,
        (false, PEEK_LINES),
        &|| false,
    ) {
        Some(Ok(all)) => Ok(all[all.len().saturating_sub(lines)..].to_vec()),
        Some(Err(why)) => Err(Error::Rex(why)),
        None => Err(Error::Cancelled),
    }
}

/// `answer`: the row's screen, read as answer mode reads it.
pub(crate) fn screen(row: &Row) -> Result<Screen> {
    let rex = rex::locate()?;
    let p = &row.pane;
    read(&rex, &p.host, &p.session_id, &p.block_id).map_err(Error::Rex)
}

/// What answer mode reads: the tail as the card reads it, and the input line with its styles.
fn read(
    rex: &std::path::Path,
    host: &str,
    session: &str,
    block: &str,
) -> std::result::Result<Screen, String> {
    let args = json!({ "session_id": session, "block_id": block, "max_bytes": PEEK_BYTES });
    let reply = capture(rex, host, &args, rex::READ, &|| false)
        .map_err(|err| said(err, "reading the pane failed"))?;
    Ok(Screen::parse(
        reply["text"].as_str().unwrap_or_default(),
        reply["vt"].as_str(),
    ))
}

fn said(err: Error, what: &str) -> String {
    match err {
        Error::Io(err) if err.kind() == std::io::ErrorKind::TimedOut => {
            format!("the pane did not answer within {}s", PEEK_WITHIN.as_secs())
        }
        err => format!("{what}: {err}"),
    }
}

/// Runs a tail script on the pane's host: only the end of its scrollback is read (`tail.lua`),
/// within PEEK_WITHIN, and `cancelled` stops it early.
fn capture(
    rex: &std::path::Path,
    host: &str,
    args: &serde_json::Value,
    lua: &str,
    cancelled: &dyn Fn() -> bool,
) -> Result<serde_json::Value> {
    let remote = (host != "local").then_some(host);
    let reply = rex::run_script_with(rex, remote, lua, args, PEEK_WITHIN, cancelled)?;
    if reply["ok"] != true {
        let field = |name: &str| reply[name].as_str().unwrap_or("unknown").to_owned();
        return Err(Error::Rex(format!("{}: {}", field("step"), field("error"))));
    }
    Ok(reply)
}

/// The last lines of captured pane text, with every escape sequence and control character
/// removed but, for `vt`, the colours: the text comes from whatever runs in that pane. Trailing
/// blank lines go too, so a padded line does not wrap into empty rows.
fn peek_lines(text: &str, vt: bool, keep: usize) -> Vec<String> {
    let mut lines: Vec<String> = text
        .lines()
        .map(|line| {
            let kept = if vt { vt::sanitize(line) } else { clean(line) };
            kept.trim_end().to_owned()
        })
        .collect();
    while lines
        .last()
        .is_some_and(|line| clean(line).trim().is_empty())
    {
        lines.pop();
    }
    lines[lines.len().saturating_sub(keep)..].to_vec()
}

/// What `s` reports. A blocked or erroring pane stays in NEEDS YOU, so it says why.
fn seen_message(label: &str, state: &str) -> String {
    match state {
        "blocked" => format!("{label} marked seen; it stays in NEEDS YOU while blocked"),
        "error" => format!("{label} marked seen; it stays in NEEDS YOU while in error"),
        _ => format!("{label} marked seen"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn secs(n: u64) -> Duration {
        Duration::from_secs(n)
    }

    #[test]
    fn a_serve_that_keeps_dying_is_started_less_and_less_often() {
        let start = Instant::now();
        let mut now = start;
        let mut retry = Retry::new(now);
        let mut waits = Vec::new();
        for _ in 0..11 {
            waits.push((retry.at - now).as_secs());
            assert!(!retry.due(retry.at - Duration::from_millis(1)));
            now = retry.at;
            assert!(retry.due(now));
            retry.tried(now);
            now += Duration::from_millis(700);
            retry.lost(now, Duration::from_millis(200));
        }
        assert_eq!(waits, [1, 2, 4, 8, 16, 32, 64, 128, 256, 300, 300]);
    }

    #[test]
    fn starts_that_fail_outright_space_out_the_same_way() {
        let mut now = Instant::now();
        let mut retry = Retry::new(now);
        let mut waits = Vec::new();
        for _ in 0..4 {
            waits.push((retry.at - now).as_secs());
            now = retry.at;
            retry.tried(now);
        }
        assert_eq!(waits, [1, 2, 4, 8]);
    }

    #[test]
    fn a_board_that_only_joins_waits_as_long_as_the_one_that_starts() {
        let now = Instant::now();
        let (mut starts, mut joins) = (Retry::new(now), Retry::new(now));
        for _ in 0..5 {
            starts.tried(now);
            starts.lost(now, secs(5));
            joins.lost(now, secs(5));
            assert_eq!(starts.at, joins.at);
        }
    }

    #[test]
    fn a_serve_that_dies_on_the_board_does_not_refuse_it() {
        assert!(!refuses(&Error::serve(STOPPED)));
        assert!(!refuses(&Error::serve(
            "serve went away: Connection reset by peer"
        )));
        assert!(refuses(&Error::ContractMismatch(
            "serve speaks 2".to_owned()
        )));
        assert!(refuses(&Error::usage_with("bad request", &[])));
        assert!(refuses(&Error::serve(
            "serve.sock is served by uid 1, not you (uid 2)"
        )));
    }

    #[test]
    fn only_a_serve_that_gave_rows_for_a_minute_resets_the_wait() {
        let now = Instant::now();
        let wait = |up| {
            let mut retry = Retry::new(now);
            for _ in 0..5 {
                retry.tried(now);
            }
            retry.lost(now, up);
            retry.at - now
        };
        assert_eq!(wait(secs(60)), secs(1));
        assert_eq!(wait(secs(59)), secs(32));
        assert_eq!(wait(Duration::ZERO), secs(32), "it never gave rows");
    }

    #[test]
    fn the_letter_message_says_where_the_letter_came_from() {
        let said = |letter, from: Option<&str>| {
            letter_message("seat-a", letter, &json!({ "moved_from": from }))
        };
        assert_eq!(said(Some('a'), None), "seat-a holds mark a");
        assert_eq!(
            said(Some('a'), Some("seat-b")),
            "mark a moved from seat-b to seat-a"
        );
        assert_eq!(said(None, None), "seat-a holds no letter now");
    }

    #[test]
    fn the_favorite_message_says_what_still_marks_the_pane() {
        let said = |on, still: &[&str]| favorite_message("seat-a", on, &json!({ "still": still }));
        assert_eq!(said(true, &["config"]), "seat-a is a favorite");
        assert_eq!(said(false, &[]), "seat-a is not a favorite");
        assert_eq!(
            said(false, &["config", "team"]),
            "seat-a is not a favorite · still marked by config, team"
        );
    }

    /// A rex that logs its argv and pid to `dir`, sleeps `sleep` seconds, then prints `reply`.
    fn fake_rex(
        dir: &std::path::Path,
        reply: &serde_json::Value,
        sleep: u32,
    ) -> std::path::PathBuf {
        use std::os::unix::fs::PermissionsExt;
        std::fs::write(dir.join("reply"), reply.to_string()).unwrap();
        let rex = dir.join("rex");
        let d = dir.display();
        std::fs::write(
            &rex,
            format!(
                "#!/bin/sh\necho \"$@\" > '{d}/argv'\necho $$ > '{d}/pid'\ncat > /dev/null\nsleep {sleep}\ncat '{d}/reply'\n"
            ),
        )
        .unwrap();
        std::fs::set_permissions(&rex, std::fs::Permissions::from_mode(0o755)).unwrap();
        rex
    }

    fn gone(dir: &std::path::Path) -> bool {
        let pid: i32 = std::fs::read_to_string(dir.join("pid"))
            .unwrap()
            .trim()
            .parse()
            .unwrap();
        unsafe { libc::kill(pid, 0) != 0 }
    }

    #[test]
    fn a_peek_reads_the_tail_of_the_pane_on_its_own_host() {
        let dir = tempfile::tempdir().unwrap();
        let mut text: String = (1..=250).map(|n| format!("line {n}\n")).collect();
        text.push_str("\x1b[31mRED\x1b[0m\n\n  \n");
        let rex = fake_rex(
            dir.path(),
            &json!({ "ok": true, "text": text, "total": 9000, "cut": true }),
            0,
        );
        let lines = peek(
            &rex,
            "mini",
            "session:1",
            "block:2",
            (false, PEEK_LINES),
            &|| false,
        )
        .unwrap()
        .unwrap();
        assert_eq!(lines.len(), PEEK_LINES);
        assert_eq!(lines.last().unwrap(), "RED", "trailing blank lines dropped");
        assert!(
            lines.iter().all(|l| !l.chars().any(char::is_control)),
            "{lines:?}"
        );
        let argv = std::fs::read_to_string(dir.path().join("argv")).unwrap();
        let (head, args) = argv.trim().split_once(" --args ").unwrap();
        assert_eq!(head, "-S mini do - --json");
        assert_eq!(
            serde_json::from_str::<serde_json::Value>(args).unwrap(),
            json!({ "session_id": "session:1", "block_id": "block:2", "max_bytes": 49152, "format": "text" })
        );
        peek(
            &rex,
            "local",
            "session:1",
            "block:2",
            (false, PEEK_LINES),
            &|| false,
        );
        let argv = std::fs::read_to_string(dir.path().join("argv")).unwrap();
        assert!(
            argv.starts_with("do - --json --args "),
            "no -S for this host: {argv}"
        );
    }

    #[test]
    fn a_peek_keeps_as_many_lines_as_asked_and_reads_bytes_in_proportion() {
        let dir = tempfile::tempdir().unwrap();
        let text: String = (1..=6000).map(|n| format!("line {n}\n")).collect();
        let rex = fake_rex(
            dir.path(),
            &json!({ "ok": true, "text": text, "total": 9000, "cut": true }),
            0,
        );
        let asked = |vt: bool, lines: usize| {
            let kept = peek(&rex, "local", "s", "b", (vt, lines), &|| false)
                .unwrap()
                .unwrap();
            let argv = std::fs::read_to_string(dir.path().join("argv")).unwrap();
            let args: serde_json::Value =
                serde_json::from_str(argv.trim().split_once(" --args ").unwrap().1).unwrap();
            (kept.len(), args["max_bytes"].as_u64().unwrap())
        };
        assert_eq!(asked(false, 200), (200, 48 * 1024), "today's read");
        assert_eq!(asked(true, 200), (200, 96 * 1024));
        assert_eq!(
            asked(true, 1000),
            (1000, 96 * 1024 * 5),
            "5x the lines, 5x the bytes"
        );
        assert_eq!(asked(true, 5000), (5000, 96 * 1024 * 25));
        assert_eq!(
            asked(false, 4),
            (4, 48 * 1024 * 4 / 200),
            "a strip reads little"
        );
    }

    #[test]
    fn a_full_view_peek_reads_vt_and_keeps_only_the_colours() {
        let dir = tempfile::tempdir().unwrap();
        let text = "\x1b[1C\x1b[0m\x1b[38;2;255;0;0m-\x1b[1Cold\x1b[0m\x1b]0;t\x07\r\n\x1b[2K\r\n";
        let rex = fake_rex(dir.path(), &json!({ "ok": true, "text": text }), 0);
        let lines = peek(&rex, "local", "s", "b", (true, PEEK_LINES), &|| false)
            .unwrap()
            .unwrap();
        assert_eq!(lines, [" \x1b[0m\x1b[38;2;255;0;0m- old\x1b[0m"]);
        let argv = std::fs::read_to_string(dir.path().join("argv")).unwrap();
        let args: serde_json::Value =
            serde_json::from_str(argv.trim().split_once(" --args ").unwrap().1).unwrap();
        assert_eq!(
            (&args["format"], &args["max_bytes"]),
            (&json!("vt"), &json!(98304))
        );
    }

    #[test]
    fn a_failed_tail_says_which_step() {
        let dir = tempfile::tempdir().unwrap();
        let reply = json!({ "ok": false, "step": "blob_read", "error": "not_found" });
        let rex = fake_rex(dir.path(), &reply, 0);
        assert_eq!(
            peek(&rex, "local", "s", "b", (false, PEEK_LINES), &|| false),
            Some(Err("peek failed: blob_read: not_found".to_owned()))
        );
    }

    #[test]
    fn a_slow_host_gives_up_after_3s_and_its_rex_is_killed() {
        let dir = tempfile::tempdir().unwrap();
        let rex = fake_rex(dir.path(), &json!({ "ok": true, "text": "late" }), 5);
        let started = std::time::Instant::now();
        let got = peek(&rex, "mini", "s", "b", (false, PEEK_LINES), &|| false);
        let took = started.elapsed();
        assert_eq!(
            got,
            Some(Err("the pane did not answer within 3s".to_owned()))
        );
        assert!(
            took >= PEEK_WITHIN && took < Duration::from_secs(4),
            "{took:?}"
        );
        assert!(gone(dir.path()), "rex was killed");
    }

    #[test]
    fn a_newer_peek_cancels_the_older_one_and_its_rex_is_killed() {
        let dir = tempfile::tempdir().unwrap();
        let rex = fake_rex(dir.path(), &json!({ "ok": true, "text": "stale" }), 5);
        let started = std::time::Instant::now();
        let newer = std::sync::atomic::AtomicBool::new(false);
        let got = thread::scope(|s| {
            s.spawn(|| {
                thread::sleep(Duration::from_millis(200));
                newer.store(true, Ordering::SeqCst);
            });
            peek(&rex, "local", "s", "b", (false, PEEK_LINES), &|| {
                newer.load(Ordering::SeqCst)
            })
        });
        assert_eq!(got, None, "nothing to apply");
        assert!(
            started.elapsed() < Duration::from_secs(1),
            "stopped well before the limit"
        );
        assert!(gone(dir.path()), "rex was killed");
    }

    #[test]
    fn a_line_padded_with_blanks_takes_one_row() {
        let lines = peek_lines(&format!("foo{}\n", " ".repeat(120)), false, PEEK_LINES);
        assert_eq!(lines, ["foo"]);
        assert_eq!(
            crate::output::chop(&lines[0], 45).len(),
            1,
            "one row at 45 columns"
        );
    }

    #[test]
    fn peek_lines_keep_the_last_200_without_escape_sequences() {
        let mut text: String = (1..=250).map(|n| format!("line {n}\n")).collect();
        text.push_str("\x1b[31mRED\x1b[0m\n");
        text.push_str("clip \x1b]52;c;aGVsbG8=\x07end\n");
        text.push_str("title \x1b]0;set by the pane\x1b\\end\n");
        text.push_str("c1 \u{9b}2Jend\n");
        text.push_str("tab\there\r\n");
        let lines = peek_lines(&text, false, PEEK_LINES);
        assert_eq!(lines.len(), PEEK_LINES);
        assert_eq!(lines.last().unwrap(), "tab here");
        assert!(
            lines.iter().all(|l| !l.chars().any(char::is_control)),
            "{lines:?}"
        );
        assert!(lines.contains(&"RED".to_owned()), "{lines:?}");
        assert!(lines.contains(&"clip end".to_owned()), "{lines:?}");
        assert!(lines.contains(&"title end".to_owned()), "{lines:?}");
        assert!(lines.contains(&"c1 end".to_owned()), "{lines:?}");
        assert!(
            lines
                .iter()
                .all(|l| !l.contains("[31m") && !l.contains("]52;")),
            "{lines:?}"
        );
    }

    #[test]
    fn seen_says_when_a_row_stays_in_needs_you() {
        assert_eq!(seen_message("seat-a", "done"), "seat-a marked seen");
        assert_eq!(
            seen_message("seat-a", "blocked"),
            "seat-a marked seen; it stays in NEEDS YOU while blocked"
        );
    }
}
