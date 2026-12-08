//! What a device announces on the local network.
//!
//! A beacon holds a random nonce and, for each paired device, a short keyed hash
//! of it. Only the device holding that pairing's key can tell who is announcing;
//! to everyone else the values are random. A visible device also announces its
//! name and fingerprint, which anyone can fake: they are hints, and the TLS
//! handshake is what proves identity.

use std::io;

use allay_proto::Fingerprint;

use crate::Device;
use crate::random::random;
use crate::send::printable;

/// Hex digits of one tag.
const TAG_LEN: usize = 16;
/// A DNS TXT string is limited to 255 bytes, so tags are split into groups.
const TAGS_PER_ENTRY: usize = 15;
/// Entries of tags, which also bounds the size of an announcement.
const ENTRIES: usize = 4;

fn tag(key: &[u8; 32], nonce: &str) -> String {
    let hash = blake3::keyed_hash(key, nonce.as_bytes()).to_hex();
    hash[..TAG_LEN].to_owned()
}

/// The key and value pairs to announce.
///
/// `visible` is the name and fingerprint to show to everyone, if wanted.
pub fn beacon(
    devices: &[Device],
    visible: Option<(&str, Fingerprint)>,
) -> io::Result<Vec<(String, String)>> {
    let nonce = blake3::Hash::from_bytes(random()?).to_hex()[..32].to_owned();
    let tags: Vec<String> = devices
        .iter()
        .take(TAGS_PER_ENTRY * ENTRIES)
        .map(|device| tag(&device.our_key, &nonce))
        .collect();

    let mut entries = vec![("n".to_owned(), nonce)];
    for (index, group) in tags.chunks(TAGS_PER_ENTRY).enumerate() {
        entries.push((format!("t{index}"), group.concat()));
    }
    if let Some((name, fingerprint)) = visible {
        let name = printable(name).chars().take(64).collect();
        entries.push(("name".to_owned(), name));
        entries.push(("fp".to_owned(), fingerprint.to_string()));
    }
    Ok(entries)
}

/// Which of `devices` made the announcement, read through `value`.
pub fn recognise(devices: &[Device], value: impl Fn(&str) -> Option<String>) -> Option<&Device> {
    let nonce = value("n")?;
    let tags: Vec<String> = (0..ENTRIES)
        .filter_map(|index| value(&format!("t{index}")))
        .collect();
    devices.iter().find(|device| {
        let mine = tag(&device.their_key, &nonce);
        tags.iter().any(|group| {
            group
                .as_bytes()
                .chunks(TAG_LEN)
                .any(|t| t == mine.as_bytes())
        })
    })
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;

    use super::*;

    fn device(their_key: u8, our_key: u8) -> Device {
        Device {
            name: format!("{their_key}"),
            key_hash: [their_key; 32],
            their_key: [their_key; 32],
            our_key: [our_key; 32],
            addresses: None,
            manual: None,
        }
    }

    fn announced(entries: Vec<(String, String)>) -> HashMap<String, String> {
        entries.into_iter().collect()
    }

    #[test]
    fn only_paired_devices_recognise_a_beacon() {
        // The announcer is paired with twenty devices, to span two entries.
        let mine: Vec<Device> = (0..20).map(|i| device(i + 100, i)).collect();
        let entries = announced(beacon(&mine, None).unwrap());
        assert!(entries.keys().all(|key| key != "name" && key != "fp"));
        assert!(
            entries
                .iter()
                .all(|(key, value)| key.len() + value.len() < 255)
        );
        let value = |key: &str| entries.get(key).cloned();

        for key in [0, 19] {
            // The other side holds the key we made for it.
            let theirs = [device(key, 200)];
            assert_eq!(recognise(&theirs, value), Some(&theirs[0]));
        }
        assert_eq!(recognise(&[device(20, 200)], value), None);
        assert_eq!(recognise(&[], value), None);
    }

    #[test]
    fn beacons_change_every_time() {
        let mine = [device(1, 2)];
        let first = announced(beacon(&mine, None).unwrap());
        let second = announced(beacon(&mine, None).unwrap());
        assert_ne!(first["n"], second["n"]);
        assert_ne!(first["t0"], second["t0"]);
    }

    #[test]
    fn visible_beacons_name_themselves() {
        let print = Fingerprint([7; 32]);
        let entries = announced(beacon(&[], Some(("pc\x1b", print))).unwrap());
        assert_eq!(entries["name"], "pc");
        assert_eq!(entries["fp"], print.to_string());
    }
}
