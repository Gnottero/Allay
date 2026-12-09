use std::future::poll_fn;
use std::path::PathBuf;
use std::pin::pin;
use std::sync::Arc;
use std::task::Poll;
use std::time::Duration;

use allay_core::{
    Content as Record, Device, Direction, Error, Manifest, displayable, scan, send, send_text,
};
use allay_linux::{Notifications, pick};
use allay_net::{
    Connection, DEFAULT_PORT, Fingerprint, Purpose, connect, connect_first, local_addresses,
};
use tokio::net::TcpStream;
use tokio::sync::{mpsc, watch};
use tokio::time::timeout;
use tokio_rustls::client::TlsStream;

use crate::args::Content;
use crate::history::{self, Peer};
use crate::local::{self, Local, enabled};
use crate::progress::Meter;
use crate::{Failure, args, discover, progress_report};
use allay_service as intake;
use allay_service::{count, size};

/// How long a send picked in a launcher may take before it is announced.
const QUICK: Duration = Duration::from_secs(2);

pub async fn run(options: args::Send) -> Result<(), Failure> {
    if options.to.is_empty() {
        return picked(&options.content).await;
    }
    let local = local::open()?;
    let outcome = deliver(&local, &options.to, options.fingerprint, &options.content).await?;
    outcome.failure()
}

/// Sends to the devices chosen in a launcher. There may be no terminal to read,
/// as when started by a file manager, so the outcome is also notified.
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
    let local = local::open()?;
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
    let chosen = pick(shown).await?;
    if chosen.is_empty() {
        eprintln!("Nothing sent");
        return Ok(());
    }
    let names: Vec<String> = chosen.iter().map(|&i| devices[i].name.clone()).collect();

    let mut sending = pin!(deliver(&local, &names, None, content));
    let outcome = match timeout(QUICK, &mut sending).await {
        Ok(outcome) => outcome,
        Err(_) => {
            desktop.tell("Sending", format!("To {}", names.join(", ")));
            sending.await
        }
    }?;
    if !outcome.sent.is_empty() {
        desktop.tell("Sent", outcome.sent.join("\n"));
    }
    outcome.failure()
}

/// What became of a send: what went where, and what did not.
struct Outcome {
    sent: Vec<String>,
    failed: Vec<String>,
}

impl Outcome {
    fn failure(self) -> Result<(), Failure> {
        match self.failed.is_empty() {
            true => Ok(()),
            false => Err(self.failed.join("\n").into()),
        }
    }
}

/// What to send, read once however many receive it.
enum Load<'a> {
    Files(Manifest),
    Text(&'a str),
}

/// Sends to every receiver at the same time. One that fails does not stop the
/// others.
async fn deliver(
    local: &Local,
    to: &[String],
    fingerprint: Option<Fingerprint>,
    content: &Content,
) -> Result<Outcome, Failure> {
    let load = match content {
        Content::Files(paths) => Load::Files(read(paths)?),
        Content::Text(text) => Load::Text(text),
    };
    let (routes, wanted) = routes(local, to, fingerprint)?;
    let search = tokio::spawn(discover::look_for(wanted));
    let several = to.len() > 1;
    let sending = routes.into_iter().map(|route| {
        let load = &load;
        async move {
            let target = reach(local, route, fingerprint).await?;
            match load {
                Load::Files(manifest) => files(local, target, manifest, several).await,
                Load::Text(text) => message(local, target, text).await,
            }
        }
    });
    let results = together(sending.collect()).await;
    search.abort();

    let mut outcome = Outcome {
        sent: Vec::new(),
        failed: Vec::new(),
    };
    for (to, result) in to.iter().zip(results) {
        match result {
            Ok(sent) => outcome.sent.push(sent),
            Err(error) if several => outcome.failed.push(format!("{to}: {error}")),
            Err(error) => outcome.failed.push(error.to_string()),
        }
    }
    Ok(outcome)
}

/// Runs the futures side by side on this task, and returns what each gave, in
/// their order.
pub async fn together<F: Future>(futures: Vec<F>) -> Vec<F::Output> {
    let mut running: Vec<_> = futures.into_iter().map(|f| (Box::pin(f), None)).collect();
    poll_fn(|context| {
        let mut waiting = false;
        for (future, output) in running.iter_mut().filter(|(_, output)| output.is_none()) {
            match future.as_mut().poll(context) {
                Poll::Ready(ready) => *output = Some(ready),
                Poll::Pending => waiting = true,
            }
        }
        if waiting {
            Poll::Pending
        } else {
            Poll::Ready(())
        }
    })
    .await;
    running
        .into_iter()
        .filter_map(|(_, output)| output)
        .collect()
}

fn read(paths: &[PathBuf]) -> Result<Manifest, Failure> {
    let manifest = scan(paths)?;
    for skipped in manifest.skipped.iter().take(10) {
        eprintln!("skipping {}: {}", skipped.path.display(), skipped.reason);
    }
    if manifest.skipped.len() > 10 {
        eprintln!("skipping {} more", manifest.skipped.len() - 10);
    }
    Ok(manifest)
}

async fn message(local: &Local, target: Target, text: &str) -> Result<String, Failure> {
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
    target: Target,
    manifest: &Manifest,
    several: bool,
) -> Result<String, Failure> {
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
    // Progress lines of several transfers would overwrite each other.
    let new_meter = if several { Meter::quiet } else { Meter::new };
    // The clock starts at the first progress report, once the offer is accepted.
    let mut meter = None;
    // For the tray icon, from the moment of the offer.
    let (report, latest) = watch::channel((0, manifest.bytes));
    let sending = send(
        target.connection.stream,
        &local.name,
        manifest,
        mine,
        |progress| {
            report.send_replace((progress.bytes, progress.total_bytes));
            meter.get_or_insert_with(new_meter).update(progress);
        },
    );
    let sent = tokio::select! {
        sent = sending => sent,
        never = progress_report::to_service(&target.label, latest) => match never {},
    };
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
            // Sending to all again would give the others a second copy.
            let again = match several {
                true => format!("Send it again to {} only", target.label),
                false => "Send it again".to_owned(),
            };
            return Err(format!("{error}. {again} to continue").into());
        }
        Err(error) => return Err(error.into()),
    };

    if let Some(device) = target.paired {
        // The address that just worked goes first.
        let fresh = [vec![target.address], theirs].concat();
        local.store.learn_addresses(device.fingerprint(), &fresh)?;
    }
    let summary = meter.unwrap_or_else(new_meter).finish(manifest.bytes);
    match several {
        true => eprintln!("Sent to {}: {summary}", target.label),
        false => eprintln!("Sent {summary}"),
    }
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

/// How to get to one receiver.
enum Route {
    /// A paired device, and the addresses it may be at as they are found.
    Device(Device, mpsc::Receiver<String>),
    Address(String),
}

/// A device to search the network for, and where to put what is found.
type Wanted = (Device, mpsc::Sender<String>);

/// Takes each of `to` as the name of a paired device, or else as an address.
/// Also returns the devices to search the network for.
fn routes(
    local: &Local,
    to: &[String],
    fingerprint: Option<Fingerprint>,
) -> Result<(Vec<Route>, Vec<Wanted>), Failure> {
    let devices = local.store.devices()?;
    let mut wanted = Vec::new();
    let routes = to.iter().map(|to| {
        let named = devices.iter().find(|d| d.name == *to);
        let (Some(device), None) = (named, fingerprint) else {
            return Route::Address(to.clone());
        };
        let (sender, candidates) = mpsc::channel(64);
        // The name may itself resolve, as VPN host names do.
        let known = device.candidates().into_iter().chain([device.name.clone()]);
        for address in known {
            let _ = sender.try_send(address);
        }
        wanted.push((device.clone(), sender));
        Route::Device(device.clone(), candidates)
    });
    let routes = routes.collect();
    Ok((routes, wanted))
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

/// Connects to a paired device, or else to an address.
async fn reach(
    local: &Local,
    route: Route,
    fingerprint: Option<Fingerprint>,
) -> Result<Target, Failure> {
    let to = match route {
        Route::Device(device, candidates) => return reach_device(local, device, candidates).await,
        Route::Address(address) => address,
    };
    let to = to.as_str();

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
async fn reach_device(
    local: &Local,
    device: Device,
    candidates: mpsc::Receiver<String>,
) -> Result<Target, Failure> {
    let identity = Arc::clone(&local.identity);
    let connected = connect_first(candidates, identity, device.fingerprint()).await;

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
