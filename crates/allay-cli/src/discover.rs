//! Using discovery from the command line.

use std::collections::BTreeMap;
use std::time::Duration;

use allay_core::{Device, recognise};
use allay_net::Browser;
use tokio::sync::mpsc;
use tokio::time::{Instant, timeout_at};

use crate::Failure;
use crate::local::Local;

/// How long to listen for announcements.
pub const LOOK_FOR: Duration = Duration::from_secs(3);

/// `ALLAY_DISCOVERY=off` keeps a device off the network's service list.
pub fn enabled() -> bool {
    std::env::var_os("ALLAY_DISCOVERY").is_none_or(|value| value != "off")
}

/// Passes on the addresses at which each wanted device announces itself, with
/// one search for all of them.
pub async fn look_for(wanted: Vec<(Device, mpsc::Sender<String>)>) {
    if !enabled() || wanted.is_empty() {
        return;
    }
    let Ok(browser) = Browser::start() else {
        return;
    };
    let until = Instant::now() + LOOK_FOR;
    let (devices, senders): (Vec<_>, Vec<_>) = wanted.into_iter().unzip();
    while let Ok(Some(found)) = timeout_at(until, browser.next()).await {
        let Some(device) = recognise(&devices, |key| found.value(key)) else {
            continue;
        };
        let known = devices.iter().zip(&senders);
        for (_, sender) in known.filter(|(other, _)| other.key_hash == device.key_hash) {
            for address in &found.addresses {
                // Closed once that device has been reached.
                let _ = sender.send(address.to_string()).await;
            }
        }
        if senders.iter().all(mpsc::Sender::is_closed) {
            return;
        }
    }
}

/// Lists paired and visible devices announcing themselves.
pub async fn nearby() -> Result<(), Failure> {
    let devices = Local::open()?.store.devices()?;
    let browser = Browser::start()?;
    let until = Instant::now() + LOOK_FOR;
    let mut seen = BTreeMap::new();

    while let Ok(Some(found)) = timeout_at(until, browser.next()).await {
        let label = match recognise(&devices, |key| found.value(key)) {
            Some(device) => format!("{} (paired)", device.name),
            None => match (found.value("name"), found.value("fp")) {
                (Some(name), Some(print)) => {
                    // Anything on the network can claim these.
                    let name: String = name.chars().filter(|c| !c.is_control()).collect();
                    let print: String = print.chars().filter(char::is_ascii_hexdigit).collect();
                    format!("{name:?} (not paired), fingerprint {print}")
                }
                _ => continue,
            },
        };
        let addresses: Vec<String> = found.addresses.iter().map(ToString::to_string).collect();
        seen.insert(found.id, format!("{label}\n    {}", addresses.join(", ")));
    }

    if seen.is_empty() {
        println!(
            "Nothing found. A device appears while `allay daemon` or `allay receive` runs on it."
        );
    }
    for entry in seen.values() {
        println!("{entry}");
    }
    Ok(())
}
