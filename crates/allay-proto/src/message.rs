//! Control messages.
//!
//! Variant and field numbers are part of the protocol: never reuse or renumber
//! them. New fields must be `Option`s so that older peers stay compatible.

use std::fmt;

use minicbor::{Decode, Encode};

/// Longest text that can be sent as a message, in bytes.
pub const MAX_TEXT_LEN: usize = 32 * 1024;

/// What a sender wants to transfer, shown to the receiver before accepting.
#[derive(Debug, Clone, PartialEq, Eq, Encode, Decode)]
pub struct Offer {
    /// Human readable name of the sending device.
    #[n(0)]
    pub sender: String,
    /// Number of files that will follow.
    #[n(1)]
    pub files: u64,
    /// Number of folders that will follow.
    #[n(2)]
    pub dirs: u64,
    /// Total size of all files.
    #[n(3)]
    pub bytes: u64,
    /// Names of every top-level item. Binding: nothing outside them may follow.
    #[n(4)]
    pub names: Vec<String>,
    /// Where the sender can be reached. Only told to paired devices.
    #[n(5)]
    pub addresses: Option<Vec<String>>,
    /// Identifies this exact set of items, so that a transfer can be resumed.
    #[cbor(n(6), with = "minicbor::bytes")]
    pub id: Option<[u8; 32]>,
}

/// Where a receiver asks an interrupted transfer to continue.
#[derive(Debug, Clone, PartialEq, Eq, Encode, Decode)]
pub struct Resume {
    /// Items it already has, which are not sent again.
    #[n(0)]
    pub items: u64,
    /// Bytes it has of the item after those, if that is a file.
    #[n(1)]
    pub offset: u64,
    /// BLAKE3 hash of those bytes.
    #[cbor(n(2), with = "minicbor::bytes")]
    pub hash: [u8; 32],
}

/// A control message.
#[derive(Debug, Clone, PartialEq, Eq, Encode, Decode)]
pub enum Message {
    /// Sender: request to transfer.
    #[n(0)]
    Offer(#[n(0)] Offer),
    /// Receiver: send the items.
    #[n(1)]
    Accept {
        /// Where the receiver can be reached. Only told to paired devices.
        #[n(0)]
        addresses: Option<Vec<String>>,
        /// Set to continue an interrupted transfer.
        #[n(1)]
        resume: Option<Resume>,
    },
    /// Receiver: the offer is refused.
    #[n(2)]
    Decline {
        /// Why, for display.
        #[n(0)]
        reason: String,
    },
    /// Sender: create a folder.
    #[n(3)]
    Dir {
        /// Path relative to the destination.
        #[n(0)]
        path: String,
    },
    /// Sender: a file whose contents follow as data frames.
    #[n(4)]
    File {
        /// Path relative to the destination.
        #[n(0)]
        path: String,
        /// Exact number of bytes that follow.
        #[n(1)]
        size: u64,
        /// Modification time in seconds since the Unix epoch.
        #[n(2)]
        mtime: Option<u64>,
        /// The contents that follow start here instead of at the beginning.
        #[n(3)]
        offset: Option<u64>,
    },
    /// Sender: the current file is complete.
    #[n(5)]
    FileEnd {
        /// BLAKE3 hash of the file contents.
        #[cbor(n(0), with = "minicbor::bytes")]
        hash: [u8; 32],
    },
    /// Sender: every item has been sent.
    #[n(6)]
    Done,
    /// Receiver: everything is stored.
    #[n(7)]
    Complete,
    /// Receiver: the transfer was abandoned.
    #[n(8)]
    Failed {
        /// Why, for display.
        #[n(0)]
        reason: String,
    },
    /// Sender: instead of an offer, a snippet of text. The receiver answers
    /// `Complete` or `Decline`.
    #[n(9)]
    Text {
        /// Human readable name of the sending device.
        #[n(0)]
        sender: String,
        /// At most [`MAX_TEXT_LEN`] bytes.
        #[n(1)]
        text: String,
    },
}

/// A control payload that is not a valid [`Message`].
#[derive(Debug)]
pub struct DecodeError(pub(crate) minicbor::decode::Error);

impl fmt::Display for DecodeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "invalid message: {}", self.0)
    }
}

impl std::error::Error for DecodeError {}

impl Message {
    /// Encodes the message as CBOR.
    pub fn encode(&self) -> Vec<u8> {
        // Writing into a Vec cannot fail.
        minicbor::to_vec(self).expect("encoding to memory")
    }

    /// Decodes a CBOR payload.
    pub fn decode(payload: &[u8]) -> Result<Self, DecodeError> {
        minicbor::decode(payload).map_err(DecodeError)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn all() -> Vec<Message> {
        vec![
            Message::Offer(Offer {
                sender: "pc".into(),
                files: 1,
                dirs: 0,
                bytes: 3,
                names: vec!["a".into()],
                addresses: None,
                id: None,
            }),
            Message::Accept {
                addresses: None,
                resume: None,
            },
            Message::Decline {
                reason: "no".into(),
            },
            Message::Dir { path: "d".into() },
            Message::File {
                path: "d/a".into(),
                size: 3,
                mtime: Some(7),
                offset: None,
            },
            Message::FileEnd { hash: [0xab; 32] },
            Message::Done,
            Message::Complete,
            Message::Failed {
                reason: "disk full".into(),
            },
            Message::Text {
                sender: "pc".into(),
                text: "hi".into(),
            },
        ]
    }

    fn hex(bytes: &[u8]) -> String {
        bytes.iter().map(|b| format!("{b:02x}")).collect()
    }

    #[test]
    fn messages_round_trip() {
        for message in all() {
            assert_eq!(Message::decode(&message.encode()).unwrap(), message);
        }
    }

    /// Guards the wire format: if this fails, peers of other versions break.
    #[test]
    fn encoding_is_stable() {
        let encoded: Vec<String> = all().iter().map(|m| hex(&m.encode())).collect();
        assert_eq!(encoded, GOLDEN);
    }

    const GOLDEN: [&str; 10] = [
        "82008185627063010003816161",
        "820180",
        "820281626e6f",
        "8203816164",
        "82048363642f610307",
        "8205815820abababababababababababababababababababababababababababababababab",
        "820680",
        "820780",
        "820881696469736b2066756c6c",
        "820982627063626869",
    ];

    #[test]
    fn rejects_garbage() {
        assert!(Message::decode(&[]).is_err());
        assert!(Message::decode(&[0xff, 0x00]).is_err());
        assert!(Message::decode(&[0x82, 0x18, 0x63, 0x80]).is_err());
    }
}
