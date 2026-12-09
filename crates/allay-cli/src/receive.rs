use std::io::ErrorKind;
use std::net::SocketAddr;

use allay_core::{Content, Direction, IncomingText, Request, displayable, remove_stale_partials};
use allay_net::{Fingerprint, Listener, Purpose, local_addresses};
use tokio::net::TcpStream;
use tokio::time::{Instant, sleep_until};
use tokio_rustls::server::TlsStream;

use crate::control::Client;
use crate::history::{self, Peer};
use crate::local::{self, Local};
use crate::progress::Meter;
use crate::prompt::confirm;
use crate::{Failure, args, discover};
use allay_service::{
    Arrival, KEEP_PARTIAL, VISIBLE_FOR, Waiting, advertise, announcement, describe, listed, listen,
    stored_names, stranger,
};

pub async fn run(options: args::Receive) -> Result<(), Failure> {
    if !options.dir.is_dir() {
        return Err(format!("{} is not a folder", options.dir.display()).into());
    }
    let local = local::open()?;
    if let Err(error) = remove_stale_partials(&options.dir, KEEP_PARTIAL) {
        eprintln!("cannot clear old partial files: {error}");
    }
    let listener = match Listener::bind(options.port, &local.identity, &[Purpose::Transfer]).await {
        Ok(listener) => listener,
        Err(error) => {
            if error.kind() == ErrorKind::AddrInUse && Client::connect().await?.is_some() {
                return Err("the Allay service is already receiving on this port. \
                     Stop `allay daemon` to receive here instead"
                    .into());
            }
            return Err(format!("cannot listen on port {}: {error}", options.port).into());
        }
    };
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
    let advertisement = discover::enabled()
        .then(|| advertise(&local, port, visible))
        .flatten();
    let until = Instant::now() + VISIBLE_FOR;
    let mut arrivals = listen(listener);

    loop {
        let waiting = tokio::select! {
            arrival = arrivals.recv() => match arrival.ok_or("stopped listening")? {
                Arrival::Offer(waiting) => *waiting,
                // Not listened for here.
                Arrival::Pairing(..) => continue,
            },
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
            return text(incoming, local, name, peer, address, options.yes).await;
        }
    };

    let offer = incoming.offer();
    let (files, bytes) = (offer.files, offer.bytes);
    let offered = listed(&offer.names);
    let name = paired.as_ref().map(|device| device.name.as_str());
    let source = Peer::new(name, &address.to_string(), peer);
    match &paired {
        Some(device) => {
            eprintln!("{} sends {}", device.name, describe(offer));
            if let Some(theirs) = &offer.addresses {
                local.store.learn_addresses(peer, theirs)?;
            }
        }
        None => {
            eprintln!(
                "{} offers {}",
                stranger(&offer.sender, address, peer),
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
    let stored = incoming
        .accept(&options.dir, mine, resume_for, |progress| {
            meter.update(progress)
        })
        .await;
    let (names, folder, error) = match &stored {
        Ok(paths) => {
            // The files are stored, so nothing here may fail the transfer.
            let folder = std::path::absolute(&options.dir).unwrap_or_else(|_| options.dir.clone());
            let names = listed(&stored_names(paths));
            (names, Some(folder.display().to_string()), None)
        }
        Err(error) => (offered, None, Some(error.to_string())),
    };
    let content = Content::Files {
        files,
        bytes,
        names,
        folder,
    };
    history::record(local, Direction::Received, &source, content, error);
    let paths = stored?;
    eprintln!("Received {}", meter.finish(bytes));
    for path in paths {
        println!("{}", path.display());
    }
    Ok(Outcome::Done)
}

/// Shows text from a paired device, or from a guest once allowed.
async fn text(
    incoming: IncomingText<TlsStream<TcpStream>>,
    local: &Local,
    paired: Option<String>,
    peer: Fingerprint,
    address: SocketAddr,
    yes: bool,
) -> Result<Outcome, Failure> {
    let source = Peer::new(paired.as_deref(), &address.to_string(), peer);
    let from = match paired {
        Some(name) => name,
        None => {
            let from = stranger(incoming.sender(), address, peer);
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
    let text = incoming.accept().await;
    let content = Content::Text {
        bytes: text.len() as u64,
    };
    history::record(local, Direction::Received, &source, content, None);
    eprintln!("{from} says:");
    println!("{}", displayable(&text));
    Ok(Outcome::Done)
}
