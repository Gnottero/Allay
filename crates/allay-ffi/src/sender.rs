//! Sending from the phone: what the share sheet hands over, to one or more
//! paired devices at the same time.

use std::collections::HashMap;
use std::convert::Infallible;
use std::future::pending;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use allay_core::{displayable, recognise, scan_named};
use allay_service::{Load, Platform, Wanted, deliver};
use tokio::sync::{mpsc, watch};
use tokio::time::{Instant, sleep, timeout_at};

use crate::{AllayError, failed, open, stored_name};

/// How long announcements are waited for. Saved addresses are tried meanwhile;
/// this only bounds how long a device that is nowhere takes to fail.
const LOOK_FOR: Duration = Duration::from_secs(10);

/// The least time between two progress reports.
const EVERY: Duration = Duration::from_millis(500);

/// The app's side of a send: its notification.
#[uniffi::export(callback_interface)]
pub trait SendScreen: Send {
    /// How far the send to `to` has got, at most twice a second.
    fn progress(&self, to: String, bytes: u64, total: u64);
}

/// A shared item: where the core reads it, and the name it is sent under.
#[derive(uniffi::Record, Debug)]
pub struct Shared {
    /// Usually `/proc/self/fd/N`, for a content URI the app has opened.
    pub path: String,
    /// What the receiver will call it.
    pub name: String,
}

/// What became of a send, one line for each receiver, safe to show.
#[derive(uniffi::Record, Debug, PartialEq, Eq)]
pub struct Report {
    /// What went where.
    pub sent: Vec<String>,
    /// What did not, and why.
    pub failed: Vec<String>,
}

/// An announcement the phone found: its TXT entries and its addresses.
type Found = (HashMap<String, String>, Vec<String>);

/// One send. The app looks for `_allay._tcp` while it runs and passes each
/// announcement to [`PhoneSend::found`].
#[derive(uniffi::Object)]
pub struct PhoneSend {
    found: mpsc::UnboundedSender<Found>,
    heard: Mutex<Option<mpsc::UnboundedReceiver<Found>>>,
}

#[uniffi::export]
impl PhoneSend {
    /// A send that has not started.
    #[uniffi::constructor]
    pub fn new() -> Arc<Self> {
        let (found, heard) = mpsc::unbounded_channel();
        Arc::new(Self {
            found,
            heard: Mutex::new(Some(heard)),
        })
    }

    /// Passes on an announcement, with its addresses as `host:port`. Anything on
    /// the network can make one: only those of the chosen devices are used.
    pub fn found(&self, entries: HashMap<String, String>, addresses: Vec<String>) {
        // Gone once the send is over.
        let _ = self.found.send((entries, addresses));
    }

    /// Sends `files`, or else `text`, to the paired devices with these
    /// fingerprints, all at the same time, keeping state in `dir`. `name` is
    /// what they will call this phone. Blocks until every send is over: call it
    /// away from the main thread, and only once.
    pub fn send(
        &self,
        dir: String,
        name: String,
        to: Vec<String>,
        files: Vec<Shared>,
        text: Option<String>,
        screen: Box<dyn SendScreen>,
    ) -> Result<Report, AllayError> {
        let heard = self.heard.lock().unwrap().take();
        let heard = heard.ok_or_else(|| failed("this send has already run"))?;
        let local = open(&dir, name)?;
        // By key: a name could have been chosen to look like another.
        let names = to
            .iter()
            .map(|print| stored_name(&local, print))
            .collect::<Result<Vec<_>, _>>()?;
        let load = match &text {
            Some(text) => Load::Text(text),
            None => {
                let named: Vec<_> = files
                    .into_iter()
                    .map(|item| (PathBuf::from(item.path), item.name))
                    .collect();
                Load::Files(scan_named(&named).map_err(failed)?)
            }
        };
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .map_err(failed)?;
        let phone = Phone {
            heard: Mutex::new(Some(heard)),
            screen,
        };
        let outcome = runtime
            .block_on(deliver(&local, &phone, &names, None, &load))
            .map_err(failed)?;
        let shown = |lines: Vec<String>| lines.iter().map(|line| displayable(line)).collect();
        Ok(Report {
            sent: shown(outcome.sent),
            failed: shown(outcome.failed),
        })
    }
}

struct Phone {
    heard: Mutex<Option<mpsc::UnboundedReceiver<Found>>>,
    screen: Box<dyn SendScreen>,
}

impl Platform for Phone {
    fn look_for(&self, wanted: Vec<Wanted>) -> impl Future<Output = ()> + Send + 'static {
        let heard = self.heard.lock().unwrap().take();
        async move {
            if let Some(heard) = heard {
                let _ = timeout_at(Instant::now() + LOOK_FOR, look(wanted, heard)).await;
            }
        }
    }

    fn progress(
        &self,
        to: &str,
        mut latest: watch::Receiver<(u64, u64)>,
    ) -> impl Future<Output = Infallible> {
        let to = displayable(to);
        async move {
            loop {
                let (bytes, total) = *latest.borrow_and_update();
                self.screen.progress(to.clone(), bytes, total);
                sleep(EVERY).await;
                if latest.changed().await.is_err() {
                    return pending().await;
                }
            }
        }
    }
}

/// Hands the addresses of each wanted device's announcements to its send, until
/// every send has its connection.
async fn look(wanted: Vec<Wanted>, mut heard: mpsc::UnboundedReceiver<Found>) {
    let (devices, senders): (Vec<_>, Vec<_>) = wanted.into_iter().unzip();
    while let Some((entries, addresses)) = heard.recv().await {
        let Some(device) = recognise(&devices, |key| entries.get(key).cloned()) else {
            continue;
        };
        let known = devices.iter().zip(&senders);
        for (_, sender) in known.filter(|(other, _)| other.key_hash == device.key_hash) {
            for address in &addresses {
                // Closed once that device has been reached.
                let _ = sender.send(address.clone()).await;
            }
        }
        if senders.iter().all(mpsc::Sender::is_closed) {
            return;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Receiver, Screen, Status};
    use allay_core::{Device, beacon};
    use std::sync::mpsc as sync;

    /// A receiving phone's screen: passes on what it announces and the text it gets.
    struct Listening(
        Mutex<sync::Sender<String>>,
        Mutex<sync::Sender<HashMap<String, String>>>,
    );

    impl Screen for Listening {
        fn ask(&self, _: u32, _: String, _: u64) {}
        fn withdraw(&self, _: u32) {}
        fn text(&self, _: u32, body: String, _: Option<String>) {
            let _ = self.0.lock().unwrap().send(body);
        }
        fn forget(&self, _: u32) {}
        fn tell(&self, _: String, _: String) {}
        fn show(&self, _: Status) {}
        fn copy(&self, _: String) {}
        fn pair_waiting(&self, _: Vec<String>) {}
        fn pair_code(&self, _: String) {}
        fn pair_ended(&self, _: Option<String>, _: Option<String>) {}
        fn stopped(&self, _: String) {}
        fn announce(&self, entries: HashMap<String, String>) {
            let _ = self.1.lock().unwrap().send(entries);
        }
    }

    struct Quiet;

    impl SendScreen for Quiet {
        fn progress(&self, _: String, _: u64, _: u64) {}
    }

    #[test]
    fn sends_to_a_device_found_on_the_network() {
        use std::os::fd::AsRawFd;
        let (sender, receiver, downloads, source) = (
            tempfile::tempdir().unwrap(),
            tempfile::tempdir().unwrap(),
            tempfile::tempdir().unwrap(),
            tempfile::tempdir().unwrap(),
        );
        let path = |dir: &tempfile::TempDir| dir.path().to_str().unwrap().to_owned();
        let (a, b) = (
            open(&path(&sender), "a".into()).unwrap(),
            open(&path(&receiver), "b".into()).unwrap(),
        );
        // Paired by hand, with no saved address: only the announcement says where b is.
        let paired = |name: &str, print: allay_net::Fingerprint, their_key, our_key| Device {
            name: name.into(),
            key_hash: print.0,
            their_key,
            our_key,
            addresses: None,
            manual: None,
        };
        a.store
            .remember(paired("desk", b.identity.fingerprint(), [5; 32], [6; 32]))
            .unwrap();
        b.store
            .remember(paired("phone", a.identity.fingerprint(), [6; 32], [5; 32]))
            .unwrap();

        let port = std::net::TcpListener::bind("127.0.0.1:0")
            .unwrap()
            .local_addr()
            .unwrap()
            .port();
        let (texts, text) = sync::channel();
        let (announcements, announced) = sync::channel();
        let screen = Box::new(Listening(Mutex::new(texts), Mutex::new(announcements)));
        let listening =
            Receiver::start(path(&receiver), "b".into(), path(&downloads), port, screen).unwrap();
        let entries = announced.recv().unwrap();
        let address = vec![format!("127.0.0.1:{port}")];
        let to = vec![b.identity.fingerprint().to_string()];

        // A file as the app hands it over: its descriptor, and its real name.
        let file = source.path().join("41");
        std::fs::write(&file, "photo").unwrap();
        let opened = std::fs::File::open(&file).unwrap();
        let shared = Shared {
            path: format!("/proc/self/fd/{}", opened.as_raw_fd()),
            name: "beach.jpg".into(),
        };
        let sending = PhoneSend::new();
        sending.found(entries.clone(), address.clone());
        let report = sending
            .send(
                path(&sender),
                "a".into(),
                to.clone(),
                vec![shared],
                None,
                Box::new(Quiet),
            )
            .unwrap();
        assert!(report.failed.is_empty(), "{report:?}");
        assert_eq!(report.sent.len(), 1);
        assert_eq!(
            std::fs::read(downloads.path().join("beach.jpg")).unwrap(),
            b"photo"
        );

        let sending = PhoneSend::new();
        sending.found(entries, address);
        let report = sending
            .send(
                path(&sender),
                "a".into(),
                to,
                Vec::new(),
                Some("hello".into()),
                Box::new(Quiet),
            )
            .unwrap();
        assert!(report.failed.is_empty(), "{report:?}");
        assert_eq!(text.recv().unwrap(), "From phone:\nhello");
        listening.stop();
    }

    fn device(name: &str, key: u8) -> Device {
        Device {
            name: name.into(),
            key_hash: [key; 32],
            their_key: [key; 32],
            our_key: [key + 1; 32],
            addresses: None,
            manual: None,
        }
    }

    #[test]
    fn passes_on_only_the_wanted_devices_addresses() {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .build()
            .unwrap();
        runtime.block_on(async {
            let (laptop, desk) = (device("laptop", 1), device("desk", 3));
            let (sender, mut addresses) = mpsc::channel(8);
            let (found, heard) = mpsc::unbounded_channel();
            // How each announces itself: its keys for us are ours for it, swapped.
            let from = |device: &Device| -> HashMap<String, String> {
                let theirs = Device {
                    their_key: device.our_key,
                    our_key: device.their_key,
                    ..device.clone()
                };
                beacon(&[theirs], None).unwrap().into_iter().collect()
            };
            let (from_laptop, from_desk) = (from(&laptop), from(&desk));
            found
                .send((from_desk, vec!["10.0.0.3:47657".into()]))
                .unwrap();
            found
                .send((from_laptop, vec!["10.0.0.1:47657".into()]))
                .unwrap();
            drop(found);
            look(vec![(laptop, sender)], heard).await;
            assert_eq!(addresses.recv().await.unwrap(), "10.0.0.1:47657");
            assert!(addresses.recv().await.is_none());
        });
    }
}
