use std::io;

use rustix::rand::{GetRandomFlags, getrandom};

/// Bytes from the kernel's random generator.
pub(crate) fn random() -> io::Result<[u8; 32]> {
    let mut bytes = [0; 32];
    // Requests this small are always filled completely.
    getrandom(&mut bytes[..], GetRandomFlags::empty())?;
    Ok(bytes)
}
