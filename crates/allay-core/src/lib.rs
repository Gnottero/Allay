//! The Allay engine: transfers, pairing and trusted devices.
//!
//! The transport is chosen by the caller, so this crate runs the same over TLS,
//! over an in-memory pipe in tests, or over whatever comes later.

mod beacon;
mod error;
mod history;
mod pairing;
mod random;
mod receive;
mod send;
mod source;
mod staging;
mod store;
mod text;
mod wire;

pub use allay_proto::Offer;
pub use beacon::{beacon, recognise};
pub use error::Error;
pub use history::{Content, Direction, Entry};
pub use pairing::{Pairing, PeerDetails, Session, pair_as_initiator, pair_as_responder};
pub use receive::{Incoming, Request, receive_request};
pub use send::send;
pub use source::{Manifest, Skipped, scan, scan_named};
pub use staging::remove_stale_partials;
pub use store::{Device, Store};
pub use text::{IncomingText, displayable, send_text, web_link};

use std::time::Duration;

/// How long a peer may stay silent in the middle of a transfer.
const IDLE_TIMEOUT: Duration = Duration::from_secs(60);
/// How long the sender waits for a person to answer an offer, or for the
/// receiver to finish storing.
const ANSWER_TIMEOUT: Duration = Duration::from_secs(5 * 60);

/// Keeps what a peer says about its addresses to a few well formed ones.
fn socket_addresses(claimed: Option<Vec<String>>) -> Vec<String> {
    claimed
        .into_iter()
        .flatten()
        .filter(|address| address.parse::<std::net::SocketAddr>().is_ok())
        .take(8)
        .collect()
}

/// `None` when there is nothing to tell, which leaves the field out.
fn told(addresses: Vec<String>) -> Option<Vec<String>> {
    Some(addresses).filter(|addresses| !addresses.is_empty())
}

/// How far a transfer has got.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Progress {
    /// File bytes moved so far.
    pub bytes: u64,
    /// File bytes in the whole transfer.
    pub total_bytes: u64,
    /// Files finished so far.
    pub files: u64,
    /// Files in the whole transfer.
    pub total_files: u64,
}
