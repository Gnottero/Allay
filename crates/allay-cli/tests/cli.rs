//! End-to-end tests of the `allay` binary. Each simulated device has its own
//! state folder, so the real one is never touched.

use std::fs;
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdout, Command, Output, Stdio};

use tempfile::TempDir;

struct Device(TempDir);

impl Device {
    fn new() -> Self {
        Self(TempDir::new().unwrap())
    }

    fn command(&self) -> Command {
        let mut command = Command::new(env!("CARGO_BIN_EXE_allay"));
        command.env("ALLAY_HOME", self.0.path());
        // Tests must not announce themselves on the real network.
        command.env("ALLAY_DISCOVERY", "off");
        command
    }

    fn run(&self, args: &[&str]) -> Output {
        self.command()
            .args(args)
            .output()
            .expect("failed to run allay")
    }

    fn send(&self, to: &Process, extra: &[&str], path: &Path) -> Output {
        self.command()
            .arg("send")
            .args(extra)
            .arg(&to.address)
            .arg(path)
            .output()
            .unwrap()
    }

    fn list(&self) -> String {
        String::from_utf8(self.run(&["devices"]).stdout).unwrap()
    }
}

/// A running command that listens on a free port.
struct Process {
    child: Child,
    stdout: BufReader<ChildStdout>,
    address: String,
}

impl Process {
    fn start(device: &Device, args: &[&str]) -> Self {
        let mut child = device
            .command()
            .args(args)
            .args(["--port", "0"])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        let stdout = BufReader::new(child.stdout.take().unwrap());
        let mut process = Self {
            child,
            stdout,
            address: String::new(),
        };
        let port = process.line("Listening on port ");
        process.address = format!("127.0.0.1:{port}");
        process
    }

    fn receive(device: &Device, dir: &Path, extra: &[&str]) -> Self {
        let dir = dir.to_str().unwrap();
        let args = [&["receive", "--once", "--dir", dir], extra].concat();
        Self::start(device, &args)
    }

    /// The rest of the next line starting with `prefix`.
    fn line(&mut self, prefix: &str) -> String {
        loop {
            let mut line = String::new();
            assert!(
                self.stdout.read_line(&mut line).unwrap() > 0,
                "allay exited"
            );
            if let Some(rest) = line.trim().strip_prefix(prefix) {
                break rest.to_owned();
            }
        }
    }

    fn answer(&mut self, answer: &str) {
        let mut stdin = self.child.stdin.take().unwrap();
        stdin.write_all(answer.as_bytes()).unwrap();
    }

    fn succeeded(&mut self) -> bool {
        self.child.wait().unwrap().success()
    }
}

impl Drop for Process {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// Pairs the two, answering each prompt. Returns both codes and whether both
/// commands succeeded.
fn pair(waiting: &Device, joining: &Device, answers: [&str; 2]) -> ([String; 2], bool) {
    let mut first = Process::start(waiting, &["pair"]);
    let mut second = joining
        .command()
        .args(["pair", &first.address])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();

    let mut output = BufReader::new(second.stdout.take().unwrap());
    let mut line = String::new();
    output.read_line(&mut line).unwrap();
    let codes = [first.line("Code: "), line.trim().replace("Code: ", "")];

    first.answer(answers[0]);
    let mut stdin = second.stdin.take().unwrap();
    stdin.write_all(answers[1].as_bytes()).unwrap();
    drop(stdin);
    let ok = [second.wait().unwrap().success(), first.succeeded()];
    assert_eq!(ok[0], ok[1], "the two sides disagree");
    (codes, ok[0])
}

fn paired() -> (Device, Device) {
    let (receiver, sender) = (Device::new(), Device::new());
    assert!(pair(&receiver, &sender, ["y\n", "y\n"]).1);
    (receiver, sender)
}

fn sample() -> (TempDir, PathBuf) {
    let source = TempDir::new().unwrap();
    let folder = source.path().join("folder");
    fs::create_dir_all(folder.join("inner")).unwrap();
    fs::write(folder.join("inner/file"), "contents").unwrap();
    (source, folder)
}

fn entries(dir: &Path) -> usize {
    fs::read_dir(dir).unwrap().count()
}

#[test]
fn prints_version() {
    let out = Device::new().run(&["--version"]);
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
        &["send", "host"],
        &["receive", "--port", "x"],
        &["forget"],
        &["devices", "extra"],
    ] {
        let out = Device::new().run(args);
        assert_eq!(out.status.code(), Some(2), "{args:?}");
        assert!(String::from_utf8_lossy(&out.stderr).contains("Usage:"));
    }
}

#[test]
fn paired_devices_transfer_without_questions() {
    let (receiver, sender) = (Device::new(), Device::new());
    let ([first, second], ok) = pair(&receiver, &sender, ["y\n", "y\n"]);
    assert!(ok);
    assert_eq!(first, second);

    let (_source, folder) = sample();
    let dest = TempDir::new().unwrap();
    // No --yes and nothing typed.
    let mut process = Process::receive(&receiver, dest.path(), &[]);
    let out = sender.send(&process, &[], &folder);
    assert!(out.status.success(), "{out:?}");
    assert!(process.succeeded());
    assert_eq!(
        fs::read_to_string(dest.path().join("folder/inner/file")).unwrap(),
        "contents"
    );
}

#[test]
fn pairing_needs_both_confirmations() {
    for answers in [["y\n", "n\n"], ["n\n", "y\n"], ["", "y\n"]] {
        let (a, b) = (Device::new(), Device::new());
        assert!(!pair(&a, &b, answers).1, "{answers:?}");
        for device in [a, b] {
            assert!(
                device.list().starts_with("No paired devices"),
                "{answers:?}"
            );
        }
    }
}

#[test]
fn forgetting_ends_the_trust() {
    let (receiver, sender) = paired();
    let name = receiver
        .list()
        .split_whitespace()
        .next()
        .unwrap()
        .to_owned();
    assert!(receiver.run(&["forget", &name]).status.success());
    assert!(!receiver.run(&["forget", &name]).status.success());

    let (_source, folder) = sample();
    let dest = TempDir::new().unwrap();
    let process = Process::receive(&receiver, dest.path(), &[]);
    let out = sender.send(&process, &[], &folder);
    assert_eq!(out.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&out.stderr).contains("not paired"));
    assert_eq!(entries(dest.path()), 0);
}

#[test]
fn sender_will_not_send_to_a_stranger() {
    let (_source, folder) = sample();
    let dest = TempDir::new().unwrap();
    let process = Process::receive(&Device::new(), dest.path(), &["--yes"]);
    let out = Device::new().send(&process, &[], &folder);
    assert_eq!(out.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&out.stderr).contains("not a paired device"));
    assert_eq!(entries(dest.path()), 0);
}

#[test]
fn unpaired_senders_are_refused_unless_visible() {
    let (_source, folder) = sample();
    let (receiver, sender) = (Device::new(), Device::new());
    let dest = TempDir::new().unwrap();
    let mut process = Process::receive(&receiver, dest.path(), &[]);
    let print = process.line("Fingerprint: ");
    let out = sender.send(&process, &["--fingerprint", &print], &folder);
    assert_eq!(out.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&out.stderr).contains("not visible"));
    assert_eq!(entries(dest.path()), 0);
}

#[test]
fn visible_receiver_asks_about_unpaired_senders() {
    for (answer, accepted) in [("y\n", true), ("n\n", false), ("\n", false)] {
        let (_source, folder) = sample();
        let (receiver, sender) = (Device::new(), Device::new());
        let dest = TempDir::new().unwrap();
        let mut process = Process::receive(&receiver, dest.path(), &["--visible"]);
        let print = process.line("Fingerprint: ");
        process.answer(answer);

        let out = sender.send(&process, &["--fingerprint", &print], &folder);
        assert_eq!(out.status.success(), accepted, "{answer:?}: {out:?}");
        assert_eq!(process.succeeded(), accepted);
        assert_eq!(entries(dest.path()), usize::from(accepted));
    }
}

#[test]
fn refuses_the_wrong_fingerprint() {
    let (_source, folder) = sample();
    let dest = TempDir::new().unwrap();
    let process = Process::receive(&Device::new(), dest.path(), &["--yes"]);
    let wrong = "0".repeat(64);
    let out = Device::new().send(&process, &["--fingerprint", &wrong], &folder);
    assert_eq!(out.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&out.stderr).contains("fingerprint"));
    assert_eq!(entries(dest.path()), 0);
}

/// Name under which `device` knows its only peer.
fn peer_name(device: &Device) -> String {
    device.list().split_whitespace().next().unwrap().to_owned()
}

#[test]
fn sends_to_a_device_by_name() {
    let (receiver, sender) = paired();
    let (_source, folder) = sample();
    let dest = TempDir::new().unwrap();
    let mut process = Process::receive(&receiver, dest.path(), &[]);
    let name = peer_name(&sender);
    assert!(
        sender
            .run(&["address", &name, &process.address])
            .status
            .success()
    );

    let out = sender
        .command()
        .args(["send", &name])
        .arg(&folder)
        .output()
        .unwrap();
    assert!(out.status.success(), "{out:?}");
    assert!(process.succeeded());
    // Each side has now learnt where the other can be reached.
    assert!(sender.list().contains(&process.address));
}

#[test]
fn an_idle_connection_holds_nobody_up() {
    let (receiver, sender) = paired();
    let (_source, folder) = sample();
    let dest = TempDir::new().unwrap();
    let mut process = Process::receive(&receiver, dest.path(), &[]);
    let _idle: Vec<_> = (0..3)
        .map(|_| std::net::TcpStream::connect(&process.address).unwrap())
        .collect();

    let started = std::time::Instant::now();
    let out = sender.send(&process, &[], &folder);
    assert!(out.status.success(), "{out:?}");
    assert!(process.succeeded());
    // The set-up timeout is 10 seconds.
    assert!(started.elapsed().as_secs() < 5);
}

#[test]
fn sends_text_between_paired_devices() {
    let (receiver, sender) = paired();
    let dest = TempDir::new().unwrap();
    let mut process = Process::receive(&receiver, dest.path(), &[]);

    let out = sender.run(&["send", &process.address, "--text", "https://example.org"]);
    assert!(out.status.success(), "{out:?}");
    process.line("https://example.org");
    assert!(process.succeeded());
    assert_eq!(entries(dest.path()), 0);
}

#[test]
fn takes_text_or_files_not_both() {
    let out = Device::new().run(&["send", "host", "file", "--text", "x"]);
    assert_eq!(out.status.code(), Some(2));
}
