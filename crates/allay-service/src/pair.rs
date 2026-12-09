//! Remembering a device that was just paired.

use allay_core::{Device, PeerDetails};

use crate::{Failure, Local};

/// Stores a device that was just paired and returns its name here.
pub fn remember(
    local: &Local,
    peer: PeerDetails,
    key_hash: [u8; 32],
    typed: Option<String>,
) -> Result<String, Failure> {
    // The host the user typed is worth keeping too.
    let addresses: Vec<String> = peer.addresses.into_iter().chain(typed).collect();
    Ok(local.store.remember(Device {
        name: peer.name,
        key_hash,
        their_key: peer.their_key,
        our_key: peer.our_key,
        addresses: Some(addresses),
        manual: None,
    })?)
}
