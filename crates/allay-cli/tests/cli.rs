//! End-to-end tests of the `allay` binary.

use std::fs;
use std::io::{BufRead, BufReader, Write};
use std::path::Path;
use std::process::{Child, ChildStdout, Command, Output, Stdio};

use tempfile::TempDir;

fn command() -> Command {
    Command::new(env!("CARGO_BIN_EXE_allay"))
}

fn allay(args: &[&str]) -> Output {
    command().args(args).output().expect("failed to run allay")
}

/// A running `allay receive --once` on a free port.
struct Receiver {
    child: Child,
    // Kept open so that the receiver can still print.
    _stdout: BufReader<ChildStdout>,
    address: String,
    fingerprint: String,
}

impl Receiver {
    fn start(dir: &Path, extra: &[&str]) -> Self {
        let mut child = command()
            .args(["receive", "--once", "--port", "0", "--dir"])
            .arg(dir)
            .args(extra)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        let mut stdout = BufReader::new(child.stdout.take().unwrap());
        let mut value = |prefix: &str| loop {
            let mut line = String::new();
            assert!(stdout.read_line(&mut line).unwrap() > 0, "receiver exited");
            if let Some(value) = line.trim().strip_prefix(prefix) {
                break value.to_owned();
            }
        };
        let port = value("Listening on port ");
        let fingerprint = value("Fingerprint: ");
        Self {
            child,
            _stdout: stdout,
            address: format!("127.0.0.1:{port}"),
            fingerprint,
        }
    }

    fn send(&self, fingerprint: &str, path: &Path) -> Output {
        command()
            .args(["send", "--fingerprint", fingerprint, &self.address])
            .arg(path)
            .output()
            .unwrap()
    }

    fn succeeded(&mut self) -> bool {
        self.child.wait().unwrap().success()
    }
}

impl Drop for Receiver {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn sample() -> TempDir {
    let source = TempDir::new().unwrap();
    fs::create_dir_all(source.path().join("folder/inner")).unwrap();
    fs::write(source.path().join("folder/inner/file"), "contents").unwrap();
    source
}

#[test]
fn prints_version() {
    let out = allay(&["--version"]);
    assert!(out.status.success());
    assert_eq!(
        String::from_utf8_lossy(&out.stdout),
        format!("allay {}\n", env!("CARGO_PKG_VERSION"))
    );
}

#[test]
fn rejects_bad_arguments() {
    for args in [
        &["--nope"][..],
        &["send", "host", "file"],
        &["receive", "--port", "x"],
    ] {
        let out = allay(args);
        assert_eq!(out.status.code(), Some(2), "{args:?}");
        assert!(String::from_utf8_lossy(&out.stderr).contains("Usage:"));
    }
}

#[test]
fn sends_a_folder() {
    let source = sample();
    let dest = TempDir::new().unwrap();
    let mut receiver = Receiver::start(dest.path(), &["--yes"]);

    let out = receiver.send(&receiver.fingerprint, &source.path().join("folder"));
    assert!(out.status.success(), "{out:?}");
    assert!(receiver.succeeded());
    assert_eq!(
        fs::read_to_string(dest.path().join("folder/inner/file")).unwrap(),
        "contents"
    );
}

#[test]
fn asks_before_accepting() {
    for (answer, accepted) in [("y\n", true), ("n\n", false), ("\n", false)] {
        let source = sample();
        let dest = TempDir::new().unwrap();
        let mut receiver = Receiver::start(dest.path(), &[]);
        let mut stdin = receiver.child.stdin.take().unwrap();
        stdin.write_all(answer.as_bytes()).unwrap();

        let out = receiver.send(&receiver.fingerprint, &source.path().join("folder"));
        assert_eq!(out.status.success(), accepted, "{answer:?}: {out:?}");
        assert_eq!(receiver.succeeded(), accepted);
        assert_eq!(
            fs::read_dir(dest.path()).unwrap().count(),
            usize::from(accepted)
        );
    }
}

#[test]
fn refuses_the_wrong_fingerprint() {
    let source = sample();
    let dest = TempDir::new().unwrap();
    let receiver = Receiver::start(dest.path(), &["--yes"]);

    let out = receiver.send(&"0".repeat(64), &source.path().join("folder"));
    assert_eq!(out.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&out.stderr).contains("fingerprint"));
    assert_eq!(fs::read_dir(dest.path()).unwrap().count(), 0);
}
