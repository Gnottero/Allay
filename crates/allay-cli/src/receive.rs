use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;

use allay_core::{
    IncomingText, Offer, Request, beacon, displayable, receive_request, remove_stale_partials,
};
use allay_net::{Advertisement, Fingerprint, Listener, Purpose, local_addresses};
use tokio::net::TcpStream;
use tokio::sync::{OwnedSemaphorePermit, Semaphore, mpsc};
use tokio::time::{Instant, sleep, sleep_until};
use tokio_rustls::server::TlsStream;

use crate::local::Local;
use crate::progress::{Meter, count, size};
use crate::prompt::confirm;
use crate::{Failure, args, discover};

/// How long `--visible` lets unpaired devices make offers.
const VISIBLE_FOR: Duration = Duration::from_secs(10 * 60);
/// How long the files of an interrupted transfer are kept.
const KEEP_PARTIAL: Duration = Duration::from_secs(7 * 24 * 60 * 60);
/// Connections being set up or waiting their turn.
const MAX_WAITING: usize = 8;

/// An offer waiting its turn.
struct Waiting {
    address: SocketAddr,
    peer: Fingerprint,
    request: Request<TlsStream<TcpStream>>,
    /// Frees a place for another connection when dropped.
    _place: OwnedSemaphorePermit,
}

pub async fn run(options: args::Receive) -> Result<(), Failure> {
    if !options.dir.is_dir() {
        return Err(format!("{} is not a folder", options.dir.display()).into());
    }
    let local = Local::open()?;
    if let Err(error) = remove_stale_partials(&options.dir, KEEP_PARTIAL) {
        eprintln!("cannot clear old partial files: {error}");
    }
    let listener = Listener::bind(options.port, &local.identity, Purpose::Transfer)
        .await
        .map_err(|e| format!("cannot listen on port {}: {e}", options.port))?;
    let port = listener.port()?;

    println!("Receiving into {}", options.dir.display());
    println!("Listening on port {port}");
    println!("Fingerprint: {}", local.identity.fingerprint());
    if options.yes {
        println!("Accepting from anyone without asking");
    } else if options.visible {
        println!("Unpaired devices may send for 10 minutes, if you accept");
    } else {
        println!("Only paired devices may send");
    }

    let mut visible = options.visible || options.yes;
    let advertisement = advertise(&local, port, visible);
    let until = Instant::now() + VISIBLE_FOR;
    let mut offers = listen(listener);

    loop {
        let waiting = tokio::select! {
            waiting = offers.recv() => waiting.ok_or("stopped listening")?,
            // `--yes` has no time limit.
            _ = sleep_until(until), if visible && !options.yes => {
                visible = false;
                println!("No longer visible to unpaired devices");
                if let Some(advertisement) = &advertisement {
                    advertisement.update(&announcement(&local, false)?)?;
                }
                continue;
            }
        };
        let address = waiting.address;
        match handle(waiting, &local, &options, port, visible).await {
            // Not something to act on: keep waiting, even with `--once`.
            Ok(Outcome::Ignored(why)) => eprintln!("{address}: {why}"),
            Ok(Outcome::Done) if options.once => return Ok(()),
            Ok(Outcome::Done) => {}
            Err(error) if options.once => return Err(error),
            Err(error) => eprintln!("{address}: {error}"),
        }
    }
}

fn announcement(local: &Local, visible: bool) -> std::io::Result<Vec<(String, String)>> {
    let devices = local.store.devices()?;
    let shown = visible.then(|| (local.name.as_str(), local.identity.fingerprint()));
    beacon(&devices, shown)
}

/// Receiving works without discovery, so a failure is only reported.
fn advertise(local: &Local, port: u16, visible: bool) -> Option<Advertisement> {
    if !discover::enabled() {
        return None;
    }
    announcement(local, visible)
        .and_then(|properties| Advertisement::start(port, &properties))
        .inspect_err(|error| eprintln!("not discoverable: {error}"))
        .ok()
}

/// Sets connections up concurrently, so that an idle one holds nobody up.
fn listen(listener: Listener) -> mpsc::Receiver<Waiting> {
    let (offers, receiver) = mpsc::channel(MAX_WAITING);
    let places = Arc::new(Semaphore::new(MAX_WAITING));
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
            // With no place left, the connection is dropped.
            let Ok(place) = Arc::clone(&places).try_acquire_owned() else {
                continue;
            };
            let offers = offers.clone();
            tokio::spawn(async move {
                let address = pending.address();
                let connection = match pending.handshake().await {
                    Ok(connection) => connection,
                    Err(error) => return eprintln!("{address}: {error}"),
                };
                match receive_request(connection.stream).await {
                    Ok(request) => {
                        let waiting = Waiting {
                            address,
                            peer: connection.peer,
                            request,
                            _place: place,
                        };
                        let _ = offers.send(waiting).await;
                    }
                    Err(error) => eprintln!("{address}: {error}"),
                }
            });
        }
    });
    receiver
}

enum Outcome {
    Done,
    Ignored(Failure),
}

async fn handle(
    waiting: Waiting,
    local: &Local,
    options: &args::Receive,
    port: u16,
    visible: bool,
) -> Result<Outcome, Failure> {
    let Waiting {
        address,
        peer,
        request,
        _place,
    } = waiting;

    // Read each time, so that new pairings count at once.
    let paired = local.store.device(peer)?;
    if paired.is_none() && !visible {
        let why = "the two devices are not paired, and the receiver is not visible";
        match request {
            Request::Files(incoming) => incoming.decline(why).await?,
            Request::Text(incoming) => incoming.decline(why).await?,
        }
        return Ok(Outcome::Ignored("refused an unpaired device".into()));
    }
    let incoming = match request {
        Request::Files(incoming) => incoming,
        Request::Text(incoming) => {
            let name = paired.map(|device| device.name);
            return text(incoming, name, peer, address, options.yes).await;
        }
    };

    let offer = incoming.offer();
    let bytes = offer.bytes;
    match &paired {
        Some(device) => {
            eprintln!("{} sends {}", device.name, describe(offer));
            if let Some(theirs) = &offer.addresses {
                local.store.learn_addresses(peer, theirs)?;
            }
        }
        None => {
            let print = peer.to_string();
            eprintln!(
                "Unpaired device calling itself {:?} ({address}, {}) offers {}",
                offer.sender,
                &print[..16],
                describe(offer)
            );
            if !options.yes && !confirm("Accept?").await? {
                incoming.decline("the receiver said no").await?;
                return Err("declined".into());
            }
        }
    }

    // Only paired devices are told our addresses, and only their interrupted
    // transfers are kept.
    let (mine, resume_for) = match paired {
        Some(_) => (local_addresses(port), Some(peer)),
        None => (Vec::new(), None),
    };
    let mut meter = Meter::new();
    let paths = incoming
        .accept(&options.dir, mine, resume_for, |progress| {
            meter.update(progress)
        })
        .await?;
    eprintln!("Received {}", meter.finish(bytes));
    for path in paths {
        println!("{}", path.display());
    }
    Ok(Outcome::Done)
}

/// Shows text from a paired device, or from a guest once allowed.
async fn text(
    incoming: IncomingText<TlsStream<TcpStream>>,
    paired: Option<String>,
    peer: Fingerprint,
    address: SocketAddr,
    yes: bool,
) -> Result<Outcome, Failure> {
    let from = match paired {
        Some(name) => name,
        None => {
            let print = peer.to_string();
            let from = format!(
                "Unpaired device calling itself {:?} ({address}, {})",
                incoming.sender(),
                &print[..16]
            );
            if !yes {
                eprintln!("{from} wants to send text");
                if !confirm("Show it?").await? {
                    incoming.decline("the receiver said no").await?;
                    return Err("declined".into());
                }
            }
            from
        }
    };
    eprintln!("{from} says:");
    println!("{}", displayable(&incoming.accept().await));
    Ok(Outcome::Done)
}

fn describe(offer: &Offer) -> String {
    format!(
        "{} and {}, {}: {}",
        count(offer.files, "file"),
        count(offer.dirs, "folder"),
        size(offer.bytes),
        listed(&offer.names)
    )
}

/// The first few names, and how many are left.
fn listed(names: &[String]) -> String {
    const SHOWN: usize = 5;
    let shown = names[..names.len().min(SHOWN)].join(", ");
    match names.len().saturating_sub(SHOWN) {
        0 => shown,
        more => format!("{shown} and {more} more"),
    }
}
