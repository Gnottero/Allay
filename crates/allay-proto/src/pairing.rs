//! Messages of the pairing protocol.
//!
//! Pairing runs on connections of its own, so none of these can be mistaken for
//! a transfer message. The same rules apply as for [`Message`](crate::Message):
//! never renumber, and add only optional fields.

use minicbor::{Decode, Encode};

use crate::DecodeError;

/// A pairing message. The initiator is the device that connected.
#[derive(Debug, Clone, PartialEq, Eq, Encode, Decode)]
pub enum PairMessage {
    /// Initiator: a hash of its random number, binding it before it sees ours.
    #[n(0)]
    Commit {
        /// The commitment.
        #[cbor(n(0), with = "minicbor::bytes")]
        hash: [u8; 32],
    },
    /// Responder: its random number.
    #[n(1)]
    Nonce {
        /// The number.
        #[cbor(n(0), with = "minicbor::bytes")]
        nonce: [u8; 32],
    },
    /// Initiator: the number it committed to.
    #[n(2)]
    Reveal {
        /// The number.
        #[cbor(n(0), with = "minicbor::bytes")]
        nonce: [u8; 32],
    },
    /// Both: whether the person saw matching codes.
    #[n(3)]
    Confirm {
        /// True if they did.
        #[n(0)]
        accepted: bool,
    },
    /// Both, only after both confirmed: what to remember.
    #[n(4)]
    Details {
        /// Name of the device.
        #[n(0)]
        name: String,
        /// Key that lets the peer recognise this device on a network.
        #[cbor(n(1), with = "minicbor::bytes")]
        discovery_key: [u8; 32],
        /// Where the device can be reached.
        #[n(2)]
        addresses: Option<Vec<String>>,
    },
}

impl PairMessage {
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

    /// Guards the wire format.
    #[test]
    fn encoding_is_stable_and_round_trips() {
        let messages = [
            PairMessage::Commit { hash: [1; 32] },
            PairMessage::Nonce { nonce: [2; 32] },
            PairMessage::Reveal { nonce: [3; 32] },
            PairMessage::Confirm { accepted: true },
            PairMessage::Details {
                name: "pc".into(),
                discovery_key: [4; 32],
                addresses: None,
            },
        ];
        let golden = [
            format!("8200815820{}", "01".repeat(32)),
            format!("8201815820{}", "02".repeat(32)),
            format!("8202815820{}", "03".repeat(32)),
            "820381f5".to_owned(),
            format!("8204826270635820{}", "04".repeat(32)),
        ];
        for (message, golden) in messages.iter().zip(golden) {
            let encoded = message.encode();
            let hex: String = encoded.iter().map(|b| format!("{b:02x}")).collect();
            assert_eq!(hex, golden);
            assert_eq!(&PairMessage::decode(&encoded).unwrap(), message);
        }
    }
}
