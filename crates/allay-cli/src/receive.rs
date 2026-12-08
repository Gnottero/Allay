use std::io::{BufRead, Write};

use allay_core::{Offer, receive_offer};
use allay_net::{DEFAULT_PORT, Identity, Listener, Pending};

use crate::progress::{Meter, count, size};
use crate::{Failure, args};

pub async fn run(options: args::Receive) -> Result<(), Failure> {
    if !options.dir.is_dir() {
        return Err(format!("{} is not a folder", options.dir.display()).into());
    }
    let identity = Identity::generate()?;
    let listener = Listener::bind(options.port, &identity)
        .await
        .map_err(|e| format!("cannot listen on port {}: {e}", options.port))?;
    let port = listener.port()?;
    let suffix = if port == DEFAULT_PORT {
        String::new()
    } else {
        format!(":{port}")
    };

    println!("Receiving into {}", options.dir.display());
    println!("Listening on port {port}");
    println!("Fingerprint: {}", identity.fingerprint());
    println!("On the sending computer, run:");
    println!(
        "  allay send --fingerprint {} <this computer's address>{suffix} <files>",
        identity.fingerprint()
    );

    loop {
        let pending = listener.accept().await?;
        let peer = pending.peer();
        match handle(pending, &options).await {
            // Not an offer: keep waiting, even with `--once`.
            Ok(Outcome::Ignored(error)) => eprintln!("{peer}: {error}"),
            Ok(Outcome::Done) if options.once => return Ok(()),
            Ok(Outcome::Done) => {}
            Err(error) if options.once => return Err(error),
            Err(error) => eprintln!("{peer}: {error}"),
        }
    }
}

enum Outcome {
    Done,
    Ignored(Failure),
}

async fn handle(pending: Pending, options: &args::Receive) -> Result<Outcome, Failure> {
    let peer = pending.peer();
    let stream = match pending.handshake().await {
        Ok(stream) => stream,
        Err(error) => return Ok(Outcome::Ignored(error.into())),
    };
    let incoming = match receive_offer(stream).await {
        Ok(incoming) => incoming,
        Err(error) => return Ok(Outcome::Ignored(error.into())),
    };

    let offer = incoming.offer();
    let bytes = offer.bytes;
    eprintln!("{} ({peer}) offers {}", offer.sender, describe(offer));

    if !options.yes && !confirm().await? {
        incoming.decline("the receiver said no").await?;
        return Err("declined".into());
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

/// Asks on the terminal. Anything but yes, including end of input, means no.
async fn confirm() -> Result<bool, Failure> {
    eprint!("Accept? [y/N] ");
    std::io::stderr().flush()?;
    let answer = tokio::task::spawn_blocking(|| {
        let mut line = String::new();
        std::io::stdin().lock().read_line(&mut line).map(|_| line)
    })
    .await??;
    Ok(matches!(answer.trim(), "y" | "Y" | "yes"))
}
