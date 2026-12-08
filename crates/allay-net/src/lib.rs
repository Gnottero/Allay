//! Allay networking: mutually authenticated TLS over TCP.
//!
//! Both ends present a self-signed certificate and prove that they hold its key.
//! No certificate authority is involved: a [`Connection`] reports the peer's
//! fingerprint, and **the caller decides whether to trust it**. A completed
//! handshake on its own says nothing about who is there.

mod tls;

pub use allay_proto::{Fingerprint, InvalidFingerprint};
pub use tls::{Connection, Identity, Listener, Pending, Purpose, connect};

/// Port a receiver listens on unless told otherwise.
pub const DEFAULT_PORT: u16 = 47657;
