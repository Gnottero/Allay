//! A pairing message that is accepted survives being sent on.
#![no_main]

use allay_proto::PairMessage;
use libfuzzer_sys::fuzz_target;

fuzz_target!(|payload: &[u8]| {
    if let Ok(message) = PairMessage::decode(payload) {
        assert_eq!(PairMessage::decode(&message.encode()).unwrap(), message);
    }
});
