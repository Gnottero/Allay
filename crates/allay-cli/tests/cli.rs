//! End-to-end tests of the `allay` binary. Each simulated device has its own
//! state folder, so the real one is never touched.

mod desktop;

use std::fs;
use std::io::{BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdout, Command, Output, Stdio};

use desktop::Desktop;
use desktop::panel::Panel;
use desktop::tools::Tools;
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
        // Nor show notifications on the real desktop.
        command.env("ALLAY_NOTIFICATIONS", "off");
        command.env("ALLAY_TRAY", "off");
        // Whoever runs the tests may itself be a systemd service.
        command.env_remove("INVOCATION_ID");
        command.env_remove("JOURNAL_STREAM");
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
        let mut command = device.command();
        command.args(args);
        Self::spawn(command)
    }

    fn spawn(mut command: Command) -> Self {
        let mut child = command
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

    /// Stops it as the system would.
    fn terminate(&mut self) {
        let pid = self.child.id().to_string();
        assert!(Command::new("kill").arg(pid).status().unwrap().success());
        assert!(self.succeeded());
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
    // One less than a single address may hold.
    let _idle: Vec<_> = (0..2)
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

// The service.

fn daemon(device: &Device, dir: &Path) -> Process {
    Process::start(device, &["daemon", "--dir", dir.to_str().unwrap()])
}

fn stdout(out: &Output) -> String {
    String::from_utf8_lossy(&out.stdout).into_owned()
}

/// Sends a file to the service in the background.
fn offer(from: &Device, to: &Process, extra: &[&str], path: &Path) -> std::process::Child {
    from.command()
        .arg("send")
        .args(extra)
        .arg(&to.address)
        .arg(path)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap()
}

#[test]
fn the_service_takes_files_and_text_from_paired_devices() {
    let (receiver, sender) = paired();
    let (_source, folder) = sample();
    let dest = TempDir::new().unwrap();
    let mut service = daemon(&receiver, dest.path());

    for _ in 0..2 {
        let out = sender.send(&service, &[], &folder);
        assert!(out.status.success(), "{out:?}");
    }
    // The second copy did not replace the first.
    assert_eq!(entries(dest.path()), 2);

    let out = sender.run(&["send", &service.address, "--text", "a note"]);
    assert!(out.status.success(), "{out:?}");
    service.line("a note");
}

#[test]
fn the_service_asks_about_guests_only_while_visible() {
    let receiver = Device::new();
    let guest = Device::new();
    let (_source, folder) = sample();
    let dest = TempDir::new().unwrap();
    let mut service = daemon(&receiver, dest.path());
    let print = fingerprint(&receiver);
    let pin = ["--fingerprint", print.as_str()];

    let out = guest.send(&service, &pin, &folder);
    assert!(!out.status.success());
    assert!(String::from_utf8_lossy(&out.stderr).contains("not visible"));

    assert!(receiver.run(&["visible"]).status.success());
    for (number, answer, succeeds) in [("1", "reject", false), ("2", "accept", true)] {
        let mut sending = offer(&guest, &service, &pin, &folder);
        service.line(&format!("allay accept {number}"));
        assert!(stdout(&receiver.run(&["status"])).contains("offers"));
        let out = receiver.run(&[answer, number]);
        assert!(out.status.success(), "{out:?}");
        assert_eq!(sending.wait().unwrap().success(), succeeds);
    }
    assert_eq!(entries(dest.path()), 1);
    assert!(!receiver.run(&["accept", "2"]).status.success());

    assert!(receiver.run(&["visible", "off"]).status.success());
    assert!(stdout(&receiver.run(&["status"])).contains("Only paired"));
}

#[test]
fn a_waiting_guest_does_not_hold_up_paired_devices() {
    let (receiver, sender) = paired();
    let guest = Device::new();
    let (_source, folder) = sample();
    let dest = TempDir::new().unwrap();
    let mut service = daemon(&receiver, dest.path());
    let print = fingerprint(&receiver);

    assert!(receiver.run(&["visible"]).status.success());
    let mut waiting = offer(&guest, &service, &["--fingerprint", &print], &folder);
    service.line("allay accept 1");

    let out = sender.send(&service, &[], &folder);
    assert!(out.status.success(), "{out:?}");
    waiting.kill().unwrap();
    let _ = waiting.wait();
}

#[test]
fn pairing_goes_through_the_running_service() {
    let receiver = Device::new();
    let joining = Device::new();
    let dest = TempDir::new().unwrap();
    let service = daemon(&receiver, dest.path());

    // No --port: the service already has the one for this device.
    let mut waiting = receiver
        .command()
        .arg("pair")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let mut lines = BufReader::new(waiting.stdout.take().unwrap()).lines();
    assert!(lines.next().unwrap().unwrap().starts_with("Listening"));

    let mut other = joining
        .command()
        .args(["pair", &service.address])
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    other.stdin.take().unwrap().write_all(b"y\n").unwrap();
    waiting.stdin.take().unwrap().write_all(b"y\n").unwrap();
    assert!(other.wait().unwrap().success());
    assert!(waiting.wait().unwrap().success());

    assert_eq!(receiver.list().lines().count(), 1);
    assert!(receiver.list().contains(' '));
    assert_eq!(joining.list().lines().count(), 1);
}

#[test]
fn there_is_one_service_and_it_says_when_it_is_in_the_way() {
    let device = Device::new();
    let out = device.run(&["status"]);
    assert!(String::from_utf8_lossy(&out.stderr).contains("not running"));

    let dest = TempDir::new().unwrap();
    let dir = dest.path().to_str().unwrap();
    let service = daemon(&device, dest.path());
    let port = service.address.rsplit(':').next().unwrap();

    let out = device.run(&["daemon", "--dir", dir, "--port", "0"]);
    assert!(String::from_utf8_lossy(&out.stderr).contains("already running"));
    let out = device.run(&["receive", "--dir", dir, "--port", port]);
    assert!(String::from_utf8_lossy(&out.stderr).contains("allay daemon"));
}

#[test]
fn one_address_cannot_take_every_place() {
    use std::io::Read;

    let device = Device::new();
    let dest = TempDir::new().unwrap();
    let service = daemon(&device, dest.path());
    let connect = || std::net::TcpStream::connect(&service.address).unwrap();

    let _held: Vec<_> = (0..3).map(|_| connect()).collect();
    let mut extra = connect();
    extra
        .set_read_timeout(Some(std::time::Duration::from_secs(5)))
        .unwrap();
    // Closed at once, long before the set-up timeout.
    assert!(matches!(extra.read(&mut [0]), Ok(0) | Err(_)));
}

/// The fingerprint a device shows when receiving.
fn fingerprint(device: &Device) -> String {
    let dir = TempDir::new().unwrap();
    let mut process = Process::receive(device, dir.path(), &[]);
    process.line("Fingerprint: ")
}

#[test]
fn says_when_the_other_device_is_not_waiting_to_pair() {
    let other = Device::new();
    let dest = TempDir::new().unwrap();
    let service = daemon(&other, dest.path());

    let out = Device::new().run(&["pair", &service.address]);
    assert!(!out.status.success());
    let said = String::from_utf8_lossy(&out.stderr);
    assert!(said.contains("not waiting to pair"), "{said}");
}

#[test]
fn works_without_a_runtime_folder() {
    let data = TempDir::new().unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_allay"))
        .arg("status")
        .env_remove("ALLAY_HOME")
        .env_remove("XDG_RUNTIME_DIR")
        .env("XDG_DATA_HOME", data.path())
        .output()
        .unwrap();
    let said = String::from_utf8_lossy(&out.stderr);
    assert!(said.contains("not running"), "{said}");
}

/// A service whose notifications go to `desktop`.
fn daemon_on(desktop: &Desktop, device: &Device, dir: &Path) -> Process {
    let mut command = device.command();
    command
        .env_remove("ALLAY_NOTIFICATIONS")
        .env("DBUS_SESSION_BUS_ADDRESS", &desktop.address)
        .args(["daemon", "--dir", dir.to_str().unwrap()]);
    Process::spawn(command)
}

#[test]
fn guests_can_be_answered_from_the_notification() {
    let desktop = Desktop::start();
    let receiver = Device::new();
    let guest = Device::new();
    let source = TempDir::new().unwrap();
    let file = source.path().join("<b>&\u{202e}.txt");
    fs::write(&file, "hello").unwrap();
    let dest = TempDir::new().unwrap();
    let service = daemon_on(&desktop, &receiver, dest.path());
    let print = fingerprint(&receiver);
    let pin = ["--fingerprint", print.as_str()];

    // A stranger who is turned away unasked shows nothing: the next
    // notification is about the request below.
    assert!(!guest.send(&service, &pin, &file).status.success());
    assert!(receiver.run(&["visible"]).status.success());

    let mut sending = offer(&guest, &service, &pin, &file);
    let asked = desktop.shown();
    assert_eq!(asked.summary, "Incoming request");
    assert!(asked.body.contains("&lt;b&gt;&amp;.txt"), "{}", asked.body);
    assert!(asked.body.contains("allay accept 1"), "{}", asked.body);
    assert_eq!(
        asked.actions,
        ["allay.reject", "Reject", "allay.accept", "Accept"]
    );
    // Neither a click on the notification itself nor one on another is an
    // answer.
    desktop.click(asked.id, "default");
    desktop.click(asked.id + 100, "allay.accept");
    desktop.click(asked.id, "allay.reject");
    assert!(!sending.wait().unwrap().success());
    assert_eq!(desktop.closed(), asked.id);
    assert_eq!(entries(dest.path()), 0);

    let mut sending = offer(&guest, &service, &pin, &file);
    let asked = desktop.shown();
    desktop.click(asked.id, "allay.accept");
    assert!(sending.wait().unwrap().success());
    assert_eq!(desktop.closed(), asked.id);
    assert_eq!(desktop.shown().summary, "Files received");
    assert_eq!(entries(dest.path()), 1);
}

#[test]
fn notifications_follow_answers_given_elsewhere() {
    let desktop = Desktop::start();
    let receiver = Device::new();
    let guest = Device::new();
    let (_source, folder) = sample();
    let dest = TempDir::new().unwrap();
    let mut service = daemon_on(&desktop, &receiver, dest.path());
    let print = fingerprint(&receiver);
    let pin = ["--fingerprint", print.as_str()];
    assert!(receiver.run(&["visible"]).status.success());

    // A guest who left before being let in: the transfer fails, and says so.
    let mut sending = offer(&guest, &service, &pin, &folder);
    let asked = desktop.shown();
    sending.kill().unwrap();
    sending.wait().unwrap();
    assert!(receiver.run(&["accept", "1"]).status.success());
    assert_eq!(desktop.closed(), asked.id);
    let failed = desktop.shown();
    assert_eq!(failed.summary, "Transfer failed");
    assert!(
        failed.body.ends_with(" lost the connection."),
        "{}",
        failed.body
    );

    // Stopping the service takes away what still asks.
    let mut sending = offer(&guest, &service, &pin, &folder);
    let asked = desktop.shown();
    service.terminate();
    assert_eq!(desktop.closed(), asked.id);
    assert!(!sending.wait().unwrap().success());
}

#[test]
fn the_notification_server_may_start_after_the_service() {
    let mut desktop = Desktop::without_server();
    let receiver = Device::new();
    let guest = Device::new();
    let (_source, folder) = sample();
    let dest = TempDir::new().unwrap();
    let service = daemon_on(&desktop, &receiver, dest.path());
    assert!(receiver.run(&["visible"]).status.success());
    desktop.serve();

    let print = fingerprint(&receiver);
    let mut sending = offer(&guest, &service, &["--fingerprint", &print], &folder);
    let asked = desktop.shown();
    desktop.click(asked.id, "allay.accept");
    assert!(sending.wait().unwrap().success());
}

#[test]
fn text_is_announced_without_its_markup() {
    let desktop = Desktop::start();
    let (receiver, sender) = paired();
    let dest = TempDir::new().unwrap();
    let service = daemon_on(&desktop, &receiver, dest.path());

    let text = "<a href=\"file:///\">here</a>";
    let out = sender.run(&["send", &service.address, "--text", text]);
    assert!(out.status.success(), "{out:?}");
    let note = desktop.shown();
    assert_eq!(note.summary, "Text received");
    assert_eq!(note.actions, ["allay.copy", "Copy"]);
    // The joiner keeps the server from offering to open the file.
    assert!(
        note.body
            .contains("&lt;a href=&quot;file:\u{2060}///&quot;&gt;"),
        "{}",
        note.body
    );
}

/// A service whose tray icon goes to `desktop`.
fn daemon_with_tray(desktop: &Desktop, device: &Device, dir: &Path) -> Process {
    let mut command = device.command();
    command
        .env_remove("ALLAY_TRAY")
        .env("DBUS_SESSION_BUS_ADDRESS", &desktop.address)
        .args(["daemon", "--dir", dir.to_str().unwrap()]);
    Process::spawn(command)
}

#[test]
fn the_tray_icon_appears_when_a_panel_starts_and_switches_visibility() {
    let desktop = Desktop::without_server();
    let device = Device::new();
    let dest = TempDir::new().unwrap();
    let _service = daemon_with_tray(&desktop, &device, dest.path());
    // Long enough for the service to have found no panel.
    std::thread::sleep(std::time::Duration::from_millis(500));
    let panel = Panel::start(&desktop.address).icon();
    assert_eq!(panel.status(), "Active");

    let menu = panel.menu();
    assert!(menu.find("Receiving from paired devices").is_some());
    let switch = menu.find("Visible to unpaired devices for 10").unwrap();
    assert!(!switch.checked);
    panel.click(switch);
    let menu = panel.menu_when(|menu| menu.find("Visible to unpaired devices (10").is_some());
    assert!(stdout(&device.run(&["status"])).contains("Visible to unpaired"));

    // Switched off elsewhere, the menu follows.
    assert!(
        menu.find("Visible to unpaired devices (10")
            .unwrap()
            .checked
    );
    assert!(device.run(&["visible", "off"]).status.success());
    panel.menu_when(|menu| menu.find("Visible to unpaired devices for 10").is_some());
}

#[test]
fn guests_can_be_answered_from_the_tray() {
    let desktop = Desktop::without_server();
    let receiver = Device::new();
    let guest = Device::new();
    let source = TempDir::new().unwrap();
    let file = source.path().join("my_file.txt");
    fs::write(&file, "hello").unwrap();
    let dest = TempDir::new().unwrap();
    let panel = Panel::start(&desktop.address);
    let service = daemon_with_tray(&desktop, &receiver, dest.path());
    let panel = panel.icon();
    assert!(receiver.run(&["visible"]).status.success());
    let print = fingerprint(&receiver);
    let pin = ["--fingerprint", print.as_str()];

    for (answer, succeeds) in [("Reject", false), ("Accept", true)] {
        let mut sending = offer(&guest, &service, &pin, &file);
        let menu = panel.menu_when(|menu| menu.find("Unpaired ").is_some());
        assert_eq!(panel.status(), "NeedsAttention");
        let request = menu.find("Unpaired ").unwrap();
        assert!(request.label.ends_with(": 1 file, 5 B"), "{request:?}");
        // The underscore is doubled, or the menu would swallow it.
        assert!(request.find("my__file.txt").is_some_and(|e| !e.enabled));
        let buttons: Vec<_> = request
            .children
            .iter()
            .filter(|entry| entry.enabled && !entry.label.is_empty())
            .map(|entry| entry.label.as_str())
            .collect();
        assert_eq!(buttons, ["Reject", "Accept"]);
        panel.click(request.find(answer).unwrap());
        assert_eq!(sending.wait().unwrap().success(), succeeds);
        panel.menu_when(|menu| menu.find("Unpaired ").is_none());
        assert_eq!(panel.status(), "Active");
    }
    assert_eq!(entries(dest.path()), 1);
}

/// A service with notifications and a tray on `desktop`, using `tools`.
fn daemon_with_tools(desktop: &Desktop, tools: &Tools, device: &Device, dir: &Path) -> Process {
    let mut command = device.command();
    command
        .env_remove("ALLAY_NOTIFICATIONS")
        .env_remove("ALLAY_TRAY")
        .env("DBUS_SESSION_BUS_ADDRESS", &desktop.address)
        .env("PATH", tools.path())
        .args(["daemon", "--dir", dir.to_str().unwrap()]);
    Process::spawn(command)
}

fn send_text(from: &Device, to: &Process, text: &str) {
    let out = from.run(&["send", &to.address, "--text", text]);
    assert!(out.status.success(), "{out:?}");
}

#[test]
fn received_text_is_copied_only_when_asked() {
    let desktop = Desktop::start();
    let tools = Tools::new();
    let (receiver, sender) = paired();
    let dest = TempDir::new().unwrap();
    let panel = Panel::start(&desktop.address);
    let service = daemon_with_tools(&desktop, &tools, &receiver, dest.path());
    let panel = panel.icon();

    // It looks like an option, and carries an escape sequence.
    send_text(&sender, &service, "-n\n\x1b[2J<b>hi</b>");
    let note = desktop.shown();
    assert_eq!(note.actions, ["allay.copy", "Copy"]);
    // Nothing is copied by arriving, nor by a click on the notification itself.
    desktop.click(note.id, "default");
    desktop.click(note.id, "allay.open");
    let menu = panel.menu_when(|menu| menu.find("Received text").is_some());
    assert_eq!(tools.record("copied"), None);

    desktop.click(note.id, "allay.copy");
    assert_eq!(tools.take("copied"), "-n\n[2J<b>hi</b>");
    assert_eq!(tools.take("copy-args"), "--type text/plain;charset=utf-8\n");

    // The tray does the same, again and again.
    let entry = menu.children.iter().find(|e| e.label.contains(": -n"));
    let entry = entry.expect("no entry for the text");
    assert!(entry.find("Open").is_none());
    panel.click(entry.find("Copy").unwrap());
    assert_eq!(tools.take("copied"), "-n\n[2J<b>hi</b>");
    assert_eq!(tools.record("opened"), None);
}

#[test]
fn only_web_links_can_be_opened() {
    let desktop = Desktop::start();
    let tools = Tools::new();
    let (receiver, sender) = paired();
    let dest = TempDir::new().unwrap();
    let panel = Panel::start(&desktop.address);
    let service = daemon_with_tools(&desktop, &tools, &receiver, dest.path());
    let panel = panel.icon();

    for text in [
        "file:///etc/passwd",
        "javascript:alert(1)",
        "https://a.org b",
    ] {
        send_text(&sender, &service, text);
        let note = desktop.shown();
        assert_eq!(note.actions, ["allay.copy", "Copy"], "{text}");
        // A server that reports it anyway is not obeyed.
        desktop.click(note.id, "allay.open");
    }

    send_text(&sender, &service, "https://example.org/a?b=1&c=2\n");
    let note = desktop.shown();
    assert_eq!(note.actions, ["allay.copy", "Copy", "allay.open", "Open"]);
    assert_eq!(tools.record("opened"), None);
    desktop.click(note.id, "allay.open");
    assert_eq!(tools.take("opened"), "https://example.org/a?b=1&c=2\n");

    // Newest first, and only the link can be opened.
    let menu = panel.menu_when(|menu| menu.find("Received text").is_some());
    let texts: Vec<_> = menu
        .children
        .iter()
        .filter(|entry| entry.find("Copy").is_some())
        .collect();
    assert_eq!(texts.len(), 4);
    assert!(texts[0].label.contains("example.org"), "{texts:?}");
    assert!(texts[1..].iter().all(|entry| entry.find("Open").is_none()));
    panel.click(texts[0].find("Open").unwrap());
    assert_eq!(tools.take("opened"), "https://example.org/a?b=1&c=2\n");
}

#[test]
fn only_the_latest_texts_are_kept() {
    let desktop = Desktop::start();
    let tools = Tools::new();
    let (receiver, sender) = paired();
    let dest = TempDir::new().unwrap();
    let service = daemon_with_tools(&desktop, &tools, &receiver, dest.path());

    let first = {
        send_text(&sender, &service, "text 0");
        desktop.shown().id
    };
    for number in 1..5 {
        send_text(&sender, &service, &format!("text {number}"));
        desktop.shown();
    }
    // The sixth pushes out the first, whose buttons would no longer work.
    send_text(&sender, &service, "text 5");
    assert_eq!(desktop.closed(), first);
    assert_eq!(desktop.shown().summary, "Text received");
}

#[test]
fn the_tray_shows_a_send_until_it_ends_however_it_ends() {
    let desktop = Desktop::without_server();
    let (sender, receiver) = (Device::new(), Device::new());
    let dest = TempDir::new().unwrap();
    let panel = Panel::start(&desktop.address);
    let _service = daemon_with_tray(&desktop, &sender, dest.path());
    let panel = panel.icon();
    let (_source, folder) = sample();
    let print = fingerprint(&receiver);

    for answered in [true, false] {
        // Waiting to be let in holds the send still.
        let into = TempDir::new().unwrap();
        let mut asked = Process::receive(&receiver, into.path(), &["--visible"]);
        let mut sending = offer(&sender, &asked, &["--fingerprint", &print], &folder);
        let to = format!("Sending to {}: 0%", asked.address);
        panel.menu_when(|menu| menu.find(&to).is_some());
        assert!(panel.menu().find("Sending, 0%").is_some());
        assert_eq!(panel.icon_name(), "");
        assert_eq!(panel.drawn(), [22, 44]);

        if answered {
            asked.answer("y\n");
            assert!(sending.wait().unwrap().success());
        } else {
            sending.kill().unwrap();
            sending.wait().unwrap();
        }
        panel.menu_when(|menu| menu.find("Sending").is_none());
        assert_eq!(panel.icon_name(), "document-send");
        assert!(panel.drawn().is_empty());
    }
}

// Running under systemd.

#[test]
fn a_service_gives_each_tool_a_scope_of_its_own() {
    let desktop = Desktop::start();
    let tools = Tools::new();
    let (receiver, sender) = paired();
    let dest = TempDir::new().unwrap();
    let mut command = receiver.command();
    command
        .env_remove("ALLAY_NOTIFICATIONS")
        .env("INVOCATION_ID", "0123456789abcdef")
        .env("DBUS_SESSION_BUS_ADDRESS", &desktop.address)
        .env("PATH", tools.path())
        .args(["daemon", "--dir", dest.path().to_str().unwrap()]);
    let service = Process::spawn(command);

    send_text(&sender, &service, "https://example.org");
    let note = desktop.shown();
    // The description keeps the link out of the journal.
    let scoped =
        |tool| format!("--user --scope --collect --quiet --description=Allay: {tool} -- {tool}");
    desktop.click(note.id, "allay.copy");
    assert_eq!(tools.take("copied"), "https://example.org");
    assert_eq!(
        tools.take("scoped"),
        format!("{} --type text/plain;charset=utf-8\n", scoped("wl-copy"))
    );
    desktop.click(note.id, "allay.open");
    assert_eq!(tools.take("opened"), "https://example.org\n");
    assert_eq!(
        tools.take("scoped"),
        format!("{} https://example.org\n", scoped("xdg-open"))
    );
}

#[test]
fn the_words_of_a_message_stay_out_of_the_journal() {
    let (receiver, sender) = paired();
    let dest = TempDir::new().unwrap();
    // Stands in for systemd, which names the stream it reads as the journal.
    let mut command = Command::new("sh");
    command
        .args([
            "-c",
            "JOURNAL_STREAM=$(stat -L -c %d:%i /proc/$$/fd/1) exec \"$0\" \"$@\"",
            env!("CARGO_BIN_EXE_allay"),
            "daemon",
            "--dir",
        ])
        .arg(dest.path())
        .envs(
            receiver
                .command()
                .get_envs()
                .filter_map(|(key, value)| Some((key, value?))),
        )
        .env_remove("INVOCATION_ID");
    let mut service = Process::spawn(command);

    send_text(&sender, &service, "a secret word");
    let said = service.line(&format!("{} sent text, ", peer_name(&receiver)));
    assert_eq!(said, "13 B");
    service.terminate();
    let mut rest = String::new();
    service.stdout.read_to_string(&mut rest).unwrap();
    assert!(!rest.contains("secret"), "{rest}");
}

// `allay doctor`.

/// A command for `device` that finds only the stand-ins.
fn examined(desktop: &Desktop, tools: &Tools, device: &Device) -> Command {
    let mut command = device.command();
    command
        .env_remove("ALLAY_NOTIFICATIONS")
        .env_remove("ALLAY_TRAY")
        .env_remove("XDG_CURRENT_DESKTOP")
        .env_remove("XDG_SESSION_TYPE")
        .env("DBUS_SESSION_BUS_ADDRESS", &desktop.address)
        .env("WAYLAND_DISPLAY", "wayland-test")
        .env("PATH", tools.only());
    command
}

/// What the doctor says, and whether it found no problem.
fn doctor(mut command: Command, extra: &[&str]) -> (String, bool) {
    let out = command.arg("doctor").args(extra).output().unwrap();
    (stdout(&out), out.status.success())
}

#[test]
fn a_healthy_setup_has_no_problems() {
    let desktop = Desktop::start();
    let tools = Tools::new();
    tools.answer("enabled", "enabled");
    tools.answer("session", "active");
    let (receiver, sender) = paired();
    let dest = TempDir::new().unwrap();
    let mut command = examined(&desktop, &tools, &receiver);
    command.args(["daemon", "--dir", dest.path().to_str().unwrap()]);
    let service = Process::spawn(command);

    let (said, healthy) = doctor(examined(&desktop, &tools, &receiver), &[]);
    assert!(healthy, "{said}");
    for expected in [
        "ok       The service is running",
        "ok       It starts with your session",
        "ok       WAYLAND_DISPLAY is set",
        "ok       wl-copy is installed",
        "ok       Notifications can be shown",
        "will use rofi",
    ] {
        assert!(said.contains(expected), "{expected:?} not in:\n{said}");
    }

    // The other side reaches it, and says so without sending anything.
    let name = peer_name(&sender);
    sender.run(&["address", &name, &service.address]);
    let (said, _) = doctor(examined(&desktop, &tools, &sender), &["--port", "0"]);
    assert!(said.contains(&format!("{name} answers")), "{said}");
    assert!(!said.contains("127.0.0.1"), "{said}");
    assert_eq!(history(&receiver), "Nothing sent or received yet\n");
}

#[test]
fn what_the_service_lacks_is_reported() {
    let desktop = Desktop::start();
    let tools = Tools::new();
    tools.answer("environment", "WAYLAND_DISPLAY=wayland-1");
    let device = Device::new();
    let dest = TempDir::new().unwrap();
    let mut command = examined(&desktop, &tools, &device);
    command
        .env_remove("WAYLAND_DISPLAY")
        .args(["daemon", "--dir", dest.path().to_str().unwrap()]);
    let _service = Process::spawn(command);
    tools.remove("wl-copy");

    // Asked from a terminal that does have the display.
    let (said, healthy) = doctor(examined(&desktop, &tools, &device), &[]);
    assert!(!healthy, "{said}");
    for expected in [
        "PROBLEM  WAYLAND_DISPLAY is not set",
        "systemctl --user restart allay",
        "PROBLEM  wl-copy is not installed",
        "Install wl-clipboard",
    ] {
        assert!(said.contains(expected), "{expected:?} not in:\n{said}");
    }
}

#[test]
fn a_service_without_a_session_bus_is_reported() {
    let desktop = Desktop::start();
    let tools = Tools::new();
    let device = Device::new();
    let (dest, runtime) = (TempDir::new().unwrap(), TempDir::new().unwrap());
    let mut command = examined(&desktop, &tools, &device);
    command
        .env_remove("DBUS_SESSION_BUS_ADDRESS")
        .env("XDG_RUNTIME_DIR", runtime.path())
        .args(["daemon", "--dir", dest.path().to_str().unwrap()]);
    let _service = Process::spawn(command);

    // Asked from a terminal that does have one.
    let (said, healthy) = doctor(examined(&desktop, &tools, &device), &[]);
    assert!(!healthy, "{said}");
    assert!(
        said.contains("PROBLEM  The service has no session bus"),
        "{said}"
    );
    assert!(!said.contains("Notifications can be shown"), "{said}");
}

#[test]
fn a_service_that_is_not_running_is_a_problem() {
    let desktop = Desktop::start();
    let tools = Tools::new();
    tools.answer("enabled", "enabled");
    tools.answer("state", "ActiveState=failed\nResult=start-limit-hit");
    let device = Device::new();
    let taken = std::net::TcpListener::bind("[::]:0").unwrap();
    let port = taken.local_addr().unwrap().port().to_string();

    let (said, healthy) = doctor(examined(&desktop, &tools, &device), &["--port", &port]);
    assert!(!healthy, "{said}");
    for expected in [
        "PROBLEM  The service is not running",
        "reset-failed",
        &format!("PROBLEM  Something else is using TCP port {port}"),
        "systemd is not told when your session starts",
        "No paired devices",
    ] {
        assert!(said.contains(expected), "{expected:?} not in:\n{said}");
    }
    // Looking creates no key.
    assert_eq!(entries(device.0.path()), 0);
}

#[test]
fn firewalld_is_asked_what_it_allows() {
    let desktop = Desktop::start();
    let tools = Tools::new();
    // ufw, firewalld, nftables, iptables.
    tools.answer("firewalls", "inactive\nactive\ninactive\ninactive");
    let device = Device::new();
    for (open, expected) in [
        (true, "ok       firewalld allows"),
        (false, "PROBLEM  firewalld does not allow"),
    ] {
        tools.firewalld(open);
        let (said, _) = doctor(examined(&desktop, &tools, &device), &["--port", "0"]);
        assert!(said.contains(expected), "{said}");
    }
}

#[test]
fn an_unreachable_device_is_only_noted() {
    let desktop = Desktop::start();
    let tools = Tools::new();
    let (_receiver, sender) = paired();
    let name = peer_name(&sender);
    sender.run(&["address", &name, "127.0.0.1:1"]);

    let (said, _) = doctor(examined(&desktop, &tools, &sender), &["--port", "0"]);
    let expected = format!("note     {name} cannot be reached");
    assert!(said.contains(&expected), "{said}");
}

// Sending from the desktop.

/// A sender whose launcher is a stand-in and whose notifications go to `desktop`.
fn picking(desktop: &Desktop, tools: &Tools, sender: &Device) -> Command {
    let mut command = sender.command();
    command
        .env_remove("ALLAY_NOTIFICATIONS")
        .env("DBUS_SESSION_BUS_ADDRESS", &desktop.address)
        .env("PATH", tools.path())
        .env_remove("XDG_CURRENT_DESKTOP")
        .args(["send", "--pick"]);
    command
}

#[test]
fn sends_to_the_device_chosen_in_the_launcher() {
    let desktop = Desktop::start();
    let tools = Tools::new();
    let (first, sender) = paired();
    let second = Device::new();
    assert!(pair(&second, &sender, ["y\n", "y\n"]).1);
    // Both go by the host's name, so the second was given a number.
    let names: Vec<String> = sender
        .list()
        .lines()
        .map(|line| line.split_whitespace().next().unwrap().to_owned())
        .collect();
    let dest = TempDir::new().unwrap();
    let mut process = Process::receive(&second, dest.path(), &[]);
    sender.run(&["address", &names[1], &process.address]);
    let (_source, folder) = sample();
    tools.choose(&names[1]);

    let out = picking(&desktop, &tools, &sender)
        .arg("--")
        .arg(&folder)
        .output()
        .unwrap();
    assert!(out.status.success(), "{out:?}");
    assert!(process.succeeded());
    assert_eq!(
        fs::read(dest.path().join("folder/inner/file")).unwrap(),
        b"contents"
    );
    assert_eq!(tools.take("offered"), names.join("\n"));
    let mut note = desktop.shown();
    // A slow machine may have the send announced first.
    if note.summary == "Sending" {
        note = desktop.shown();
    }
    assert_eq!(note.summary, "Sent");
    assert_eq!(note.body, format!("1 file (8 B) to {}", names[1]));
    drop(first);
}

#[test]
fn closing_the_launcher_sends_nothing() {
    let desktop = Desktop::start();
    let tools = Tools::new();
    let (_receiver, sender) = paired();
    let (_source, folder) = sample();

    let out = picking(&desktop, &tools, &sender)
        .arg(&folder)
        .output()
        .unwrap();
    assert!(out.status.success(), "{out:?}");
    assert!(String::from_utf8_lossy(&out.stderr).contains("Nothing sent"));

    // Nor is something typed that is not on the list.
    tools.choose("somewhere.example");
    let out = picking(&desktop, &tools, &sender)
        .arg(&folder)
        .output()
        .unwrap();
    assert!(out.status.success(), "{out:?}");
    assert!(String::from_utf8_lossy(&out.stderr).contains("Nothing sent"));
    // Neither was announced.
    assert!(desktop.is_quiet());
}

#[test]
fn gnome_is_asked_with_a_dialog() {
    let desktop = Desktop::start();
    let tools = Tools::new();
    let (_receiver, sender) = paired();
    let (_source, folder) = sample();

    for (environment, launcher) in [("Hyprland", "rofi\n"), ("ubuntu:GNOME", "zenity\n")] {
        let out = picking(&desktop, &tools, &sender)
            .env("XDG_CURRENT_DESKTOP", environment)
            .arg(&folder)
            .output()
            .unwrap();
        assert!(out.status.success(), "{out:?}");
        assert_eq!(tools.take("launcher"), launcher);
    }
}

#[test]
fn a_picked_send_that_fails_says_so() {
    let desktop = Desktop::start();
    let tools = Tools::new();
    let failed = |mut command: Command, why: &str| {
        let out = command.output().unwrap();
        assert_eq!(out.status.code(), Some(1), "{out:?}");
        let mut note = desktop.shown();
        if note.summary == "Sending" {
            note = desktop.shown();
        }
        assert_eq!(note.summary, "Not sent");
        assert!(note.body.contains(why), "{}", note.body);
    };
    let (_source, folder) = sample();

    let mut alone = picking(&desktop, &tools, &Device::new());
    alone.arg(&folder);
    failed(alone, "no paired devices");

    let (_receiver, sender) = paired();
    let mut missing = picking(&desktop, &tools, &sender);
    missing.arg("/nonexistent");
    tools.choose(&peer_name(&sender));
    failed(missing, "/nonexistent");

    let empty = TempDir::new().unwrap();
    let mut no_launcher = picking(&desktop, &tools, &sender);
    no_launcher.arg(&folder).env("PATH", empty.path());
    failed(no_launcher, "no launcher found");
}

#[test]
fn picking_takes_no_receiver_or_fingerprint() {
    let print = "0".repeat(64);
    for args in [
        &["send", "--pick"][..],
        &["send", "--pick", "--fingerprint", &print, "file"],
    ] {
        let out = Device::new().run(args);
        assert_eq!(out.status.code(), Some(2), "{args:?}");
    }
}

// Sending to several devices.

/// A sender paired with two receivers, and their names.
fn paired_with_two() -> ([Device; 2], Device, Vec<String>) {
    let (first, sender) = paired();
    let second = Device::new();
    assert!(pair(&second, &sender, ["y\n", "y\n"]).1);
    // Both go by the host's name, so the second was given a number.
    let names = sender
        .list()
        .lines()
        .map(|line| line.split_whitespace().next().unwrap().to_owned())
        .collect();
    ([first, second], sender, names)
}

/// Starts both receiving and tells the sender where they are.
fn both_receiving(
    receivers: &[Device; 2],
    sender: &Device,
    names: &[String],
) -> ([TempDir; 2], [Process; 2]) {
    let dest = [TempDir::new().unwrap(), TempDir::new().unwrap()];
    let processes = [0, 1].map(|i| {
        let process = Process::receive(&receivers[i], dest[i].path(), &[]);
        sender.run(&["address", &names[i], &process.address]);
        process
    });
    (dest, processes)
}

fn arrived(dest: &TempDir) -> Vec<u8> {
    fs::read(dest.path().join("folder/inner/file")).unwrap()
}

#[test]
fn sends_to_several_devices_at_once() {
    let (receivers, sender, names) = paired_with_two();
    let (dest, mut processes) = both_receiving(&receivers, &sender, &names);
    let (_source, folder) = sample();

    let out = sender
        .command()
        .args(["send", "--to", &names[0], "--to", &names[1]])
        .arg(&folder)
        .output()
        .unwrap();
    assert!(out.status.success(), "{out:?}");
    for (process, dest) in processes.iter_mut().zip(&dest) {
        assert!(process.succeeded());
        assert_eq!(arrived(dest), b"contents");
    }
    let record = history(&sender);
    assert_eq!(record.lines().count(), 2, "{record}");
    for name in &names {
        assert!(
            record.contains(&format!("sent to {name}: 1 file")),
            "{record}"
        );
    }
}

#[test]
fn one_unreachable_device_does_not_stop_the_others() {
    let (receivers, sender, names) = paired_with_two();
    let dest = TempDir::new().unwrap();
    let mut process = Process::receive(&receivers[1], dest.path(), &[]);
    sender.run(&["address", &names[1], &process.address]);
    // Nothing listens there.
    sender.run(&["address", &names[0], "127.0.0.1:1"]);
    let (_source, folder) = sample();

    let out = sender
        .command()
        .args(["send", "--to", &names[0], "--to", &names[1]])
        .arg(&folder)
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(1), "{out:?}");
    let said = String::from_utf8_lossy(&out.stderr);
    let failed = format!("{}: cannot reach", names[0]);
    assert!(said.contains(&failed), "{said}");
    assert!(process.succeeded());
    assert_eq!(arrived(&dest), b"contents");
    let record = history(&sender);
    assert_eq!(record.lines().count(), 1, "{record}");
}

#[test]
fn several_devices_can_be_chosen_in_the_launcher() {
    let desktop = Desktop::start();
    let tools = Tools::new();
    let (receivers, sender, names) = paired_with_two();
    let (dest, mut processes) = both_receiving(&receivers, &sender, &names);
    let (_source, folder) = sample();
    tools.choose(&names.join("\n"));

    let out = picking(&desktop, &tools, &sender)
        .arg(&folder)
        .output()
        .unwrap();
    assert!(out.status.success(), "{out:?}");
    for (process, dest) in processes.iter_mut().zip(&dest) {
        assert!(process.succeeded());
        assert_eq!(arrived(dest), b"contents");
    }
    let mut note = desktop.shown();
    // A slow machine may have the send announced first.
    if note.summary == "Sending" {
        note = desktop.shown();
    }
    assert_eq!(note.summary, "Sent");
    let lines = names.iter().map(|name| format!("1 file (8 B) to {name}"));
    assert_eq!(note.body, lines.collect::<Vec<_>>().join("\n"));
}

#[test]
fn several_receivers_are_named_once_each_and_without_a_fingerprint() {
    let print = "0".repeat(64);
    for args in [
        &["send", "--to", "a", "--to", "a", "file"][..],
        &[
            "send",
            "--to",
            "a",
            "--to",
            "b",
            "--fingerprint",
            &print,
            "file",
        ],
        &["send", "--to", "a", "--pick", "file"],
        &["send", "--to", "a"],
    ] {
        let out = Device::new().run(args);
        assert_eq!(out.status.code(), Some(2), "{args:?}");
    }
}

fn history(device: &Device) -> String {
    let mut command = device.command();
    stdout(&command.env("TZ", "UTC").arg("history").output().unwrap())
}

#[test]
fn both_sides_remember_what_was_transferred() {
    let (receiver, sender) = paired();
    assert_eq!(history(&sender), "Nothing sent or received yet\n");

    let (_source, folder) = sample();
    let dest = TempDir::new().unwrap();
    let mut service = daemon(&receiver, dest.path());
    assert!(sender.send(&service, &[], &folder).status.success());
    service.line("Received ");
    send_text(&sender, &service, "a secret word");
    service.line("a secret word");

    let name = peer_name(&sender);
    let sent = history(&sender);
    let lines: Vec<_> = sent.lines().collect();
    assert_eq!(lines.len(), 2, "{sent}");
    let files = format!("  sent to {name}: 1 file, 8 B: folder");
    assert!(lines[0].ends_with(&files), "{sent}");
    assert!(lines[1].ends_with(&format!("  sent to {name}: text, 13 B")));
    // A date and a time, not seconds.
    assert!(lines[0].starts_with("20"), "{sent}");

    let name = peer_name(&receiver);
    let received = history(&receiver);
    let files = format!(
        "  received from {name}: 1 file, 8 B: folder (in {})",
        dest.path().display()
    );
    assert!(
        received.lines().next().unwrap().ends_with(&files),
        "{received}"
    );
    assert!(received.contains("text, 13 B"), "{received}");

    // The text itself is not kept by either.
    for device in [&sender, &receiver] {
        let file = fs::read_to_string(device.0.path().join("history")).unwrap();
        assert!(!file.contains("secret"), "{file}");
    }
}

#[test]
fn a_refused_stranger_leaves_no_history() {
    let (receiver, stranger) = (Device::new(), Device::new());
    let (_source, folder) = sample();
    let dest = TempDir::new().unwrap();
    let service = daemon(&receiver, dest.path());
    let print = fingerprint(&receiver);
    let out = stranger.send(&service, &["--fingerprint", &print], &folder);
    assert!(!out.status.success(), "{out:?}");
    assert!(!receiver.0.path().join("history").exists());
    // The sender remembers its attempt, and that it did not know the receiver.
    let tried = history(&stranger);
    assert!(
        tried.contains("failed to send to unpaired 127.0.0.1:"),
        "{tried}"
    );
    assert!(tried.contains("not visible"), "{tried}");
}

#[test]
fn a_guest_is_remembered_as_one() {
    let (receiver, guest) = (Device::new(), Device::new());
    let (_source, folder) = sample();
    let dest = TempDir::new().unwrap();
    let mut process = Process::receive(&receiver, dest.path(), &["--yes"]);
    let print = fingerprint(&receiver);
    let out = guest.send(&process, &["--fingerprint", &print], &folder);
    assert!(out.status.success(), "{out:?}");
    assert!(process.succeeded());

    let received = history(&receiver);
    let who = "received from unpaired 127.0.0.1:";
    assert!(received.contains(who), "{received}");
    assert!(received.contains(&fingerprint(&guest)[..16]), "{received}");
}
