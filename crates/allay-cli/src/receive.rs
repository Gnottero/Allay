use std::time::{Duration, Instant};

use allay_core::{Offer, receive_offer};
use allay_net::{Listener, Pending, Purpose};

use crate::local::Local;
use crate::progress::{Meter, count, size};
use crate::prompt::confirm;
use crate::{Failure, args};

/// How long `--visible` lets unpaired devices make offers.
const VISIBLE_FOR: Duration = Duration::from_secs(10 * 60);

pub async fn run(options: args::Receive) -> Result<(), Failure> {
    if !options.dir.is_dir() {
        return Err(format!("{} is not a folder", options.dir.display()).into());
    }
    let local = Local::open()?;
    let listener = Listener::bind(options.port, &local.identity, Purpose::Transfer)
        .await
        .map_err(|e| format!("cannot listen on port {}: {e}", options.port))?;

    println!("Receiving into {}", options.dir.display());
    println!("Listening on port {}", listener.port()?);
    println!("Fingerprint: {}", local.identity.fingerprint());
    if options.yes {
        println!("Accepting from anyone without asking");
    } else if options.visible {
        println!("Unpaired devices may send for 10 minutes, if you accept");
    } else {
        println!("Only paired devices may send");
    }

    let started = Instant::now();
    loop {
        let pending = listener.accept().await?;
        let address = pending.address();
        let guests = options.yes || (options.visible && started.elapsed() < VISIBLE_FOR);
        match handle(pending, &local, &options, guests).await {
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
    pending: Pending,
    local: &Local,
    options: &args::Receive,
    guests: bool,
) -> Result<Outcome, Failure> {
    let address = pending.address();
    let connection = match pending.handshake().await {
        Ok(connection) => connection,
        Err(error) => return Ok(Outcome::Ignored(error.into())),
    };
    let incoming = match receive_offer(connection.stream).await {
        Ok(incoming) => incoming,
        Err(error) => return Ok(Outcome::Ignored(error.into())),
    };

    // Read each time, so that new pairings count at once.
    let paired = local.store.device(connection.peer)?;
    if paired.is_none() && !guests {
        incoming
            .decline("the two devices are not paired, and the receiver is not visible")
            .await?;
        return Ok(Outcome::Ignored("refused an unpaired device".into()));
    }

    let offer = incoming.offer();
    let bytes = offer.bytes;
    match &paired {
        Some(device) => eprintln!("{} sends {}", device.name, describe(offer)),
        None => {
            let print = connection.peer.to_string();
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

    let mut meter = Meter::new();
    let paths = incoming
        .accept(&options.dir, |progress| meter.update(progress))
        .await?;
    eprintln!("Received {}", meter.finish(bytes));
    for path in paths {
        println!("{}", path.display());
    }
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
