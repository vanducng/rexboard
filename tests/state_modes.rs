use std::fs;
use std::io::Write;
use std::os::unix::fs::{PermissionsExt, symlink};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

struct Home {
    dir: tempfile::TempDir,
}

impl Home {
    fn new() -> Self {
        let dir = tempfile::Builder::new().prefix("rb").tempdir().unwrap();
        Self { dir }
    }

    fn at(&self, path: &str) -> PathBuf {
        self.dir.path().join(path)
    }

    fn state(&self, path: &str) -> PathBuf {
        self.at("state/rexboard").join(path)
    }

    fn command(&self, umask: &str, args: &[&str]) -> Command {
        let mut cmd = Command::new("/bin/sh");
        cmd.args(["-c", &format!("umask {umask}; exec \"$0\" \"$@\"")])
            .arg(env!("CARGO_BIN_EXE_rexboard"))
            .args(args)
            .env_clear()
            .env("PATH", "/usr/bin:/bin")
            .env("HOME", self.dir.path())
            .env("XDG_STATE_HOME", self.at("state"))
            .env("XDG_CONFIG_HOME", self.at("config"))
            .env(
                "REXBOARD_REX",
                Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/fake-rex"),
            );
        cmd
    }

    fn report_usage(&self, umask: &str) {
        let mut child = self
            .command(umask, &["usage", "claude"])
            .env("REX_BLOCK", "block:seat-a")
            .env("REXBOARD_NO_USAGE_REPORT", "1")
            .stdin(Stdio::piped())
            .spawn()
            .unwrap();
        child
            .stdin
            .take()
            .unwrap()
            .write_all(br#"{"model":{"display_name":"m"},"context_window":{"used_percentage":5}}"#)
            .unwrap();
        assert!(child.wait().unwrap().success());
    }

    fn start_serve(&self, umask: &str) {
        let out = self.command(umask, &["serve"]).output().unwrap();
        assert!(out.status.success(), "{out:?}");
    }
}

impl Drop for Home {
    fn drop(&mut self) {
        let _ = self.command("077", &["serve", "--stop"]).output();
    }
}

fn mode(path: &Path) -> u32 {
    let meta = fs::symlink_metadata(path).unwrap_or_else(|err| panic!("{}: {err}", path.display()));
    meta.permissions().mode() & 0o7777
}

fn set_mode(path: &Path, mode: u32) {
    fs::set_permissions(path, fs::Permissions::from_mode(mode)).unwrap();
}

fn put(path: &Path, mode: u32) {
    fs::write(path, "").unwrap();
    set_mode(path, mode);
}

fn wait_for(path: &Path) {
    let deadline = Instant::now() + Duration::from_secs(10);
    while !path.exists() {
        assert!(Instant::now() < deadline, "no {}", path.display());
        std::thread::sleep(Duration::from_millis(20));
    }
}

#[test]
fn usage_before_serve_creates_the_state_folder_and_its_files_for_the_user_only() {
    for umask in ["002", "022"] {
        let home = Home::new();
        home.report_usage(umask);
        assert_eq!(mode(&home.state("")), 0o700, "umask {umask}");
        assert_eq!(mode(&home.state("usage")), 0o700, "umask {umask}");
        let files: Vec<_> = fs::read_dir(home.state("usage"))
            .unwrap()
            .map(|entry| entry.unwrap().path())
            .collect();
        assert_eq!(files.len(), 2, "{files:?}");
        for file in files {
            assert_eq!(mode(&file), 0o600, "umask {umask}: {}", file.display());
        }
    }
}

#[test]
fn serve_creates_its_log_and_transitions_for_the_user_only() {
    let home = Home::new();
    home.start_serve("002");
    wait_for(&home.state("transitions.jsonl"));
    assert_eq!(mode(&home.state("")), 0o700);
    assert_eq!(mode(&home.state("serve.log")), 0o600);
    assert_eq!(mode(&home.state("transitions.jsonl")), 0o600);
}

#[test]
fn serve_start_tightens_the_state_folder_and_leaves_parents_and_symlink_targets() {
    let home = Home::new();
    fs::create_dir_all(home.state("usage")).unwrap();
    fs::create_dir(home.at("elsewhere")).unwrap();
    for (dir, loose) in [("state", 0o775), ("elsewhere", 0o755)] {
        set_mode(&home.at(dir), loose);
    }
    set_mode(&home.state(""), 0o2775);
    set_mode(&home.state("usage"), 0o775);
    for file in [
        "serve.log",
        "transitions.jsonl",
        "usage/block-seat-a.json",
        "usage/block-seat-a.lock",
        "usage/block-seat-a.json.4242",
    ] {
        put(&home.state(file), 0o664);
    }
    put(&home.state("transitions.jsonl.1"), 0o400);
    put(&home.state("serve.log.1"), 0o644);
    put(&home.at("elsewhere/target"), 0o644);
    symlink(home.at("elsewhere/target"), home.state("usage/linked.json")).unwrap();

    home.start_serve("002");

    assert_eq!(mode(&home.state("")), 0o700);
    assert_eq!(mode(&home.state("usage")), 0o700);
    for file in [
        "serve.log",
        "transitions.jsonl",
        "usage/block-seat-a.json",
        "usage/block-seat-a.lock",
        "usage/block-seat-a.json.4242",
        "serve.log.1",
    ] {
        assert_eq!(mode(&home.state(file)), 0o600, "{file}");
    }
    assert_eq!(
        mode(&home.state("transitions.jsonl.1")),
        0o400,
        "never loosened"
    );
    assert_eq!(mode(&home.at("state")), 0o775, "the parent");
    assert_eq!(
        mode(&home.at("elsewhere/target")),
        0o644,
        "a symlink's target"
    );
}

#[test]
fn serve_start_leaves_a_symlinked_usage_folder_and_its_files() {
    let home = Home::new();
    fs::create_dir_all(home.state("")).unwrap();
    fs::create_dir(home.at("elsewhere")).unwrap();
    set_mode(&home.at("elsewhere"), 0o755);
    put(&home.at("elsewhere/block-seat-a.json"), 0o644);
    symlink(home.at("elsewhere"), home.state("usage")).unwrap();

    home.start_serve("022");

    assert_eq!(mode(&home.at("elsewhere")), 0o755);
    assert_eq!(mode(&home.at("elsewhere/block-seat-a.json")), 0o644);
}

#[test]
fn serve_says_a_symlinked_state_folder_keeps_a_wider_mode_and_tightens_its_files() {
    for (wide, said) in [(0o755, true), (0o700, false)] {
        let home = Home::new();
        fs::create_dir_all(home.at("elsewhere/usage")).unwrap();
        fs::create_dir(home.at("state")).unwrap();
        set_mode(&home.at("elsewhere"), wide);
        put(&home.at("elsewhere/serve.log"), 0o664);
        put(&home.at("elsewhere/usage/block-seat-a.json"), 0o664);
        symlink(home.at("elsewhere"), home.at("state/rexboard")).unwrap();

        home.start_serve("022");

        assert_eq!(mode(&home.at("elsewhere")), wide);
        assert_eq!(mode(&home.at("elsewhere/serve.log")), 0o600);
        assert_eq!(mode(&home.at("elsewhere/usage/block-seat-a.json")), 0o600);
        let log = fs::read_to_string(home.at("elsewhere/serve.log")).unwrap();
        assert_eq!(
            log.matches("is a symlink, so its mode stays").count(),
            usize::from(said),
            "{wide:o}: {log}"
        );
    }
}

#[test]
fn serve_starts_past_a_pipe_and_a_file_it_cannot_open() {
    let home = Home::new();
    fs::create_dir_all(home.state("usage")).unwrap();
    let pipe = home.state("transitions.jsonl.1");
    assert!(
        Command::new("mkfifo")
            .arg(&pipe)
            .status()
            .unwrap()
            .success()
    );
    set_mode(&pipe, 0o664);
    put(&home.state("usage/block-seat-a.lock"), 0o200);

    home.start_serve("022");

    assert_eq!(mode(&pipe), 0o600);
    let log = fs::read_to_string(home.state("serve.log")).unwrap();
    assert!(
        log.contains("could not set the mode of") && log.contains("block-seat-a.lock"),
        "{log}"
    );
}

#[test]
fn serve_logs_a_mode_it_cannot_change_and_still_starts() {
    let home = Home::new();
    fs::create_dir_all(home.state("usage")).unwrap();
    put(&home.state("usage/block-seat-a.json"), 0o644);
    set_mode(&home.state("usage"), 0o600);

    let out = home.command("022", &["serve"]).output().unwrap();
    let log = fs::read_to_string(home.state("serve.log")).unwrap_or_default();
    set_mode(&home.state("usage"), 0o700);

    assert!(out.status.success(), "{out:?}");
    assert!(log.contains("could not set the mode of"), "{log}");
}
