//! Allay networking: TLS over TCP.
//!
//! The receiver has a self-signed certificate. The sender trusts exactly the
//! public key whose fingerprint it was given, and nothing else.

mod fingerprint;
mod tls;

pub use fingerprint::{Fingerprint, InvalidFingerprint};
pub use tls::{Identity, Listener, Pending, connect};

/// Port a receiver listens on unless told otherwise.
pub const DEFAULT_PORT: u16 = 47657;
