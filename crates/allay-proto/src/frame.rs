//! A frame is a one byte kind, a big-endian `u32` length and the payload.

use std::fmt;

/// Size of a frame header in bytes.
pub const HEADER_LEN: usize = 5;
/// Largest payload of a control frame.
pub const MAX_CONTROL_LEN: usize = 64 * 1024;
/// Largest payload of a data frame.
pub const MAX_DATA_LEN: usize = 256 * 1024;

/// What a frame carries.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FrameKind {
    /// A CBOR-encoded [`Message`](crate::Message).
    Control,
    /// Raw file contents.
    Data,
}

impl FrameKind {
    const fn max_len(self) -> usize {
        match self {
            Self::Control => MAX_CONTROL_LEN,
            Self::Data => MAX_DATA_LEN,
        }
    }
}

/// A header that does not describe an acceptable frame.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FrameError {
    /// The kind byte is not known.
    UnknownKind(u8),
    /// The length exceeds the limit for this kind.
    TooLarge(usize),
}

impl fmt::Display for FrameError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::UnknownKind(kind) => write!(f, "unknown frame kind {kind}"),
            Self::TooLarge(len) => write!(f, "frame of {len} bytes is too large"),
        }
    }
}

impl std::error::Error for FrameError {}

/// Builds the header of a frame with a payload of `len` bytes.
pub fn header(kind: FrameKind, len: usize) -> Result<[u8; HEADER_LEN], FrameError> {
    if len > kind.max_len() {
        return Err(FrameError::TooLarge(len));
    }
    let [a, b, c, d] = (len as u32).to_be_bytes();
    let kind = match kind {
        FrameKind::Control => 0,
        FrameKind::Data => 1,
    };
    Ok([kind, a, b, c, d])
}

/// Reads a header, rejecting lengths over the limit before anything is allocated.
pub fn parse_header(bytes: [u8; HEADER_LEN]) -> Result<(FrameKind, usize), FrameError> {
    let [kind, a, b, c, d] = bytes;
    let kind = match kind {
        0 => FrameKind::Control,
        1 => FrameKind::Data,
        other => return Err(FrameError::UnknownKind(other)),
    };
    let len = u32::from_be_bytes([a, b, c, d]) as usize;
    if len > kind.max_len() {
        return Err(FrameError::TooLarge(len));
    }
    Ok((kind, len))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn header_round_trips() {
        let bytes = header(FrameKind::Data, 258).unwrap();
        assert_eq!(bytes, [1, 0, 0, 1, 2]);
        assert_eq!(parse_header(bytes), Ok((FrameKind::Data, 258)));
    }

    #[test]
    fn rejects_oversized_and_unknown_frames() {
        assert_eq!(
            parse_header([0, 0xff, 0xff, 0xff, 0xff]),
            Err(FrameError::TooLarge(u32::MAX as usize))
        );
        assert!(header(FrameKind::Control, MAX_CONTROL_LEN + 1).is_err());
        assert_eq!(
            parse_header([9, 0, 0, 0, 0]),
            Err(FrameError::UnknownKind(9))
        );
    }
}
