use allay_core::{scan, send};
use allay_net::connect;

use crate::progress::{Meter, count, size};
use crate::{Failure, args};

pub async fn run(options: args::Send) -> Result<(), Failure> {
    let manifest = scan(&options.paths)?;
    for skipped in manifest.skipped.iter().take(10) {
        eprintln!("skipping {}: {}", skipped.path.display(), skipped.reason);
    }
    if manifest.skipped.len() > 10 {
        eprintln!("skipping {} more", manifest.skipped.len() - 10);
    }

    let stream = connect(&options.address, options.fingerprint)
        .await
        .map_err(|e| format!("cannot connect to {}: {e}", options.address))?;
    eprintln!(
        "Offering {} ({}), waiting for the receiver...",
        count(manifest.files, "file"),
        size(manifest.bytes)
    );

    let uname = rustix::system::uname();
    let name = uname.nodename().to_string_lossy();
    // The clock starts at the first progress report, once the offer is accepted.
    let mut meter = None;
    send(stream, &name, &manifest, |progress| {
        meter.get_or_insert_with(Meter::new).update(progress);
    })
    .await?;

    let summary = meter.unwrap_or_else(Meter::new).finish(manifest.bytes);
    eprintln!("Sent {summary}");
    Ok(())
}
