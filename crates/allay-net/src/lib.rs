//! Allay networking: mutually authenticated TLS over TCP.
//!
//! Both ends present a self-signed certificate and prove that they hold its key.
//! No certificate authority is involved: a [`Connection`] reports the peer's
//! fingerprint, and **the caller decides whether to trust it**. A completed
//! handshake on its own says nothing about who is there.

mod discovery;
mod tls;

pub use allay_proto::{Fingerprint, InvalidFingerprint};
pub use discovery::{Advertisement, Browser, Found, local_addresses};
pub use tls::{Connection, Identity, Listener, Pending, Purpose, connect, connect_first};

/// Port a receiver listens on unless told otherwise.
pub const DEFAULT_PORT: u16 = 47657;
