//! What `receive` and the service share: taking connections and announcing.

use std::collections::HashMap;
use std::io::ErrorKind;
use std::net::{IpAddr, SocketAddr};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use allay_core::{Error, Offer, Request, beacon, displayable, receive_request};
use allay_net::{Advertisement, Connection, Fingerprint, Listener, Purpose};
use tokio::net::TcpStream;
use tokio::sync::{OwnedSemaphorePermit, Semaphore, mpsc};
use tokio::time::sleep;
use tokio_rustls::server::TlsStream;

use crate::format::{count, size};
use crate::local::Local;

/// How long `--visible` lets unpaired devices make offers.
pub const VISIBLE_FOR: Duration = Duration::from_secs(10 * 60);
/// How long the files of an interrupted transfer are kept.
pub const KEEP_PARTIAL: Duration = Duration::from_secs(7 * 24 * 60 * 60);
/// Connections being set up or waiting their turn.
const MAX_WAITING: usize = 8;
/// Of those being set up, how many one address may hold.
const MAX_PER_ADDRESS: u8 = 3;

/// A request waiting its turn.
pub struct Waiting {
    /// Where it came from.
    pub address: SocketAddr,
    /// The key it proved.
    pub peer: Fingerprint,
    /// What it asks for.
    pub request: Request<TlsStream<TcpStream>>,
    /// Frees a place for another connection when dropped.
    pub _place: OwnedSemaphorePermit,
}

/// What came in.
pub enum Arrival {
    /// A request to send files or text.
    Offer(Box<Waiting>),
    /// A device that wants to pair.
    Pairing(SocketAddr, Box<Connection<TlsStream<TcpStream>>>),
}

/// Counts the connections each address is setting up.
#[derive(Clone, Default)]
struct Setups(Arc<Mutex<HashMap<IpAddr, u8>>>);

struct Setup(Setups, IpAddr);

impl Setups {
    fn begin(&self, from: IpAddr) -> Option<Setup> {
        let mut counts = self.0.lock().ok()?;
        let count = counts.entry(from).or_default();
        (*count < MAX_PER_ADDRESS).then(|| {
            *count += 1;
            Setup(self.clone(), from)
        })
    }
}

impl Drop for Setup {
    fn drop(&mut self) {
        let Ok(mut counts) = self.0.0.lock() else {
            return;
        };
        if let Some(count) = counts.get_mut(&self.1) {
            *count -= 1;
            if *count == 0 {
                counts.remove(&self.1);
            }
        }
    }
}

/// Sets connections up concurrently, so that an idle one holds nobody up.
pub fn listen(listener: Listener) -> mpsc::Receiver<Arrival> {
    let (arrivals, receiver) = mpsc::channel(MAX_WAITING);
    let places = Arc::new(Semaphore::new(MAX_WAITING));
    let setups = Setups::default();
    tokio::spawn(async move {
        loop {
            let pending = match listener.accept().await {
                Ok(pending) => pending,
                Err(error) => {
                    eprintln!("cannot accept a connection: {error}");
                    sleep(Duration::from_secs(1)).await;
                    continue;
                }
            };
            let address = pending.address();
            // With no place left, the connection is dropped.
            let Some(setup) = setups.begin(address.ip()) else {
                continue;
            };
            let Ok(place) = Arc::clone(&places).try_acquire_owned() else {
                continue;
            };
            let arrivals = arrivals.clone();
            tokio::spawn(async move {
                let connection = match pending.handshake().await {
                    Ok(connection) => connection,
                    Err(error) if hung_up(&error) => return,
                    Err(error) => return eprintln!("{address}: {error}"),
                };
                if connection.purpose == Purpose::Pairing {
                    let _ = arrivals
                        .send(Arrival::Pairing(address, Box::new(connection)))
                        .await;
                    return;
                }
                match receive_request(connection.stream).await {
                    Ok(request) => {
                        drop(setup);
                        let waiting = Waiting {
                            address,
                            peer: connection.peer,
                            request,
                            _place: place,
                        };
                        let _ = arrivals.send(Arrival::Offer(Box::new(waiting))).await;
                    }
                    Err(Error::Io(error)) if hung_up(&error) => {}
                    Err(error) => eprintln!("{address}: {error}"),
                }
            });
        }
    });
    receiver
}

/// Whether the other side just left. Before asking for anything, a sender
/// trying several addresses at once does, and so does `allay doctor`.
pub(crate) fn hung_up(error: &std::io::Error) -> bool {
    matches!(
        error.kind(),
        ErrorKind::UnexpectedEof | ErrorKind::ConnectionReset
    )
}

/// What to announce on the network: the paired devices, and us if `visible`.
pub fn announcement(local: &Local, visible: bool) -> std::io::Result<Vec<(String, String)>> {
    let devices = local.store.devices()?;
    let shown = visible.then(|| (local.name.as_str(), local.identity.fingerprint()));
    beacon(&devices, shown)
}

/// Receiving works without discovery, so a failure is only reported. Whether
/// to advertise at all is for the caller to say.
pub fn advertise(local: &Local, port: u16, visible: bool) -> Option<Advertisement> {
    announcement(local, visible)
        .and_then(|properties| Advertisement::start(port, &properties))
        .inspect_err(|error| eprintln!("not discoverable: {error}"))
        .ok()
}

/// Who an unpaired device is, as far as it can be told.
pub fn stranger(claimed: &str, address: SocketAddr, peer: Fingerprint) -> String {
    let print = peer.to_string();
    format!(
        "Unpaired device calling itself {claimed:?} ({address}, {})",
        &print[..16]
    )
}

/// An offer in words.
pub fn describe(offer: &Offer) -> String {
    format!(
        "{} and {}, {}: {}",
        count(offer.files, "file"),
        count(offer.dirs, "folder"),
        size(offer.bytes),
        // Names may hold characters that reorder what is read before accepting.
        displayable(&listed(&offer.names))
    )
}

/// What the new items ended up being called.
pub fn stored_names(paths: &[PathBuf]) -> Vec<String> {
    paths
        .iter()
        .filter_map(|path| path.file_name())
        .map(|name| name.to_string_lossy().into_owned())
        .collect()
}

/// The first few names, and how many are left.
pub fn listed(names: &[String]) -> String {
    const SHOWN: usize = 5;
    let shown = names[..names.len().min(SHOWN)].join(", ");
    match names.len().saturating_sub(SHOWN) {
        0 => shown,
        more => format!("{shown} and {more} more"),
    }
}
