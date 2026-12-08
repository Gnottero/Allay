//! The Allay wire protocol: framing, messages and safe paths.
//!
//! This crate performs no I/O, so that it can be tested and fuzzed in isolation.
//! The protocol is described in `docs/PROTOCOL.md`.

mod frame;
mod message;
mod path;

pub use frame::{
    FrameError, FrameKind, HEADER_LEN, MAX_CONTROL_LEN, MAX_DATA_LEN, header, parse_header,
};
pub use message::{DecodeError, Message, Offer};
pub use path::{MAX_DEPTH, MAX_NAME_LEN, MAX_PATH_LEN, PathError, RelPath};

/// ALPN identifier of the protocol version spoken by this build.
pub const ALPN: &[u8] = b"allay/1";
