use std::path::Path;
use std::process::Command;

fn lua() -> &'static str {
    ["lua", "lua5.4", "luajit"]
        .into_iter()
        .find(|bin| Command::new(bin).arg("-v").output().is_ok())
        .expect("these tests run observer.lua and send.lua and need a Lua interpreter: lua, lua5.4 or luajit")
}

#[test]
fn observer_follows_a_block_through_placing_moves_detaches_renames_and_closes() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let out = Command::new(lua())
        .arg(root.join("tests/fixtures/observer-harness.lua"))
        .arg(root.join("src/lua"))
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let lines: Vec<_> = String::from_utf8(out.stdout)
        .unwrap()
        .lines()
        .map(str::to_owned)
        .collect();
    assert_eq!(
        lines,
        [
            "snapshot ",
            "block_created late",
            "block_created now",
            "block_closed gone",
            "session_created ",
            "block_created dup",
            "block_created boot",
            "block_created mv",
            "block_moved mv",
            "block_moved mv",
            "window_closed ",
            "block_closed mv",
            "block_created mv",
            "block_created nm",
            "label nm",
            "label nm",
            "block_created undo",
            "block_closed undo",
            "block_created undo",
            "block_closed undo",
            "block_closed undo",
            "block_created undo",
            "window_closed ",
            "block_closed undo",
        ]
    );
}

fn answer(front: &str, title: &str) -> String {
    answer_on(front, title, &[])
}

/// `server` is `["new"]` or `["new", "fail"]` for a server that has the `input` method.
fn answer_on(front: &str, title: &str, server: &[&str]) -> String {
    answer_held("seat-a", front, title, server)
}

/// `held` is the seat's title as the board last had it.
fn answer_held(held: &str, front: &str, title: &str, server: &[&str]) -> String {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let out = Command::new(lua())
        .env("HELD_TITLE", held)
        .arg(root.join("tests/fixtures/send-harness.lua"))
        .args([root.join("src/lua").to_str().unwrap(), front, title])
        .args(server)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8(out.stdout).unwrap().trim().to_owned()
}

#[test]
fn answer_goes_to_a_tmux_client_and_never_to_a_wrapper_or_a_shell() {
    assert_eq!(
        answer("tmux", "seat-a"),
        "sent block.event,block.event | screen=true"
    );
    assert_eq!(
        answer("tmux", "ask-only"),
        "refused status_changed idle → no status",
        "ask is never an answer target"
    );
    assert_eq!(
        answer("tmux", "seat-b"),
        "refused not_harness tmux",
        "another seat is on screen"
    );
    assert_eq!(
        answer("wrapper", "seat-a"),
        "refused wrapped bash",
        "OpenRig's wrapper around an attached tmux client is refused, whatever the title"
    );
    assert_eq!(
        answer("shell", "seat-a"),
        "refused not_harness zsh",
        "a shell in front is never answered"
    );
}

#[test]
fn an_answer_takes_another_frame_of_the_seats_spinner_and_no_other_title() {
    let sent = "sent block.event,block.event | screen=true";
    let refused = "refused not_harness tmux";
    for (held, live, want) in [
        ("⠋ seat-a", "⠋ seat-a", sent),
        ("⠋ seat-a", "⠙ seat-a", sent),
        ("⠋ seat-a", "\u{2800} seat-a", sent),
        ("⠋ seat-a", "\u{28ff} seat-a", sent),
        ("◐ seat-a", "◑ seat-a", sent),
        ("⠋ seat-a", "⠋ seat-b", refused),
        ("⠋ seat-a", "⠙ seat-a2", refused),
        ("⠋ seat-a", "✳ seat-a", refused),
        ("✳ seat-a", "⠋ seat-a", refused),
        ("⠋ seat-a", "seat-a", refused),
        ("seat-a", "⠋ seat-a", refused),
        ("⠋ seat-a", "✖ seat-a", refused),
        ("● seat-a", "✖ seat-a", refused),
        ("● seat-a", "○ seat-a", refused),
        ("⠋ seat-a", "\u{27ff} seat-a", refused),
        ("⠋ seat-a", "\u{2900} seat-a", refused),
        ("◐ seat-a", "◒ seat-a", refused),
        ("⠋", "⠙", refused),
        ("⠋ seat-a", "", refused),
    ] {
        assert_eq!(
            answer_held(held, "tmux", live, &[]),
            want,
            "the board holds {held:?} and the pane shows {live:?}"
        );
    }
    assert_eq!(
        answer_held("⠋ seat-a", "shell", "⠙ seat-a", &[]),
        "refused not_harness zsh",
        "a shell in front is never answered"
    );
}

#[test]
fn a_text_answer_goes_out_as_one_input_where_the_server_has_it_and_as_two_events_where_not() {
    assert_eq!(
        answer_on("tmux", "seat-a", &["new"]),
        "sent input | screen=true",
        "a paste and Enter in one write"
    );
    assert_eq!(
        answer_on("tmux", "seat-a", &["new", "fail"]),
        "failed input bad_request",
        "a failed write sent nothing, so no input line is left holding the text"
    );
    assert_eq!(
        answer_on("tmux", "seat-a", &["old"]),
        "sent block.event,block.event | screen=true",
        "an older server keeps the paste event and the Enter key event"
    );
}

/// screen-harness.lua: tail.lua or read.lua on a pane of 3000 rows with a 30-row screen.
fn screen(server: &str, script: &str, flag: &str, budget: &str) -> Vec<String> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let out = Command::new(lua())
        .arg(root.join("tests/fixtures/screen-harness.lua"))
        .args([root.join("src/lua").to_str().unwrap(), server, script])
        .args([flag, budget])
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8(out.stdout)
        .unwrap()
        .trim_end()
        .split('\t')
        .map(str::to_owned)
        .collect()
}

#[test]
fn a_screen_read_asks_a_server_with_area_for_the_screen_alone() {
    assert_eq!(
        screen("new", "tail", "screen", "49152"),
        [
            "true",
            "describe,format+area:text",
            "30",
            "row2971",
            "row3000",
            "false"
        ],
        "one format call, no blob read"
    );
    assert_eq!(
        screen("new", "tail", "screen", "100"),
        [
            "true",
            "describe,format+area:text,blob_read",
            "12",
            "row2989",
            "row3000",
            "true"
        ],
        "a screen past the budget is read from its end"
    );
}

#[test]
fn a_screen_read_on_a_server_without_area_reads_the_end_of_the_scrollback() {
    assert_eq!(
        screen("old", "tail", "screen", "49152"),
        [
            "true",
            "describe,format:text,blob_read",
            "3000",
            "row0001",
            "row3000",
            "false"
        ],
        "area is never sent: that server would return everything or refuse it"
    );
}

#[test]
fn a_read_that_wants_more_than_the_screen_never_asks_the_server_what_it_has() {
    assert_eq!(
        screen("new", "tail", "plain", "49152"),
        [
            "true",
            "format:text,blob_read",
            "3000",
            "row0001",
            "row3000",
            "false"
        ],
        "the scrollback path, with no describe call"
    );
}

#[test]
fn answer_mode_reads_the_screen_for_its_text_and_its_styles_with_one_describe() {
    assert_eq!(
        screen("new", "read", "screen", "49152"),
        [
            "true",
            "describe,format+area:text,format+area:vt",
            "30",
            "row2971",
            "row3000",
            "false"
        ]
    );
    assert_eq!(
        screen("old", "read", "screen", "49152"),
        [
            "true",
            "describe,format:text,blob_read,format:vt,blob_read",
            "3000",
            "row0001",
            "row3000",
            "false"
        ]
    );
}

/// tail.lua on a pane of 5000 rows (2.2 MB) whose replies are capped: its result, "ok reads cut
/// ends-at-the-last-row bytes".
fn tail(budget: &str, cap: &str, later: Option<&str>) -> String {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let out = Command::new(lua())
        .arg(root.join("tests/fixtures/tail-harness.lua"))
        .args([root.join("src/lua").to_str().unwrap(), budget, cap])
        .args(later)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8(out.stdout).unwrap().trim().to_owned()
}

#[test]
fn a_tail_read_on_short_replies_reaches_the_end_of_the_pane_or_fails_never_a_prefix() {
    let first =
        |result: &str| -> Vec<String> { result.split('\t').take(4).map(str::to_owned).collect() };
    // The card's 98304 bytes arrive in 2 replies of up to 64 KiB, as before.
    assert_eq!(
        first(&tail("98304", "65536", None)),
        ["true", "2", "true", "true"]
    );
    // 5000 rows at 64 KiB a reply: 35 reads, the whole pane, ending at its last row.
    assert_eq!(
        first(&tail("2457600", "65536", None)),
        ["true", "35", "false", "true"]
    );
    // 4 KiB replies would need 560 reads: the start moves up, and it is still the pane's end.
    assert_eq!(
        first(&tail("2457600", "4096", None)),
        ["true", "40", "true", "true"]
    );
    // Replies that shrink after the first: an error, not the rows up to where it gave up.
    let shrinking = tail("2457600", "65536", Some("1024"));
    assert!(
        shrinking.starts_with("false\t40\t") && shrinking.contains("not reached"),
        "{shrinking}"
    );
}

const POPUP: &str = "examples/rex/rexboard.lua";

fn popup_harness(args: &[&str]) -> Vec<u8> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let out = Command::new(lua())
        .arg(root.join("tests/fixtures/popup-harness.lua"))
        .arg(root.join(POPUP))
        .args(args)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    out.stdout
}

fn popup(args: &[&str]) -> Vec<String> {
    String::from_utf8(popup_harness(args))
        .unwrap()
        .lines()
        .map(str::to_owned)
        .collect()
}

#[test]
fn the_rex_example_binds_ctrl_x_then_f_and_opens_one_focused_floating_layer_in_the_panes_window() {
    assert_eq!(popup(&["binds"]), ["ctrl+[KeyX]>[KeyF]\trexboard\t-"]);
    let layer = |args: &str| {
        vec![
            "window window:here".to_owned(),
            "bounds 0.08 0.08 0.84 0.84".to_owned(),
            "focus true".to_owned(),
            "flavor com.superlogical.terminal.shell".to_owned(),
            "shell none".to_owned(),
            "run sh -c".to_owned(),
            format!("args {args}"),
        ]
    };
    assert_eq!(
        popup(&["layer", "-", "tiled"]),
        layer("rexboard session:s  rexboard board --once")
    );
    // The same layer over a zoomed pane, with the pane named so the script can zoom it again.
    assert_eq!(
        popup(&["layer", "-", "zoomed"]),
        layer("rexboard session:s block:pane rexboard board --once")
    );
    for (variant, flags) in [
        ("all", ""),
        ("marked", " --status marked"),
        ("sessions", " --view session"),
        ("api", " --keep session=api"),
    ] {
        assert_eq!(
            popup(&["layer", variant, "tiled"]),
            layer(&format!("rexboard session:s  rexboard board --once{flags}")),
            "{variant}"
        );
    }
}

#[test]
fn the_rex_example_says_why_it_cannot_open() {
    assert_eq!(
        popup(&["fails", "nope", "tiled"]),
        ["rexboard: no variant named nope"]
    );
    assert_eq!(
        popup(&["fails", "-", "nowhere"]),
        ["rexboard: the pane is in no window"]
    );
    assert_eq!(popup(&["fails", "-", "refused"]), ["no room"]);
}

/// What the example's command did under sh.
struct Ran {
    /// What the terminal showed.
    shown: String,
    /// Each call the stand-in `rex` took, led by where it was found.
    rex: String,
    /// The arguments the stand-in `rexboard` got, one per line.
    board: String,
}

/// The command the example hands a terminal, run under sh with a stand-in `rexboard` that exits
/// with `code` after printing `said` on stderr, and a stand-in `rex` that logs its arguments.
/// With `rex_dir`, Rex's own `REX_BIN_DIR` names the stand-in and the PATH has no `rex`.
fn popup_command(view: &str, flag: Option<&str>, code: &str, said: &str, rex_dir: bool) -> Ran {
    let mut args = vec!["argv", if flag.is_some() { "api" } else { "-" }, view];
    args.extend(flag);
    let argv = popup_harness(&args);
    let argv: Vec<&str> = std::str::from_utf8(&argv)
        .unwrap()
        .strip_suffix('\0')
        .unwrap()
        .split('\0')
        .collect();
    let dir = tempfile::tempdir().unwrap();
    let (tools, rexdir) = (dir.path().join("tools"), dir.path().join("rexdir"));
    let (log, board_log) = (dir.path().join("rex.log"), dir.path().join("board.log"));
    let script = |folder: &Path, name: &str, body: String| {
        std::fs::create_dir_all(folder).unwrap();
        let path = folder.join(name);
        std::fs::write(&path, format!("#!/bin/sh\n{body}\n")).unwrap();
        std::fs::set_permissions(&path, std::os::unix::fs::PermissionsExt::from_mode(0o755))
            .unwrap();
    };
    script(
        &tools,
        "rexboard",
        format!(
            "[ -z '{said}' ] || echo '{said}' >&2\nfor arg; do echo \"$arg\"; done >{}\nexit {code}",
            board_log.display()
        ),
    );
    let rex = |found: &str| format!("echo \"{found}: $@\" >>{}", log.display());
    script(&tools, "rex", rex("path"));
    script(&rexdir, "rex", rex("REX_BIN_DIR"));
    let mut run = Command::new("sh");
    run.args(&argv[1..])
        .env_remove("REX_BIN_DIR")
        .env("PATH", format!("{}:/usr/bin:/bin", tools.display()))
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped());
    if rex_dir {
        run.env("REX_BIN_DIR", &rexdir);
    }
    let mut child = run.spawn().unwrap();
    std::io::Write::write_all(child.stdin.as_mut().unwrap(), b"\n").unwrap();
    let out = child.wait_with_output().unwrap();
    assert!(out.status.success(), "{:?}", out.status);
    let read = |path: &Path| std::fs::read_to_string(path).unwrap_or_default();
    Ran {
        shown: String::from_utf8(out.stdout).unwrap(),
        rex: read(&log),
        board: read(&board_log),
    }
}

#[test]
fn the_rex_example_zooms_the_pane_again_unless_the_board_jumped_and_holds_an_error_for_enter() {
    let zoom = |found: &str| {
        format!(
            "{found}: api call -s session:s session.zoom_block {{\"block_id\":\"block:pane\",\"zoom\":true}}\n"
        )
    };
    let ran = |view, code, said, rex_dir| popup_command(view, None, code, said, rex_dir);
    // q or esc: exit 1 and nothing printed. Over a zoomed pane it is zoomed again, quietly.
    let closed = ran("zoomed", "1", "", false);
    assert_eq!((closed.shown.as_str(), closed.rex), ("", zoom("path")));
    assert_eq!(ran("tiled", "1", "", false).rex, "");
    // A jump landed: exit 0. Zooming the old pane again would pull focus back from it.
    assert_eq!(ran("zoomed", "0", "", false).rex, "");
    // An error the board printed stays up until enter; the pane is zoomed again after it.
    let failed = ran("zoomed", "1", "no client", false);
    assert_eq!(failed.shown, "no client\n\npress enter to close ");
    assert_eq!(failed.rex, zoom("path"));
}

#[test]
fn the_rex_example_zooms_with_the_rex_that_rex_names_when_the_path_has_none() {
    let ran = popup_command("zoomed", None, "1", "", true);
    assert_eq!(
        ran.rex,
        "REX_BIN_DIR: api call -s session:s session.zoom_block {\"block_id\":\"block:pane\",\"zoom\":true}\n"
    );
}

#[test]
fn a_flag_with_a_space_and_a_star_reaches_rexboard_as_one_argument() {
    let ran = popup_command("tiled", Some("session=my api*"), "0", "", false);
    assert_eq!(ran.board, "board\n--once\n--keep\nsession=my api*\n");
}

fn jump(scenario: &str) -> String {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let out = Command::new(lua())
        .arg(root.join("tests/fixtures/jump-harness.lua"))
        .args([root.join("src/lua").to_str().unwrap(), scenario])
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8(out.stdout).unwrap().trim().to_owned()
}

#[test]
fn a_jump_to_another_host_tries_each_connection_of_the_app_until_one_has_the_window() {
    assert_eq!(
        jump("remote-first-has-no-window"),
        "ok performed=r1:declined,r2:ok",
        "Rex for Mac holds two connections to a server and only one has the window"
    );
    assert_eq!(
        jump("remote-first-has-the-window"),
        "ok performed=r1:ok",
        "the second connection is not asked once the first selected"
    );
}

#[test]
fn a_jump_to_another_host_fails_with_the_apps_reason_when_no_connection_can_select() {
    let none = jump("remote-none-has-a-window");
    assert!(
        none.starts_with("code=no_window performed=r1:declined,r2:declined error="),
        "a code the caller can explain, not Rex's sentence alone: {none}"
    );
    assert!(none.contains("Rex has no window to act in"), "{none}");
    let slow = jump("remote-first-times-out");
    assert!(
        slow.starts_with("step=session.select performed=r1:timeout error="),
        "a slow connection is reported, and the others are not asked: {slow}"
    );
    assert!(slow.contains("code=timeout"), "{slow}");
    assert_eq!(
        jump("remote-no-app-from-this-node"),
        "code=not_connected host=mini"
    );
}

#[test]
fn a_jump_to_a_host_reached_without_tailscale_takes_the_app_client_names() {
    assert_eq!(
        jump("remote-ssh-named-app"),
        "ok performed=ssh1:ok",
        "a server reached over an ssh forward has no node, so `client` says which app to drive"
    );
    assert_eq!(
        jump("remote-ssh-named-app-by-id"),
        "ok performed=ssh1:ok",
        "a client id names the same connection"
    );
    assert!(
        jump("remote-ssh-without-a-named-app").starts_with("step=server.whoami"),
        "without `client` the failure is unchanged: {}",
        jump("remote-ssh-without-a-named-app")
    );
    assert!(
        jump("remote-ssh-without-a-named-app").contains("no Tailscale identity on mini"),
        "{}",
        jump("remote-ssh-without-a-named-app")
    );
    assert_eq!(
        jump("remote-ssh-unknown-label"),
        "code=no_client labels=MacBookPro error=no Rex app client named nope on mini host=mini",
        "a label nothing answers to is told apart from no app at all, and lists what there is"
    );
    assert_eq!(
        jump("remote-ssh-label-only-on-another-node"),
        "code=no_client labels= error=no Rex app client named MacBookPro on mini host=mini",
        "a label on another machine's connection is never this machine's app"
    );
    assert_eq!(
        jump("remote-node-wins-over-named-app"),
        "ok performed=mine:ok",
        "a host with a Tailscale node keeps the node path, whether or not `client` is set"
    );
    let failed = jump("remote-whoami-fails-with-a-named-app");
    assert!(
        failed.starts_with("step=server.whoami") && failed.contains("deadline exceeded"),
        "a whoami that fails is not a host without a node: naming an app must not switch \
         whichever unix app carries the label, and the real reason must survive: {failed}"
    );
    assert!(
        !failed.contains("performed=minis-own"),
        "no app was asked: {failed}"
    );
}

#[test]
fn a_jump_on_this_host_treats_the_connections_of_one_app_as_one_app() {
    assert_eq!(jump("local-one-app"), "ok performed=l1:ok");
    assert_eq!(
        jump("local-two-connections-one-window"),
        "ok performed=l1:ok",
        "another label over Tailscale and a cli client are not this Mac's app"
    );
    assert_eq!(
        jump("local-window-connection-last"),
        "ok performed=l1:declined,l2:ok"
    );
}

#[test]
fn different_apps_on_the_unix_socket_are_still_ambiguous_until_one_is_named() {
    assert_eq!(
        jump("local-two-different-apps"),
        "code=ambiguous_client labels=desk,spare apps=desk 1.0.0,spare 1.0.0"
    );
    assert_eq!(
        jump("local-two-versions"),
        "code=ambiguous_client labels=desk apps=desk 1.0.0,desk 1.1.0",
        "one label at two versions is two apps, and each is listed once with its version"
    );
    assert_eq!(
        jump("local-only-remote-apps"),
        "code=no_unix_app",
        "another machine's app is not offered: a label cannot name it"
    );
    assert_eq!(
        jump("local-named-label-with-only-remote-apps"),
        "code=no_client labels= error=no Rex app client named mini"
    );
    assert_eq!(
        jump("local-unknown-label-among-remote-apps"),
        "code=no_client labels=desk error=no Rex app client named other"
    );
    assert_eq!(
        jump("local-named-by-label"),
        "ok performed=l1:declined,l2:ok",
        "a label names an app, whatever number of connections it holds"
    );
    assert_eq!(jump("local-named-by-id"), "ok performed=l2:ok");
}

#[test]
fn a_label_names_this_macs_app_and_never_another_machines_of_the_same_label() {
    assert_eq!(
        jump("local-named-label-on-another-machine"),
        "code=no_window performed=l1:declined error=stream response \"control-1\" failed: Rex has no window to act in. (status=400 code=not_supported)",
        "a label takes this Mac's connections only; another machine's app of that label is not asked"
    );
}
