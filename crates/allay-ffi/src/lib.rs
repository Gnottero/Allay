//! What the Android app can call. Kept small: the app asks the core for what it
//! needs and the core never calls back into platform code from here.

use std::collections::HashMap;
use std::path::Path;
use std::sync::{Arc, Mutex};

use allay_core::{displayable, recognise};
use allay_service::{Local, Started, history_line};
use tokio::runtime::Runtime;

uniffi::setup_scaffolding!();

mod receiver;
pub use receiver::{Progress, Receiver, Screen, Status};
mod sender;
pub use sender::{PhoneSend, Report, SendScreen, Shared};

/// What went wrong, in words fit for the user.
#[derive(Debug, uniffi::Error, PartialEq, Eq)]
pub enum AllayError {
    /// The state could not be opened or the key could not be made.
    Failed {
        /// Why. Not called `message`: that clashes with Kotlin's `Throwable`.
        reason: String,
    },
}

impl std::fmt::Display for AllayError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let Self::Failed { reason } = self;
        f.write_str(reason)
    }
}

fn failed(error: impl std::fmt::Display) -> AllayError {
    AllayError::Failed {
        reason: error.to_string(),
    }
}

fn open(dir: &str, name: String) -> Result<Local, AllayError> {
    Local::open(Path::new(dir), name).map_err(failed)
}

/// The version of the Rust core.
#[uniffi::export]
pub fn core_version() -> String {
    env!("CARGO_PKG_VERSION").to_owned()
}

/// Opens this device's state in `dir`, making its key on the first call, and
/// returns the fingerprint other devices will see.
///
/// It runs the storage and the crypto of the core, so it is the first proof that
/// they work on the phone.
#[uniffi::export]
pub fn device_fingerprint(dir: String, name: String) -> Result<String, AllayError> {
    Ok(open(&dir, name)?.identity.fingerprint().to_string())
}

/// A paired device, as the settings screen shows it.
#[derive(uniffi::Record, Debug, PartialEq, Eq)]
pub struct PairedDevice {
    /// Its name here, safe to show.
    pub name: String,
    /// Its key's fingerprint, which picks it out for renaming and removing.
    pub fingerprint: String,
}

/// Every paired device, in the order they were paired.
#[uniffi::export]
pub fn devices(dir: String) -> Result<Vec<PairedDevice>, AllayError> {
    let devices = open(&dir, String::new())?.store.devices().map_err(failed)?;
    Ok(devices
        .into_iter()
        .map(|device| PairedDevice {
            name: displayable(&device.name),
            fingerprint: device.fingerprint().to_string(),
        })
        .collect())
}

/// The name a paired device is stored under, found by its key: a name shown on
/// screen could have been chosen to look like another.
fn stored_name(local: &Local, fingerprint: &str) -> Result<String, AllayError> {
    let devices = local.store.devices().map_err(failed)?;
    let device = devices
        .into_iter()
        .find(|d| d.fingerprint().to_string() == fingerprint);
    Ok(device
        .ok_or_else(|| failed("that device is no longer paired"))?
        .name)
}

/// Gives the device with this fingerprint another name and returns the one it
/// got, which can differ: names are cleaned and kept unique.
#[uniffi::export]
pub fn rename_device(dir: String, fingerprint: String, name: String) -> Result<String, AllayError> {
    let local = open(&dir, String::new())?;
    let old = stored_name(&local, &fingerprint)?;
    let renamed = local.store.rename(&old, &name).map_err(failed)?;
    Ok(displayable(&renamed.ok_or_else(|| {
        failed("that device is no longer paired")
    })?))
}

/// Stops trusting the device with this fingerprint.
#[uniffi::export]
pub fn forget_device(dir: String, fingerprint: String) -> Result<(), AllayError> {
    let local = open(&dir, String::new())?;
    let name = stored_name(&local, &fingerprint)?;
    match local.store.forget(&name).map_err(failed)? {
        true => Ok(()),
        false => Err(failed("that device is no longer paired")),
    }
}

/// A device announcing itself on the network, as the phone sees it.
#[derive(uniffi::Record, Debug, PartialEq, Eq)]
pub struct Seen {
    /// Its name: the stored one if paired, else the one it claims, safe to show.
    pub name: String,
    /// Its fingerprint: the stored one if paired, else the one it claims.
    pub fingerprint: String,
    /// Whether it is paired. Only then is the announcement proof of who it is;
    /// anything on the network can claim a name and a fingerprint.
    pub paired: bool,
}

/// Who made the `_allay._tcp` announcement with these TXT entries, or `None`
/// if it is neither paired nor visible, or is this phone.
#[uniffi::export]
pub fn seen(dir: String, entries: HashMap<String, String>) -> Result<Option<Seen>, AllayError> {
    let local = open(&dir, String::new())?;
    let devices = local.store.devices().map_err(failed)?;
    if let Some(device) = recognise(&devices, |key| entries.get(key).cloned()) {
        return Ok(Some(Seen {
            name: displayable(&device.name),
            fingerprint: device.fingerprint().to_string(),
            paired: true,
        }));
    }
    let (Some(name), Some(print)) = (entries.get("name"), entries.get("fp")) else {
        return Ok(None);
    };
    let fingerprint: String = print
        .chars()
        .filter(char::is_ascii_hexdigit)
        .take(64)
        .collect();
    if fingerprint == local.identity.fingerprint().to_string() {
        return Ok(None);
    }
    let name = displayable(name)
        .chars()
        .filter(|c| !c.is_control())
        .take(64)
        .collect();
    Ok(Some(Seen {
        name,
        fingerprint,
        paired: false,
    }))
}

/// One thing sent or received.
#[derive(uniffi::Record, Debug, PartialEq, Eq)]
pub struct HistoryEntry {
    /// Seconds since 1970.
    pub time: u64,
    /// What happened, in words, safe to show.
    pub line: String,
}

/// What was sent and received, the newest first.
#[uniffi::export]
pub fn history(dir: String) -> Result<Vec<HistoryEntry>, AllayError> {
    let entries = open(&dir, String::new())?.store.history().map_err(failed)?;
    Ok(entries
        .iter()
        .rev()
        .map(|entry| HistoryEntry {
            time: entry.time,
            line: history_line(entry),
        })
        .collect())
}

/// Pairing with a computer that waits for it (`allay pair` there).
///
/// Every call blocks: call them away from the main thread. Dropping the
/// object hangs up.
#[derive(uniffi::Object)]
pub struct PhonePairing {
    // The connection belongs to this runtime, so every step runs on it.
    runtime: Runtime,
    local: Local,
    started: Mutex<Option<Started>>,
}

#[uniffi::export]
impl PhonePairing {
    /// Connects to `address` (`host` or `host:port`) and works out the code.
    /// `name` is what the other device will call this one.
    #[uniffi::constructor]
    pub fn connect(dir: String, name: String, address: String) -> Result<Arc<Self>, AllayError> {
        let local = open(&dir, name)?;
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .map_err(failed)?;
        let started = runtime
            .block_on(allay_service::start(&local, address.trim()))
            .map_err(failed)?;
        Ok(Arc::new(Self {
            runtime,
            local,
            started: Mutex::new(Some(started)),
        }))
    }

    /// The six digits both devices show, as "123 456".
    pub fn code(&self) -> String {
        let started = self.started.lock().unwrap();
        started
            .as_ref()
            .map(|s| s.pairing.code())
            .unwrap_or_default()
    }

    /// Says whether the codes matched. If both sides say yes, the device is
    /// remembered and its name here returned.
    pub fn finish(&self, accepted: bool) -> Result<String, AllayError> {
        let started = self.started.lock().unwrap().take();
        let started = started.ok_or_else(|| failed("this pairing is already over"))?;
        let name = self
            .runtime
            .block_on(started.finish(&self.local, accepted))
            .map_err(failed)?;
        Ok(displayable(&name))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use allay_core::beacon;

    #[test]
    fn the_fingerprint_is_made_once_and_kept() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().to_str().unwrap().to_owned();
        let first = device_fingerprint(path.clone(), "phone".into()).unwrap();
        assert_eq!(first.len(), 64);
        assert_eq!(device_fingerprint(path, "phone".into()), Ok(first));
    }

    #[test]
    fn a_folder_that_cannot_be_used_is_an_error() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("file");
        std::fs::write(&file, "").unwrap();
        let path = file.to_str().unwrap().to_owned();
        assert!(device_fingerprint(path, "phone".into()).is_err());
    }

    #[test]
    fn devices_can_be_renamed_and_forgotten() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().to_str().unwrap().to_owned();
        let store = open(&path, String::new()).unwrap().store;
        for (name, key) in [("laptop", 1), ("desk", 2)] {
            store
                .remember(allay_core::Device {
                    name: name.into(),
                    key_hash: [key; 32],
                    their_key: [0; 32],
                    our_key: [0; 32],
                    addresses: None,
                    manual: None,
                })
                .unwrap();
        }
        let names = || -> Vec<String> {
            devices(path.clone())
                .unwrap()
                .into_iter()
                .map(|d| d.name)
                .collect()
        };
        assert_eq!(names(), ["laptop", "desk"]);
        let laptop = "01".repeat(32);
        let desk = "02".repeat(32);
        assert_eq!(devices(path.clone()).unwrap()[0].fingerprint, laptop);
        assert_eq!(
            rename_device(path.clone(), laptop, "desk".into()).unwrap(),
            "desk-2"
        );
        assert!(rename_device(path.clone(), "03".repeat(32), "x".into()).is_err());
        forget_device(path.clone(), desk.clone()).unwrap();
        assert!(forget_device(path.clone(), desk).is_err());
        assert_eq!(names(), ["desk-2"]);
    }

    #[test]
    fn tells_paired_and_visible_devices_from_others() {
        let (phone, computer) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        let phone = phone.path().to_str().unwrap().to_owned();
        let pc = open(computer.path().to_str().unwrap(), String::new()).unwrap();
        let laptop = allay_core::Device {
            name: "laptop".into(),
            key_hash: [1; 32],
            their_key: [7; 32],
            our_key: [8; 32],
            addresses: None,
            manual: None,
        };
        open(&phone, String::new())
            .unwrap()
            .store
            .remember(laptop)
            .unwrap();
        // The laptop's view of the same pairing: its key for us is our key for it.
        let phone_there = allay_core::Device {
            name: "phone".into(),
            key_hash: [2; 32],
            their_key: [8; 32],
            our_key: [7; 32],
            addresses: None,
            manual: None,
        };
        let entries = |visible: bool| -> HashMap<String, String> {
            let print = pc.identity.fingerprint();
            let shown = visible.then_some(("desk\u{202e}", print));
            beacon(std::slice::from_ref(&phone_there), shown)
                .unwrap()
                .into_iter()
                .collect()
        };
        let paired = seen(phone.clone(), entries(false)).unwrap().unwrap();
        assert_eq!((paired.name.as_str(), paired.paired), ("laptop", true));
        assert_eq!(paired.fingerprint, "01".repeat(32));

        // Not paired with us: only a visible device shows, under the name it claims.
        let stranger = |visible: bool| {
            let mut entries: HashMap<String, String> = entries(visible);
            entries.insert("t0".into(), "0".repeat(16));
            seen(phone.clone(), entries).unwrap()
        };
        assert_eq!(stranger(false), None);
        let visible = stranger(true).unwrap();
        assert_eq!((visible.name.as_str(), visible.paired), ("desk", false));
        assert_eq!(visible.fingerprint, pc.identity.fingerprint().to_string());

        // The phone's own announcement, while it is visible.
        let me = open(&phone, String::new()).unwrap().identity.fingerprint();
        let mine = beacon(&[], Some(("phone", me)))
            .unwrap()
            .into_iter()
            .collect();
        assert_eq!(seen(phone.clone(), mine), Ok(None));
    }

    #[test]
    fn history_comes_newest_first() {
        use allay_core::{Content, Direction, Entry};
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().to_str().unwrap().to_owned();
        assert!(history(path.clone()).unwrap().is_empty());
        let store = open(&path, String::new()).unwrap().store;
        let mut old = Entry::now(
            Direction::Sent,
            "desk".into(),
            true,
            Content::Text { bytes: 5 },
        );
        old.time = 1;
        store.record(&old).unwrap();
        let new = Entry::now(
            Direction::Received,
            "laptop".into(),
            true,
            Content::Text { bytes: 2 },
        );
        store.record(&new).unwrap();
        let shown = history(path).unwrap();
        assert_eq!(shown.len(), 2);
        assert_eq!(shown[1].time, 1);
        assert!(
            shown[0].line.starts_with("received from laptop"),
            "{}",
            shown[0].line
        );
    }

    #[test]
    fn pairs_with_a_device_that_waits() {
        use allay_core::{Session, pair_as_responder};
        use allay_net::{Listener, Purpose};

        let computer = tempfile::tempdir().unwrap();
        let phone = tempfile::tempdir().unwrap();
        let phone_path = phone.path().to_str().unwrap().to_owned();
        let local = open(computer.path().to_str().unwrap(), "desk".into()).unwrap();
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let listener = runtime
            .block_on(Listener::bind(0, &local.identity, &[Purpose::Pairing]))
            .unwrap();
        let address = format!("127.0.0.1:{}", listener.port().unwrap());
        let (codes, code) = std::sync::mpsc::channel();
        let waiting = std::thread::spawn(move || {
            runtime
                .block_on(async {
                    let connection = listener.accept().await.unwrap().handshake().await.unwrap();
                    let session = Session {
                        initiator: connection.peer,
                        responder: local.identity.fingerprint(),
                        binding: connection.binding,
                    };
                    let pairing = pair_as_responder(connection.stream, session).await.unwrap();
                    codes.send(pairing.code()).unwrap();
                    allay_service::finish(&local, pairing, true, connection.peer.0, None).await
                })
                .unwrap()
        });

        let pairing = PhonePairing::connect(phone_path.clone(), "phone".into(), address).unwrap();
        assert_eq!(pairing.code(), code.recv().unwrap());
        assert_eq!(pairing.finish(true).unwrap(), "desk");
        assert!(pairing.finish(true).is_err());
        assert_eq!(waiting.join().unwrap(), "phone");
        assert_eq!(devices(phone_path).unwrap()[0].name, "desk");
    }
}
