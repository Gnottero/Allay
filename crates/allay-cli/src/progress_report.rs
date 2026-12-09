//! Telling the service how far a send has got, so that its tray icon shows it.

use std::convert::Infallible;
use std::future::pending;
use std::time::Duration;

use tokio::sync::watch;
use tokio::time::sleep;

use crate::Failure;
use crate::control::{Client, Request};

/// The least time between two reports.
const EVERY: Duration = Duration::from_millis(250);

/// Passes on the bytes sent and their total whenever they change. Never returns:
/// run it beside the transfer, which it must not slow down or stop. Dropping it
/// tells the service that the send is over.
pub async fn to_service(to: &str, latest: watch::Receiver<(u64, u64)>) -> Infallible {
    // Without a service there is nothing to show it, and that is fine.
    let _ = report(to, latest).await;
    pending().await
}

async fn report(to: &str, mut latest: watch::Receiver<(u64, u64)>) -> Result<(), Failure> {
    let Some(mut client) = Client::connect().await? else {
        return Ok(());
    };
    client.tell(&Request::Sending { to: to.to_owned() }).await?;
    loop {
        let (bytes, total) = *latest.borrow_and_update();
        client.tell(&Request::Progress { bytes, total }).await?;
        sleep(EVERY).await;
        latest.changed().await?;
    }
}
