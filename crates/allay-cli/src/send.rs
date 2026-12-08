use std::path::PathBuf;
use std::pin::pin;
use std::sync::Arc;
use std::time::Duration;

use allay_core::{Content as Record, Device, Direction, Error, displayable, scan, send, send_text};
use allay_linux::{Notifications, pick};
use allay_net::{
    Connection, DEFAULT_PORT, Fingerprint, Purpose, connect, connect_first, local_addresses,
};
use tokio::net::TcpStream;
use tokio::sync::mpsc;
use tokio::time::timeout;
use tokio_rustls::client::TlsStream;

use crate::args::Content;
use crate::history::{self, Peer};
use crate::local::{Local, enabled};
use crate::progress::{Meter, count, size};
use crate::{Failure, args, discover, intake};

/// How long a send picked in a launcher may take before it is announced.
const QUICK: Duration = Duration::from_secs(2);

pub async fn run(options: args::Send) -> Result<(), Failure> {
    match &options.to {
        Some(to) => {
            let local = Local::open()?;
            deliver(&local, to, options.fingerprint, &options.content).await?;
            Ok(())
        }
        None => picked(&options.content).await,
    }
}

/// Sends to a device chosen in a launcher. There may be no terminal to read, as
/// when started by a file manager, so the outcome is also notified.
async fn picked(content: &Content) -> Result<(), Failure> {
    let (desktop, _) = if enabled("ALLAY_NOTIFICATIONS") {
        Notifications::start()
    } else {
        Notifications::off()
    };
    let sent = choose_and_deliver(&desktop, content).await;
    if let Err(error) = &sent {
        desktop.tell("Not sent", error.to_string());
    }
    desktop.finish().await;
    sent
}

async fn choose_and_deliver(desktop: &Notifications, content: &Content) -> Result<(), Failure> {
    let local = Local::open()?;
    let devices = local.store.devices()?;
    if devices.is_empty() {
        return Err("no paired devices. Pair one with `allay pair`".into());
    }
    let mut shown: Vec<String> = Vec::new();
    for device in &devices {
        let mut name = displayable(&device.name);
        // Two names may differ only in characters that are not shown.
        if shown.contains(&name) {
            name = format!("{name} ({:.8})", device.fingerprint().to_string());
        }
        shown.push(name);
    }
    let Some(chosen) = pick(shown).await? else {
        eprintln!("Nothing sent");
        return Ok(());
    };
    let name = &devices[chosen].name;

    let mut sending = pin!(deliver(&local, name, None, content));
    let sent = match timeout(QUICK, &mut sending).await {
        Ok(sent) => sent,
        Err(_) => {
            desktop.tell("Sending", format!("To {name}"));
            sending.await
        }
    };
    desktop.tell("Sent", sent?);
    Ok(())
}

/// Sends, and says what went where.
async fn deliver(
    local: &Local,
    to: &str,
    fingerprint: Option<Fingerprint>,
    content: &Content,
) -> Result<String, Failure> {
    match content {
        Content::Files(paths) => files(local, to, fingerprint, paths).await,
        Content::Text(text) => message(local, to, fingerprint, text).await,
    }
}

async fn message(
    local: &Local,
    to: &str,
    fingerprint: Option<Fingerprint>,
    text: &str,
) -> Result<String, Failure> {
    let target = reach(local, to, fingerprint).await?;
    let peer = target.peer();
    let sent = send_text(target.connection.stream, &local.name, text).await;
    let content = Record::Text {
        bytes: text.len() as u64,
    };
    let why = sent.as_ref().err().map(ToString::to_string);
    history::record(local, Direction::Sent, &peer, content, why);
    sent?;
    if let Some(device) = target.paired {
        local
            .store
            .learn_addresses(device.fingerprint(), &[target.address])?;
    }
    eprintln!("Sent to {}", target.label);
    Ok(format!("Text to {}", target.label))
}

async fn files(
    local: &Local,
    to: &str,
    fingerprint: Option<Fingerprint>,
    paths: &[PathBuf],
) -> Result<String, Failure> {
    let manifest = scan(paths)?;
    for skipped in manifest.skipped.iter().take(10) {
        eprintln!("skipping {}: {}", skipped.path.display(), skipped.reason);
    }
    if manifest.skipped.len() > 10 {
        eprintln!("skipping {} more", manifest.skipped.len() - 10);
    }

    let target = reach(local, to, fingerprint).await?;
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
    let peer = target.peer();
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
    let content = Record::Files {
        files: manifest.files,
        bytes: manifest.bytes,
        names: intake::listed(manifest.names()),
        folder: None,
    };
    let why = sent.as_ref().err().map(ToString::to_string);
    history::record(local, Direction::Sent, &peer, content, why);
    let theirs = match sent {
        Ok(theirs) => theirs,
        // A paired receiver keeps what arrived over a broken connection.
        Err(error @ (Error::Io(_) | Error::Timeout)) if target.paired.is_some() => {
            return Err(format!("{error}. Send it again to continue").into());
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
    let skipped = match manifest.skipped.len() {
        0 => String::new(),
        skipped => format!(", {skipped} skipped"),
    };
    Ok(format!(
        "{} ({}) to {}{skipped}",
        count(manifest.files, "file"),
        size(manifest.bytes),
        target.label
    ))
}

/// A connection to a receiver we are willing to send to.
struct Target {
    connection: Connection<TlsStream<TcpStream>>,
    address: String,
    /// What to call it.
    label: String,
    paired: Option<Device>,
}

impl Target {
    /// How to remember it.
    fn peer(&self) -> Peer {
        let name = self.paired.as_ref().map(|device| device.name.as_str());
        Peer::new(name, &self.address, self.connection.peer)
    }
}

/// Connects to a paired device by name, or else to an address.
async fn reach(
    local: &Local,
    to: &str,
    fingerprint: Option<Fingerprint>,
) -> Result<Target, Failure> {
    let named = local.store.devices()?.into_iter().find(|d| d.name == to);
    if let (Some(device), None) = (named, fingerprint) {
        return reach_device(local, device).await;
    }

    let connection = connect(to, &local.identity, Purpose::Transfer, fingerprint)
        .await
        .map_err(|e| format!("cannot connect to {to}: {e}"))?;
    // Nothing is sent to a device we have no reason to trust.
    let paired = local.store.device(connection.peer)?;
    if paired.is_none() && fingerprint.is_none() {
        return Err(format!(
            "{to} is not a paired device (fingerprint {}). Pair with `allay pair`, \
             or pass --fingerprint to send without pairing",
            connection.peer
        )
        .into());
    }
    let label = paired
        .as_ref()
        .map_or_else(|| to.to_owned(), |d| d.name.clone());
    Ok(Target {
        connection,
        address: to.to_owned(),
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
            "cannot reach {}: {e}. Is `allay daemon` or `allay receive` running there?",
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
