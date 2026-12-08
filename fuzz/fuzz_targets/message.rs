//! A transfer message that is accepted survives being sent on.
#![no_main]

use allay_proto::Message;
use libfuzzer_sys::fuzz_target;

fuzz_target!(|payload: &[u8]| {
    if let Ok(message) = Message::decode(payload) {
        assert_eq!(Message::decode(&message.encode()).unwrap(), message);
    }
});
