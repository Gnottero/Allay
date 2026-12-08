//! The Allay wire protocol: framing, messages and safe paths.
//!
//! This crate performs no I/O, so that it can be tested and fuzzed in isolation.
//! The protocol is described in `docs/PROTOCOL.md`.

mod fingerprint;
mod frame;
mod message;
mod pairing;
mod path;

pub use fingerprint::{Fingerprint, InvalidFingerprint};
pub use frame::{
    FrameError, FrameKind, HEADER_LEN, MAX_CONTROL_LEN, MAX_DATA_LEN, header, parse_header,
};
pub use message::{DecodeError, MAX_TEXT_LEN, Message, Offer, Resume};
pub use pairing::PairMessage;
pub use path::{MAX_DEPTH, MAX_NAME_LEN, MAX_PATH_LEN, PathError, RelPath};

/// ALPN identifier for transfers.
pub const ALPN: &[u8] = b"allay/1";

/// ALPN identifier for pairing.
pub const PAIRING_ALPN: &[u8] = b"allay-pair/1";
