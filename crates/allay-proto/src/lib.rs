//! The Allay wire protocol: messages and framing.
//!
//! This crate performs no I/O, so that it can be tested and fuzzed in isolation.

/// ALPN identifier of the protocol version spoken by this build.
pub const ALPN: &[u8] = b"allay/1";
