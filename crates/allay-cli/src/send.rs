use std::path::PathBuf;
use std::sync::Arc;

use allay_core::{Device, Error, scan, send, send_text};
use allay_net::{Connection, DEFAULT_PORT, Purpose, connect, connect_first, local_addresses};
use tokio::net::TcpStream;
use tokio::sync::mpsc;
use tokio_rustls::client::TlsStream;

use crate::args::Content;
use crate::local::Local;
use crate::progress::{Meter, count, size};
use crate::{Failure, args, discover};

pub async fn run(options: args::Send) -> Result<(), Failure> {
    let local = Local::open()?;
    match &options.content {
        Content::Files(paths) => files(&local, &options, paths).await,
        Content::Text(text) => message(&local, &options, text).await,
    }
}

async fn message(local: &Local, options: &args::Send, text: &str) -> Result<(), Failure> {
    let target = reach(local, options).await?;
    send_text(target.connection.stream, &local.name, text).await?;
    if let Some(device) = target.paired {
        local
            .store
            .learn_addresses(device.fingerprint(), &[target.address])?;
    }
    eprintln!("Sent to {}", target.label);
    Ok(())
}

async fn files(local: &Local, options: &args::Send, paths: &[PathBuf]) -> Result<(), Failure> {
    let manifest = scan(paths)?;
    for skipped in manifest.skipped.iter().take(10) {
        eprintln!("skipping {}: {}", skipped.path.display(), skipped.reason);
    }
    if manifest.skipped.len() > 10 {
        eprintln!("skipping {} more", manifest.skipped.len() - 10);
    }

    let target = reach(local, options).await?;
    eprintln!(
        "Offering {} ({}) to {}, waiting for an answer...",
        count(manifest.files, "file"),
        size(manifest.bytes),
        target.label
    );

    // Only paired devices are told where to find us.
    let mine = match target.paired {
        Some(_) => local_addresses(DEFAULT_PORT),
        None => Vec::new(),
    };
    // The clock starts at the first progress report, once the offer is accepted.
    let mut meter = None;
    let sent = send(
        target.connection.stream,
        &local.name,
        &manifest,
        mine,
        |progress| meter.get_or_insert_with(Meter::new).update(progress),
    )
    .await;
    let theirs = match sent {
        Ok(theirs) => theirs,
        // A paired receiver keeps what arrived over a broken connection.
        Err(error @ (Error::Io(_) | Error::Timeout)) if target.paired.is_some() => {
            return Err(format!("{error}. Run the same command again to continue").into());
        }
        Err(error) => return Err(error.into()),
    };

    if let Some(device) = target.paired {
        // The address that just worked goes first.
        let fresh = [vec![target.address], theirs].concat();
        local.store.learn_addresses(device.fingerprint(), &fresh)?;
    }
    let summary = meter.unwrap_or_else(Meter::new).finish(manifest.bytes);
    eprintln!("Sent {summary}");
    Ok(())
}

/// A connection to a receiver we are willing to send to.
struct Target {
    connection: Connection<TlsStream<TcpStream>>,
    address: String,
    /// What to call it.
    label: String,
    paired: Option<Device>,
}

/// Connects to a paired device by name, or else to an address.
async fn reach(local: &Local, options: &args::Send) -> Result<Target, Failure> {
    let to = &options.to;
    let named = local.store.devices()?.into_iter().find(|d| &d.name == to);
    if let (Some(device), None) = (named, options.fingerprint) {
        return reach_device(local, device).await;
    }

    let connection = connect(to, &local.identity, Purpose::Transfer, options.fingerprint)
        .await
        .map_err(|e| format!("cannot connect to {to}: {e}"))?;
    // Nothing is sent to a device we have no reason to trust.
    let paired = local.store.device(connection.peer)?;
    if paired.is_none() && options.fingerprint.is_none() {
        return Err(format!(
            "{to} is not a paired device (fingerprint {}). Pair with `allay pair`, \
             or pass --fingerprint to send without pairing",
            connection.peer
        )
        .into());
    }
    let label = paired
        .as_ref()
        .map_or_else(|| to.clone(), |d| d.name.clone());
    Ok(Target {
        connection,
        address: to.clone(),
        label,
        paired,
    })
}

/// Tries every address the device may be at, accepting only its key.
async fn reach_device(local: &Local, device: Device) -> Result<Target, Failure> {
    let (sender, candidates) = mpsc::channel(64);
    // The name may itself resolve, as VPN host names do.
    let known = device.candidates().into_iter().chain([device.name.clone()]);
    for address in known {
        let _ = sender.try_send(address);
    }
    let search = tokio::spawn(discover::look_for(device.clone(), sender));
    let identity = Arc::clone(&local.identity);
    let connected = connect_first(candidates, identity, device.fingerprint()).await;
    search.abort();

    let (connection, address) = connected.map_err(|e| {
        format!(
            "cannot reach {}: {e}. Is `allay receive` running there?",
            device.name
        )
    })?;
    let label = device.name.clone();
    Ok(Target {
        connection,
        address,
        label,
        paired: Some(device),
    })
}
