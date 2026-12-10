//! `allay doctor`: looks for what commonly goes wrong. It only reads and asks,
//! and prints no addresses or keys, so that the report can be shared.

use std::collections::HashMap;
use std::ffi::{OsStr, OsString};
use std::fs;
use std::net::TcpListener;
use std::os::unix::ffi::OsStringExt;
use std::path::Path;
use std::process::Command;
use std::sync::Arc;
use std::time::Duration;

use allay_core::{Device, displayable, recognise};
use allay_linux::{installed, launcher, services};
use allay_net::{Browser, connect_first, local_addresses};
use tokio::sync::mpsc;
use tokio::time::{Instant, timeout, timeout_at};

use crate::control::{Client, Reply, Request, Status};
use crate::local::{self, state_dir};
use crate::{Failure, discover};
use allay_service::together;

/// How long a paired device is given to answer.
const ANSWER: Duration = Duration::from_secs(8);
const UNIT: &str = "allay.service";

type Environment = HashMap<OsString, OsString>;

#[derive(Default)]
struct Report {
    problems: u32,
}

impl Report {
    fn ok(&self, what: &str) {
        println!("ok       {what}");
    }

    fn note(&self, what: &str, advice: &[&str]) {
        line("note", what, advice);
    }

    fn problem(&mut self, what: &str, advice: &[&str]) {
        self.problems += 1;
        line("PROBLEM", what, advice);
    }
}

fn line(kind: &str, what: &str, advice: &[&str]) {
    println!("{kind:8} {what}");
    for step in advice {
        println!("         {step}");
    }
}

/// `port` is the one the service would use, if it is not there to say.
pub async fn run(port: u16) -> Result<(), Failure> {
    let mut report = Report::default();
    let (status, environment) = service(&mut report, port).await;
    let port = status.map_or(port, |status| status.port);
    session(&mut report, &environment);
    desktop(&mut report, &environment).await;
    firewall(&mut report, port);
    network(&mut report, port, &environment).await?;
    match report.problems {
        0 => Ok(()),
        1 => Err("1 problem found".into()),
        n => Err(format!("{n} problems found").into()),
    }
}

/// Whether the service runs and will run again. Also returns the environment it
/// runs in, or else this one.
async fn service(report: &mut Report, port: u16) -> (Option<Status>, Environment) {
    let ours: Environment = std::env::vars_os().collect();
    // Absent where there is no systemd.
    let enabled = systemctl(&["--user", "is-enabled", UNIT]);
    let state = systemctl(&["--user", "show", UNIT, "-p", "ActiveState", "-p", "Result"])
        .unwrap_or_default();
    let given_up = state.lines().any(|line| line == "Result=start-limit-hit");
    let failed = given_up || state.lines().any(|line| line == "ActiveState=failed");
    let reset = "systemctl --user reset-failed allay && systemctl --user start allay";

    let found = match Client::connect().await {
        Ok(Some(mut client)) => {
            let environment = client.pid().and_then(environment_of);
            match client.ask(&Request::Status).await {
                Ok(Reply::Status(status)) => Ok(Some((status, environment))),
                _ => Err("the service does not answer".into()),
            }
        }
        Ok(None) => Ok(None),
        Err(error) => Err(error),
    };
    let (status, environment) = match found {
        Ok(Some((status, environment))) => {
            report.ok(&format!(
                "The service is running: port {}, saving into {}",
                status.port,
                shortened(&status.dir)
            ));
            if !Path::new(&status.dir).is_dir() {
                report.problem("The folder it saves into is gone", &["Restart the service"]);
            }
            if failed {
                report.note(
                    "It was started by hand, and the systemd unit has failed",
                    &["Stop it, then run:", reset],
                );
            }
            if environment.is_none() {
                report.note(
                    "Cannot see the service's environment; checking this terminal's",
                    &[],
                );
            }
            (Some(status), environment.unwrap_or(ours))
        }
        Ok(None) => {
            let advice: &[&str] = if given_up {
                &[
                    "systemd gave up after repeated failures. See why, then run:",
                    reset,
                ]
            } else if enabled.as_deref().is_some_and(|word| word != "not-found") {
                &["systemctl --user start allay", "journalctl --user -u allay"]
            } else {
                &["Install the user service (docs/INSTALL.md), or run `allay daemon`"]
            };
            report.problem("The service is not running", advice);
            // As the service would bind it.
            if TcpListener::bind(("::", port))
                .is_err_and(|error| error.kind() == std::io::ErrorKind::AddrInUse)
            {
                report.problem(
                    &format!("Something else is using TCP port {port}"),
                    &["`allay receive` or another program has to stop first"],
                );
            }
            (None, ours)
        }
        Err(error) => {
            report.problem(&error.to_string(), &["systemctl --user restart allay"]);
            (None, ours)
        }
    };

    match enabled.as_deref() {
        Some("enabled") => {
            let session = systemctl(&["--user", "is-active", "graphical-session.target"]);
            if session.as_deref() == Some("active") {
                report.ok("It starts with your session");
            } else {
                report.problem(
                    "systemd is not told when your session starts, so the service will not",
                    &["See \"If it does not start at login\" in docs/INSTALL.md"],
                );
            }
        }
        Some(_) => report.note(
            "The service does not start with your session",
            &["See docs/INSTALL.md"],
        ),
        None => {}
    }
    (status, environment)
}

/// The display and the tools that Copy, Open and `send --pick` need.
fn session(report: &mut Report, environment: &Environment) {
    let get = |name: &str| {
        let value = environment.get(OsStr::new(name));
        value.filter(|value| !value.is_empty())
    };
    let path = get("PATH").cloned().unwrap_or_default();

    if get("WAYLAND_DISPLAY").is_some() {
        report.ok("WAYLAND_DISPLAY is set");
    } else if get("XDG_SESSION_TYPE").is_some_and(|kind| kind == "x11") {
        report.note("This is an X11 session, and copying needs Wayland", &[]);
    } else {
        let known = systemctl(&["--user", "show-environment"])
            .is_some_and(|all| all.lines().any(|l| l.starts_with("WAYLAND_DISPLAY=")));
        let advice = if known {
            "It started too early: systemctl --user restart allay"
        } else {
            "See \"If it does not start at login\" in docs/INSTALL.md"
        };
        report.problem("WAYLAND_DISPLAY is not set, so Copy cannot work", &[advice]);
    }

    for (tool, does, package) in [
        ("wl-copy", "Copy", "wl-clipboard"),
        ("xdg-open", "Open", "xdg-utils"),
    ] {
        if installed(tool, &path) {
            report.ok(&format!("{tool} is installed"));
        } else {
            report.problem(
                &format!("{tool} is not installed, so {does} does not work"),
                &[&format!("Install {package}")],
            );
        }
    }

    let desktop = std::env::var("XDG_CURRENT_DESKTOP").unwrap_or_default();
    let path = std::env::var_os("PATH").unwrap_or_default();
    match launcher(&desktop, &path) {
        Some(name) => report.ok(&format!("`allay send --pick` will use {name}")),
        None => report.note(
            "No launcher for `allay send --pick`",
            &["Install zenity, rofi, fuzzel or wofi"],
        ),
    }
}

/// The notification server and the panel.
async fn desktop(report: &mut Report, environment: &Environment) {
    let wanted = |name: &str| {
        environment
            .get(OsStr::new(name))
            .is_none_or(|value| value != "off")
    };
    let (notifications, tray) = (wanted("ALLAY_NOTIFICATIONS"), wanted("ALLAY_TRAY"));
    if !notifications && !tray {
        return;
    }
    // The service's way to the bus, which may differ from ours.
    let has = |name: &str| environment.get(OsStr::new(name));
    let socket = has("XDG_RUNTIME_DIR").map(|dir| Path::new(dir).join("bus"));
    if has("DBUS_SESSION_BUS_ADDRESS").is_none() && !socket.is_some_and(|path| path.exists()) {
        return report.problem(
            "The service has no session bus: no notifications or tray icon",
            &["systemctl --user restart allay, from inside your desktop session"],
        );
    }
    let found = match timeout(Duration::from_secs(5), services()).await {
        Ok(Ok(found)) => found,
        _ => {
            return report.problem(
                "The session bus cannot be reached: no notifications or tray icon",
                &["Run this inside your desktop session"],
            );
        }
    };
    if notifications && found.notifications {
        report.ok("Notifications can be shown");
    } else if notifications {
        report.problem(
            "Nothing shows notifications",
            &["Start a notification server, such as dunst or mako"],
        );
    }
    if tray && found.tray {
        report.ok("The panel takes tray icons");
    } else if tray {
        report.note(
            "No tray icon: the panel does not take them",
            &["GNOME needs the AppIndicator extension"],
        );
    }
}

/// Rules cannot be read without root, except by asking firewalld.
fn firewall(report: &mut Report, port: u16) {
    let units = [
        "ufw.service",
        "firewalld.service",
        "nftables.service",
        "iptables.service",
    ];
    let states = systemctl(&[&["is-active"][..], &units].concat()).unwrap_or_default();
    let mut states = states.lines().map(|state| state == "active");
    let [ufw, firewalld, nftables, iptables] = [(); 4].map(|()| states.next() == Some(true));
    let needs = format!("TCP port {port} and UDP 5353");

    if firewalld {
        let query = |what: String| {
            let status = Command::new("firewall-cmd").arg(what).output();
            status.ok().and_then(|out| out.status.code())
        };
        let open = [
            query(format!("--query-port={port}/tcp")),
            query("--query-service=mdns".into()),
        ];
        let allow = [
            &format!("sudo firewall-cmd --permanent --add-port={port}/tcp"),
            "sudo firewall-cmd --permanent --add-service=mdns",
            "sudo firewall-cmd --reload",
        ];
        if open == [Some(0), Some(0)] {
            report.ok(&format!("firewalld allows {needs}"));
        } else if open.contains(&Some(1)) {
            report.problem(&format!("firewalld does not allow {needs}"), &allow);
        } else {
            report.note(&format!("firewalld is on and must allow {needs}"), &allow);
        }
    } else if ufw && ufw_enabled(&fs::read_to_string("/etc/ufw/ufw.conf").unwrap_or_default()) {
        report.note(
            &format!("ufw is on and must allow {needs}"),
            &[
                &format!("sudo ufw allow {port}/tcp"),
                "sudo ufw allow 5353/udp",
            ],
        );
    } else if nftables || iptables {
        report.note(
            &format!("A firewall is on; check that it allows {needs}"),
            &[],
        );
    } else {
        report.ok("No firewall service is on (rules added by hand are not seen)");
    }
}

/// `ufw`'s unit stays active when the firewall itself is switched off.
fn ufw_enabled(config: &str) -> bool {
    !config.lines().any(|line| line.trim() == "ENABLED=no")
}

/// Whether paired devices announce themselves and answer.
async fn network(report: &mut Report, port: u16, service: &Environment) -> Result<(), Failure> {
    if local_addresses(port).is_empty() {
        report.problem("This computer is not connected to a network", &[]);
    }
    // Nothing is created by looking.
    let set_up = state_dir()?.join("identity-key").is_file();
    let local = set_up.then(local::open).transpose()?;
    let devices = match &local {
        Some(local) => local.store.devices()?,
        None => Vec::new(),
    };
    let Some(local) = local.filter(|_| !devices.is_empty()) else {
        report.note("No paired devices", &["Pair one with `allay pair`"]);
        return Ok(());
    };

    let off = service
        .get(OsStr::new("ALLAY_DISCOVERY"))
        .is_some_and(|value| value == "off");
    let searching = discover::enabled() && !off;
    let found = if searching {
        match announced(&devices).await {
            Ok(found) => found,
            Err(error) => {
                report.problem(&format!("Cannot search the network: {error}"), &[]);
                HashMap::new()
            }
        }
    } else {
        report.note("Discovery is switched off (ALLAY_DISCOVERY)", &[]);
        HashMap::new()
    };

    let answers = devices.iter().map(|device| {
        let identity = Arc::clone(&local.identity);
        let announced = found.get(&device.key_hash);
        async move {
            let (sender, candidates) = mpsc::channel(64);
            let known = announced.into_iter().flatten().cloned();
            let known = known
                .chain(device.candidates())
                .chain([device.name.clone()]);
            for address in known {
                let _ = sender.try_send(address);
            }
            drop(sender);
            // Nothing is sent: reaching it is the whole question.
            let connected = connect_first(candidates, identity, device.fingerprint());
            matches!(timeout(ANSWER, connected).await, Ok(Ok(_)))
        }
    });
    let answers = together(answers.collect()).await;

    for (device, answered) in devices.iter().zip(answers) {
        let name = displayable(&device.name);
        let announced = found.contains_key(&device.key_hash);
        match (answered, announced) {
            (true, false) if searching => report.note(
                &format!("{name} answers, but was not found by searching"),
                &["Fine over a VPN. On the same network, check UDP 5353 on both"],
            ),
            (true, _) => report.ok(&format!("{name} answers")),
            (false, true) => report.note(
                &format!("{name} was found but does not answer"),
                &[&format!("Its firewall probably blocks TCP port {port}")],
            ),
            (false, false) => report.note(
                &format!("{name} cannot be reached"),
                &["Is it on, is its service running, and are you on the same network or VPN?"],
            ),
        }
    }
    Ok(())
}

/// The addresses at which paired devices announce themselves, by key.
async fn announced(devices: &[Device]) -> std::io::Result<HashMap<[u8; 32], Vec<String>>> {
    let browser = Browser::start()?;
    let until = Instant::now() + discover::LOOK_FOR;
    let mut found: HashMap<[u8; 32], Vec<String>> = HashMap::new();
    while let Ok(Some(seen)) = timeout_at(until, browser.next()).await {
        if let Some(device) = recognise(devices, |key| seen.value(key)) {
            let addresses = found.entry(device.key_hash).or_default();
            addresses.extend(seen.addresses.iter().map(ToString::to_string));
        }
    }
    Ok(found)
}

/// What `systemctl` says, whatever its exit status, or `None` without it.
fn systemctl(args: &[&str]) -> Option<String> {
    let out = Command::new("systemctl").args(args).output().ok()?;
    let said = String::from_utf8_lossy(&out.stdout).trim().to_owned();
    Some(said)
}

fn environment_of(process: i32) -> Option<Environment> {
    let all = fs::read(format!("/proc/{process}/environ")).ok()?;
    let pairs = all.split(|&byte| byte == 0).filter_map(|entry| {
        let at = entry.iter().position(|&byte| byte == b'=')?;
        let (name, value) = (&entry[..at], &entry[at + 1..]);
        Some((
            OsString::from_vec(name.to_vec()),
            OsString::from_vec(value.to_vec()),
        ))
    });
    Some(pairs.collect())
}

/// Without the home folder, which names the user.
fn shortened(dir: &str) -> String {
    let home = std::env::var("HOME").unwrap_or_default();
    match Path::new(dir).strip_prefix(&home) {
        Ok(rest) if !home.is_empty() => Path::new("~").join(rest).display().to_string(),
        _ => dir.to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_whether_ufw_is_on() {
        assert!(ufw_enabled("# comment\nENABLED=yes\n"));
        assert!(!ufw_enabled("ENABLED=no\nLOGLEVEL=low\n"));
    }
}
