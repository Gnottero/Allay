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
            a.finish(accept[0], "alice", [4; 32]),
            b.finish(accept[1], "bob", [5; 32])
        );
        (codes, [a, b])
    })
}

#[test]
fn both_confirming_exchanges_details() {
    let ([first, second], [a, b]) = pair([true, true]);
    assert_eq!(first, second);
    assert_eq!(first.len(), 7);
    assert_eq!(
        a.unwrap(),
        PeerDetails {
            name: "bob".into(),
            discovery_key: [5; 32]
        }
    );
    assert_eq!(
        b.unwrap(),
        PeerDetails {
            name: "alice".into(),
            discovery_key: [4; 32]
        }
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
        discovery_key: [key; 32],
        address: None,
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

    let before = store.discovery_key().unwrap();
    assert!(!store.forget("nobody").unwrap());
    assert_eq!(store.discovery_key().unwrap(), before);
    assert!(store.forget("desk").unwrap());
    assert!(store.device(Fingerprint([1; 32])).unwrap().is_none());
    assert_ne!(store.discovery_key().unwrap(), before);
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
