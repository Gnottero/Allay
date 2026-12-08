//! A header that is accepted describes a frame within the limits, and builds
//! back into the same bytes.
#![no_main]

use allay_proto::{FrameKind, MAX_CONTROL_LEN, MAX_DATA_LEN, header, parse_header};
use libfuzzer_sys::fuzz_target;

fuzz_target!(|bytes: [u8; 5]| {
    if let Ok((kind, len)) = parse_header(bytes) {
        let limit = match kind {
            FrameKind::Control => MAX_CONTROL_LEN,
            FrameKind::Data => MAX_DATA_LEN,
        };
        assert!(len <= limit);
        assert_eq!(header(kind, len), Ok(bytes));
    }
});
