use allay_core::{scan, send};
use allay_net::{Purpose, connect};

use crate::local::Local;
use crate::progress::{Meter, count, size};
use crate::{Failure, args};

pub async fn run(options: args::Send) -> Result<(), Failure> {
    let local = Local::open()?;
    let manifest = scan(&options.paths)?;
    for skipped in manifest.skipped.iter().take(10) {
        eprintln!("skipping {}: {}", skipped.path.display(), skipped.reason);
    }
    if manifest.skipped.len() > 10 {
        eprintln!("skipping {} more", manifest.skipped.len() - 10);
    }

    let connection = connect(
        &options.address,
        &local.identity,
        Purpose::Transfer,
        options.fingerprint,
    )
    .await
    .map_err(|e| format!("cannot connect to {}: {e}", options.address))?;

    // Nothing is sent to a device we have no reason to trust.
    let to = match local.store.device(connection.peer)? {
        Some(device) => device.name,
        None if options.fingerprint.is_some() => options.address.clone(),
        None => {
            return Err(format!(
                "{} is not a paired device (fingerprint {}). Pair with `allay pair`, \
                 or pass --fingerprint to send without pairing",
                options.address, connection.peer
            )
            .into());
        }
    };
    eprintln!(
        "Offering {} ({}) to {to}, waiting for an answer...",
        count(manifest.files, "file"),
        size(manifest.bytes)
    );

    // The clock starts at the first progress report, once the offer is accepted.
    let mut meter = None;
    send(connection.stream, &local.name, &manifest, |progress| {
        meter.get_or_insert_with(Meter::new).update(progress);
    })
    .await?;

    let summary = meter.unwrap_or_else(Meter::new).finish(manifest.bytes);
    eprintln!("Sent {summary}");
    Ok(())
}
