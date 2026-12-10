//! Pairing over an in-memory pipe, and the device store.

use std::fs;
use std::os::unix::fs::PermissionsExt;

use allay_core::{
    Device, Error, PeerDetails, Session, Store, pair_as_initiator, pair_as_responder,
};
use allay_proto::{Fingerprint, FrameKind, PairMessage, header};
use tempfile::TempDir;
use tokio::io::{AsyncReadExt, AsyncWriteExt, DuplexStream, duplex};

fn run<F: Future>(future: F) -> F::Output {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
        .block_on(future)
}

const SESSION: Session = Session {
    initiator: Fingerprint([1; 32]),
    responder: Fingerprint([2; 32]),
    binding: [3; 32],
};

type Outcome = Result<PeerDetails, Error>;

/// Runs both ends and returns their codes and results.
fn pair(accept: [bool; 2]) -> ([String; 2], [Outcome; 2]) {
    run(async {
        let (near, far) = duplex(4096);
        let (a, b) = tokio::join!(
            pair_as_initiator(near, SESSION),
            pair_as_responder(far, SESSION)
        );
        let (a, b) = (a.unwrap(), b.unwrap());
        let codes = [a.code(), b.code()];
        let (a, b) = tokio::join!(
            a.finish(accept[0], "alice", vec!["10.0.0.1:1".into()]),
            b.finish(accept[1], "bob", Vec::new())
        );
        (codes, [a, b])
    })
}

#[test]
fn both_confirming_exchanges_details() {
    let ([first, second], [a, b]) = pair([true, true]);
    assert_eq!(first, second);
    assert_eq!(first.len(), 7);
    let (a, b) = (a.unwrap(), b.unwrap());
    assert_eq!((a.name.as_str(), b.name.as_str()), ("bob", "alice"));
    // Each holds what the other made, and the two directions differ.
    assert_eq!((a.their_key, b.their_key), (b.our_key, a.our_key));
    assert_ne!(a.our_key, b.our_key);
    assert_eq!(
        (a.addresses, b.addresses),
        (vec![], vec!["10.0.0.1:1".to_owned()])
    );
}

#[test]
fn one_refusal_stops_both() {
    for accept in [[true, false], [false, true], [false, false]] {
        let (_, results) = pair(accept);
        for result in results {
            assert!(matches!(result, Err(Error::Declined(_))), "{accept:?}");
        }
    }
}

async fn write(stream: &mut DuplexStream, message: PairMessage) {
    let payload = message.encode();
    let head = header(FrameKind::Control, payload.len()).unwrap();
    stream.write_all(&head).await.unwrap();
    stream.write_all(&payload).await.unwrap();
}

#[test]
fn rejects_a_broken_commitment() {
    let result = run(async {
        let (mut near, far) = duplex(4096);
        let attacker = async {
            write(&mut near, PairMessage::Commit { hash: [9; 32] }).await;
            let mut nonce = [0; 5 + 37];
            near.read_exact(&mut nonce).await.unwrap();
            write(&mut near, PairMessage::Reveal { nonce: [7; 32] }).await;
        };
        tokio::join!(pair_as_responder(far, SESSION), attacker).0
    });
    assert!(matches!(result, Err(Error::Protocol(_))));
}

fn device(name: &str, key: u8) -> Device {
    Device {
        name: name.into(),
        key_hash: [key; 32],
        their_key: [key; 32],
        our_key: [key + 100; 32],
        addresses: None,
        manual: None,
    }
}

#[test]
fn remembers_and_forgets_devices() {
    let home = TempDir::new().unwrap();
    let store = Store::open(home.path().join("state")).unwrap();
    assert!(store.devices().unwrap().is_empty());

    assert_eq!(store.remember(device("laptop", 1)).unwrap(), "laptop");
    assert_eq!(store.remember(device("laptop", 2)).unwrap(), "laptop-2");
    // Pairing the same key again replaces it.
    assert_eq!(store.remember(device("desk", 1)).unwrap(), "desk");
    assert_eq!(store.devices().unwrap().len(), 2);
    assert!(store.device(Fingerprint([2; 32])).unwrap().is_some());
    assert!(store.device(Fingerprint([3; 32])).unwrap().is_none());

    let other = store.device(Fingerprint([2; 32])).unwrap();
    assert!(!store.forget("nobody").unwrap());
    assert!(store.forget("desk").unwrap());
    assert!(store.device(Fingerprint([1; 32])).unwrap().is_none());
    // Forgetting one device leaves the others' keys as they were.
    assert_eq!(store.device(Fingerprint([2; 32])).unwrap(), other);
}

#[test]
fn renames_devices() {
    let home = TempDir::new().unwrap();
    let store = Store::open(home.path().join("state")).unwrap();
    store.remember(device("laptop", 1)).unwrap();
    store.remember(device("desk", 2)).unwrap();

    assert_eq!(store.rename("nobody", "x").unwrap(), None);
    assert_eq!(
        store.rename("laptop", " work\n ").unwrap().as_deref(),
        Some("work")
    );
    // Names stay unique, and keeping one's own name is not a clash.
    assert_eq!(
        store.rename("desk", "work").unwrap().as_deref(),
        Some("work-2")
    );
    assert_eq!(
        store.rename("work", "work").unwrap().as_deref(),
        Some("work")
    );
    assert_eq!(store.rename("work", "").unwrap().as_deref(), Some("device"));
    // A name that only looks like another one is the same name.
    assert_eq!(
        store.rename("work-2", "\u{202e}device").unwrap().as_deref(),
        Some("device-2")
    );
    let names: Vec<String> = store
        .devices()
        .unwrap()
        .into_iter()
        .map(|d| d.name)
        .collect();
    assert_eq!(names, ["device", "device-2"]);
    // The key is what matters, and it stays.
    assert_eq!(
        store.device(Fingerprint([1; 32])).unwrap().unwrap().name,
        "device"
    );
}

#[test]
fn state_is_private_and_secrets_persist() {
    let home = TempDir::new().unwrap();
    let dir = home.path().join("state");
    let store = Store::open(&dir).unwrap();
    let first = store.secret("key", || Ok(vec![1, 2, 3])).unwrap();
    let again = Store::open(&dir)
        .unwrap()
        .secret("key", || panic!("made twice"))
        .unwrap();
    assert_eq!(first, again);

    let mode = |path| fs::metadata(path).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode(dir.clone()), 0o700);
    assert_eq!(mode(dir.join("key")), 0o600);
}

#[test]
fn keeps_an_address_book() {
    let home = TempDir::new().unwrap();
    let store = Store::open(home.path()).unwrap();
    store.remember(device("laptop", 1)).unwrap();
    let print = Fingerprint([1; 32]);
    let list =
        |addresses: &[&str]| -> Vec<String> { addresses.iter().map(|&a| a.into()).collect() };

    store
        .learn_addresses(print, &list(&["a:1", "b:1"]))
        .unwrap();
    store
        .learn_addresses(print, &list(&["c:1", "a:1", "c:1"]))
        .unwrap();
    assert!(store.add_address("laptop", "laptop.vpn").unwrap());
    assert!(!store.add_address("nobody", "x").unwrap());
    let candidates = || store.device(print).unwrap().unwrap().candidates();
    assert_eq!(candidates(), list(&["laptop.vpn", "c:1", "a:1", "b:1"]));

    // Pairing again keeps what the user typed.
    store.remember(device("laptop", 1)).unwrap();
    assert_eq!(candidates(), list(&["laptop.vpn"]));
}
