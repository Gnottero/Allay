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
const LOOK_FOR: Duration = Duration::from_secs(3);

/// `ALLAY_DISCOVERY=off` keeps a device off the network's service list.
pub fn enabled() -> bool {
    std::env::var_os("ALLAY_DISCOVERY").is_none_or(|value| value != "off")
}

/// Passes on the addresses at which `device` announces itself.
pub async fn look_for(device: Device, addresses: mpsc::Sender<String>) {
    if !enabled() {
        return;
    }
    let Ok(browser) = Browser::start() else {
        return;
    };
    let until = Instant::now() + LOOK_FOR;
    let devices = [device];
    while let Ok(Some(found)) = timeout_at(until, browser.next()).await {
        if recognise(&devices, |key| found.value(key)).is_none() {
            continue;
        }
        for address in &found.addresses {
            if addresses.send(address.to_string()).await.is_err() {
                return;
            }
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
