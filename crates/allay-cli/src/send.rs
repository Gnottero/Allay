use std::convert::Infallible;
use std::path::PathBuf;
use std::pin::pin;
use std::time::Duration;

use allay_core::{Manifest, displayable, scan};
use allay_linux::{Notifications, pick};
use allay_net::Fingerprint;
use allay_service::{Load, Outcome, Platform, Wanted};
use tokio::sync::watch;
use tokio::time::timeout;

use crate::args::Content;
use crate::local::{self, Local, enabled};
use crate::{Failure, args, discover, progress_report};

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
    allay_service::deliver(local, &Desktop, to, fingerprint, &load).await
}

/// The network search and the service's tray icon.
struct Desktop;

impl Platform for Desktop {
    fn look_for(&self, wanted: Vec<Wanted>) -> impl Future<Output = ()> + Send + 'static {
        discover::look_for(wanted)
    }

    fn progress(
        &self,
        to: &str,
        latest: watch::Receiver<(u64, u64)>,
    ) -> impl Future<Output = Infallible> {
        progress_report::to_service(to, latest)
    }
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
