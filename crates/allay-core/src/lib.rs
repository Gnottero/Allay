//! The Allay engine: transfers, pairing and trusted devices.
//!
//! The transport is chosen by the caller, so this crate runs the same over TLS,
//! over an in-memory pipe in tests, or over whatever comes later.

mod error;
mod pairing;
mod random;
mod receive;
mod send;
mod source;
mod store;
mod wire;

pub use allay_proto::Offer;
pub use error::Error;
pub use pairing::{Pairing, PeerDetails, Session, pair_as_initiator, pair_as_responder};
pub use receive::{Incoming, receive_offer};
pub use send::send;
pub use source::{Manifest, Skipped, scan};
pub use store::{Device, Store};

use std::time::Duration;

/// How long a peer may stay silent in the middle of a transfer.
const IDLE_TIMEOUT: Duration = Duration::from_secs(60);
/// How long the sender waits for a person to answer an offer, or for the
/// receiver to finish storing.
const ANSWER_TIMEOUT: Duration = Duration::from_secs(5 * 60);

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
