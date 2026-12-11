//! Sender and receiver talking over an in-memory pipe.

use std::collections::BTreeMap;
use std::fs;
use std::os::unix::fs::symlink;
use std::path::{Path, PathBuf};
use std::time::{Duration, UNIX_EPOCH};

use allay_core::{
    Error, Incoming, Request, receive_request, remove_stale_partials, scan, scan_named, send,
    send_text,
};
use allay_proto::{Fingerprint, FrameKind, Message, Offer, header};
use tempfile::TempDir;
use tokio::io::{AsyncReadExt, AsyncWriteExt, DuplexStream, duplex};

/// The files offered on `stream`.
async fn offer_from(stream: DuplexStream) -> Result<Incoming<DuplexStream>, Error> {
    match receive_request(stream).await? {
        Request::Files(incoming) => Ok(incoming),
        Request::Text(_) => panic!("text instead of files"),
    }
}

fn run<F: Future>(future: F) -> F::Output {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
        .block_on(future)
}

/// Contents of every file, and `None` for every folder.
fn tree(root: &Path) -> BTreeMap<PathBuf, Option<Vec<u8>>> {
    let mut found = BTreeMap::new();
    let mut pending = vec![root.to_owned()];
    while let Some(dir) = pending.pop() {
        for entry in fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            let relative = path.strip_prefix(root).unwrap().to_owned();
            if path.is_dir() {
                found.insert(relative, None);
                pending.push(path);
            } else {
                found.insert(relative, Some(fs::read(&path).unwrap()));
            }
        }
    }
    found
}

/// Sends `sources` into `dest`, accepting the offer.
fn transfer(sources: &[PathBuf], dest: &Path) -> Vec<PathBuf> {
    let manifest = scan(sources).unwrap();
    run(async {
        let (near, far) = duplex(64 * 1024);
        let receiver = async {
            let incoming = offer_from(far).await?;
            incoming.accept(dest, Vec::new(), None, |_| {}).await
        };
        let (sent, received) =
            tokio::join!(send(near, "test", &manifest, Vec::new(), |_| {}), receiver);
        sent.unwrap();
        received.unwrap()
    })
}

#[test]
fn folder_arrives_identical() {
    let source = TempDir::new().unwrap();
    let root = source.path().join("project");
    fs::create_dir_all(root.join("a/b/c")).unwrap();
    fs::create_dir(root.join("empty folder")).unwrap();
    fs::write(root.join("empty file"), b"").unwrap();
    fs::write(root.join("città 日本.txt"), "unicode").unwrap();
    // Spans many data frames and ends off a frame boundary.
    let large: Vec<u8> = (0..3_000_001u32).map(|i| (i % 251) as u8).collect();
    fs::write(root.join("a/b/c/large.bin"), large).unwrap();
    for i in 0..500 {
        fs::write(root.join(format!("a/{i}.txt")), i.to_string()).unwrap();
    }
    let when = UNIX_EPOCH + Duration::from_secs(1_000_000_000);
    fs::File::options()
        .write(true)
        .open(root.join("a/0.txt"))
        .unwrap()
        .set_modified(when)
        .unwrap();

    let dest = TempDir::new().unwrap();
    let paths = transfer(&[root], dest.path());

    assert_eq!(paths, [dest.path().join("project")]);
    assert_eq!(tree(dest.path()), tree(source.path()));
    let copied = fs::metadata(dest.path().join("project/a/0.txt")).unwrap();
    assert_eq!(copied.modified().unwrap(), when);
}

#[test]
fn sends_under_the_given_name() {
    use std::os::fd::AsRawFd;
    let (source, dest) = (TempDir::new().unwrap(), TempDir::new().unwrap());
    let file = source.path().join("41");
    fs::write(&file, "photo").unwrap();
    // As an Android app reads a shared file: through its descriptor.
    let open = fs::File::open(&file).unwrap();
    let fd = PathBuf::from(format!("/proc/self/fd/{}", open.as_raw_fd()));
    let manifest = scan_named(&[(fd, "beach.jpg".into())]).unwrap();
    assert_eq!(manifest.names(), ["beach.jpg"]);
    run(async {
        let (near, far) = duplex(64 * 1024);
        let receiver = async {
            let incoming = offer_from(far).await?;
            incoming.accept(dest.path(), Vec::new(), None, |_| {}).await
        };
        let (sent, received) =
            tokio::join!(send(near, "test", &manifest, Vec::new(), |_| {}), receiver);
        sent.unwrap();
        received.unwrap();
    });
    assert_eq!(fs::read(dest.path().join("beach.jpg")).unwrap(), b"photo");
}

#[test]
fn never_overwrites() {
    let source = TempDir::new().unwrap();
    fs::write(source.path().join("note.txt"), "new").unwrap();
    fs::create_dir(source.path().join("docs")).unwrap();
    let dest = TempDir::new().unwrap();
    fs::write(dest.path().join("note.txt"), "old").unwrap();
    // A link in the destination must not be written through.
    let outside = TempDir::new().unwrap();
    symlink(outside.path(), dest.path().join("docs")).unwrap();

    let sources = [source.path().join("note.txt"), source.path().join("docs")];
    transfer(&sources, dest.path());

    assert_eq!(
        fs::read_to_string(dest.path().join("note.txt")).unwrap(),
        "old"
    );
    assert_eq!(
        fs::read_to_string(dest.path().join("note (1).txt")).unwrap(),
        "new"
    );
    assert!(dest.path().join("docs (1)").is_dir());
    assert!(tree(outside.path()).is_empty());
}

#[test]
fn skips_links_inside_folders() {
    let source = TempDir::new().unwrap();
    let root = source.path().join("folder");
    fs::create_dir(&root).unwrap();
    fs::write(root.join("real"), "x").unwrap();
    symlink("/etc/hostname", root.join("link")).unwrap();

    let manifest = scan(&[root]).unwrap();
    assert_eq!((manifest.files, manifest.dirs), (1, 1));
    assert_eq!(manifest.skipped.len(), 1);
}

#[test]
fn refuses_unsendable_sources() {
    let source = TempDir::new().unwrap();
    fs::create_dir_all(source.path().join("a")).unwrap();
    fs::create_dir_all(source.path().join("b")).unwrap();
    fs::write(source.path().join("a/same"), "").unwrap();
    fs::write(source.path().join("b/same"), "").unwrap();

    for sources in [
        vec![],
        vec![source.path().join("missing")],
        vec![PathBuf::from("/dev/null")],
        vec![source.path().join("a/same"), source.path().join("b/same")],
    ] {
        assert!(
            matches!(scan(&sources), Err(Error::Source(_))),
            "{sources:?}"
        );
    }
}

#[test]
fn decline_reaches_the_sender() {
    let source = TempDir::new().unwrap();
    fs::write(source.path().join("f"), "x").unwrap();
    let manifest = scan(&[source.path().join("f")]).unwrap();

    let sent = run(async {
        let (near, far) = duplex(1024);
        let receiver = async {
            let incoming = offer_from(far).await.unwrap();
            assert_eq!(incoming.offer().names, ["f"]);
            incoming.decline("not now").await.unwrap();
        };
        tokio::join!(send(near, "test", &manifest, Vec::new(), |_| {}), receiver).0
    });
    assert!(matches!(sent, Err(Error::Declined(reason)) if reason == "not now"));
}

// A hostile sender, writing frames by hand.

async fn control(stream: &mut DuplexStream, message: Message) {
    let payload = message.encode();
    let head = header(FrameKind::Control, payload.len()).unwrap();
    stream.write_all(&head).await.unwrap();
    stream.write_all(&payload).await.unwrap();
}

async fn data(stream: &mut DuplexStream, bytes: &[u8]) {
    let head = header(FrameKind::Data, bytes.len()).unwrap();
    stream.write_all(&head).await.unwrap();
    stream.write_all(bytes).await.unwrap();
}

fn offer(files: u64, bytes: u64) -> Message {
    Message::Offer(Offer {
        sender: "evil".into(),
        files,
        dirs: 0,
        bytes,
        names: vec!["a".into(), "big".into()],
        addresses: None,
        id: None,
    })
}

fn file(path: &str, size: u64) -> Message {
    Message::File {
        path: path.into(),
        size,
        mtime: None,
        offset: None,
    }
}

fn hash(bytes: &[u8]) -> Message {
    Message::FileEnd {
        hash: *blake3::hash(bytes).as_bytes(),
    }
}

/// Feeds the messages to a receiver, then hangs up. The destination is nested so
/// that an escape would be visible next to it.
fn attack(offered: Message, items: Vec<Result<Message, &'static [u8]>>) -> Error {
    let base = TempDir::new().unwrap();
    let dest = base.path().join("dest");
    fs::create_dir(&dest).unwrap();

    let error = run(async {
        let (mut near, far) = duplex(1 << 20);
        control(&mut near, offered).await;
        for item in items {
            match item {
                Ok(message) => control(&mut near, message).await,
                Err(bytes) => data(&mut near, bytes).await,
            }
        }
        near.shutdown().await.unwrap();
        let received = async {
            let incoming = offer_from(far).await?;
            incoming.accept(&dest, Vec::new(), None, |_| {}).await
        };
        let mut sink = Vec::new();
        let (received, _) = tokio::join!(received, near.read_to_end(&mut sink));
        received.expect_err("the attack succeeded")
    });

    assert!(tree(&dest).is_empty(), "left behind: {:?}", tree(&dest));
    assert_eq!(tree(base.path()).len(), 1, "escaped the destination");
    error
}

#[test]
fn rejects_hostile_paths() {
    for path in ["../escape", "/tmp/escape", "a/../../escape", ""] {
        let error = attack(offer(1, 1), vec![Ok(file(path, 1)), Err(b"x")]);
        assert!(matches!(error, Error::Protocol(_)), "{path:?}: {error}");
        let error = attack(offer(0, 0), vec![Ok(Message::Dir { path: path.into() })]);
        assert!(matches!(error, Error::Protocol(_)), "{path:?}: {error}");
    }
}

#[test]
fn rejects_items_that_were_not_offered() {
    for path in [".bash_profile", "ab", "other/a"] {
        let error = attack(offer(1, 0), vec![Ok(file(path, 0))]);
        assert!(matches!(error, Error::Protocol(_)), "{path:?}: {error}");
        let error = attack(offer(0, 0), vec![Ok(Message::Dir { path: path.into() })]);
        assert!(matches!(error, Error::Protocol(_)), "{path:?}: {error}");
    }
}

#[test]
fn explains_when_the_offer_is_too_large() {
    let source = TempDir::new().unwrap();
    let sources: Vec<PathBuf> = (0..300)
        .map(|i| source.path().join(format!("{i:0>250}")))
        .collect();
    for path in &sources {
        fs::write(path, "").unwrap();
    }
    let manifest = scan(&sources).unwrap();

    let sent = run(async {
        let (near, _far) = duplex(1024);
        send(near, "test", &manifest, Vec::new(), |_| {}).await
    });
    assert!(matches!(sent, Err(Error::Source(_))));
}

#[test]
fn rejects_more_than_offered() {
    let error = attack(offer(1, 1), vec![Ok(file("big", 2))]);
    assert!(matches!(error, Error::Protocol(_)));
    let error = attack(offer(1, 1), vec![Ok(file("a", 1)), Err(b"xx")]);
    assert!(matches!(error, Error::Protocol(_)));
    let error = attack(offer(0, 0), vec![Ok(file("a", 0))]);
    assert!(matches!(error, Error::Protocol(_)));
}

#[test]
fn rejects_less_than_offered() {
    let error = attack(offer(1, 1), vec![Ok(Message::Done)]);
    assert!(matches!(error, Error::Protocol(_)));
}

#[test]
fn rejects_corrupted_contents() {
    let error = attack(
        offer(1, 1),
        vec![Ok(file("a", 1)), Err(b"x"), Ok(hash(b"y"))],
    );
    assert!(matches!(error, Error::Corrupted(_)));
}

#[test]
fn rejects_a_file_sent_twice() {
    let items = vec![Ok(file("a", 0)), Ok(hash(b"")), Ok(file("a", 0))];
    assert!(matches!(attack(offer(2, 0), items), Error::Io(_)));
}

#[test]
fn rejects_an_offer_that_cannot_fit() {
    let error = attack(offer(1, u64::MAX), vec![]);
    assert!(matches!(error, Error::NoSpace { .. }));
}

#[test]
fn interrupted_transfer_leaves_nothing() {
    let error = attack(offer(1, 10), vec![Ok(file("a", 10)), Err(b"half")]);
    assert!(matches!(error, Error::Io(_)));
}

#[test]
fn paired_devices_tell_each_other_their_addresses() {
    let source = TempDir::new().unwrap();
    fs::write(source.path().join("f"), "x").unwrap();
    let manifest = scan(&[source.path().join("f")]).unwrap();
    let dest = TempDir::new().unwrap();
    let claimed = vec!["10.0.0.1:1".to_owned(), "evil.example:1".to_owned()];

    let (sender_learnt, receiver_learnt) = run(async {
        let (near, far) = duplex(1 << 16);
        let receiver = async {
            let incoming = offer_from(far).await.unwrap();
            let learnt = incoming.offer().addresses.clone();
            let mine = vec!["10.0.0.2:2".to_owned()];
            incoming
                .accept(dest.path(), mine, None, |_| {})
                .await
                .unwrap();
            learnt
        };
        let sent = send(near, "test", &manifest, claimed, |_| {});
        let (sent, learnt) = tokio::join!(sent, receiver);
        (sent.unwrap(), learnt)
    });
    assert_eq!(sender_learnt, ["10.0.0.2:2"]);
    // Only literal addresses are kept.
    assert_eq!(receiver_learnt.unwrap(), ["10.0.0.1:1"]);
}

// Resuming. The sender is cut off after a number of bytes by a relay.

const PAIRED: Fingerprint = Fingerprint([7; 32]);

/// Sends `sources`, letting only `limit` bytes reach the receiver. Returns the
/// bytes the receiver had when the transfer began, and whether it completed.
fn attempt(sources: &[PathBuf], dest: &Path, limit: u64) -> (u64, bool) {
    let manifest = scan(sources).unwrap();
    run(async {
        let (near, relay_near) = duplex(64 * 1024);
        let (relay_far, far) = duplex(64 * 1024);
        let relay = async {
            let (from_sender, mut to_sender) = tokio::io::split(relay_near);
            let (mut from_receiver, mut to_receiver) = tokio::io::split(relay_far);
            let mut limited = from_sender.take(limit);
            let forward = async {
                let _ = tokio::io::copy(&mut limited, &mut to_receiver).await;
                let _ = to_receiver.shutdown().await;
            };
            let back = tokio::io::copy(&mut from_receiver, &mut to_sender);
            tokio::select! {
                _ = forward => {}
                _ = back => {}
            }
        };
        let first = std::cell::Cell::new(None);
        let receiver = async {
            let incoming = offer_from(far).await?;
            incoming
                .accept(dest, Vec::new(), Some(PAIRED), |p| {
                    first.set(first.get().or(Some(p.bytes)));
                })
                .await
        };
        let sent_first = std::cell::Cell::new(None);
        let sender = send(near, "test", &manifest, Vec::new(), |p| {
            sent_first.set(sent_first.get().or(Some(p.bytes)));
        });
        let (sent, received, ()) = tokio::join!(sender, receiver, relay);
        if sent.is_ok() {
            // Both sides agree on where the transfer began.
            assert_eq!(sent_first.get(), first.get());
        }
        (first.get().unwrap_or(0), received.is_ok())
    })
}

fn pattern(len: usize, seed: u8) -> Vec<u8> {
    (0..len).map(|i| (i % 251) as u8 ^ seed).collect()
}

/// A folder of three files, the middle one large.
fn three_files() -> (TempDir, PathBuf) {
    let source = TempDir::new().unwrap();
    let root = source.path().join("set");
    fs::create_dir_all(root.join("sub")).unwrap();
    fs::write(root.join("a"), pattern(100_000, 1)).unwrap();
    fs::write(root.join("b"), pattern(3_000_000, 2)).unwrap();
    fs::write(root.join("sub/c"), pattern(10_000, 3)).unwrap();
    (source, root)
}

#[test]
fn resumes_where_it_stopped() {
    let (source, root) = three_files();
    let dest = TempDir::new().unwrap();
    let sources = [root];

    assert_eq!(attempt(&sources, dest.path(), 1_500_000), (0, false));
    let (had, done) = attempt(&sources, dest.path(), u64::MAX);
    assert!(done);
    assert!(had > 1_000_000, "{had}");
    // Identical, and no staging folder is left.
    assert_eq!(tree(dest.path()), tree(source.path()));
}

#[test]
fn survives_being_cut_off_again_and_again() {
    let (source, root) = three_files();
    let dest = TempDir::new().unwrap();
    let sources = [root];

    // Including cuts before the half done file is even continued.
    for limit in [700_000, 200, 600_000, 10, 1_000_000] {
        assert!(!attempt(&sources, dest.path(), limit).1, "{limit}");
    }
    assert!(attempt(&sources, dest.path(), u64::MAX).1);
    assert_eq!(tree(dest.path()), tree(source.path()));
}

#[test]
fn restarts_a_file_whose_beginning_changed() {
    let (source, root) = three_files();
    let dest = TempDir::new().unwrap();
    let b = root.join("b");
    let modified = fs::metadata(&b).unwrap().modified().unwrap();
    let sources = [root];

    assert!(!attempt(&sources, dest.path(), 1_500_000).1);
    // Same size and time, so the transfer is recognised; other contents.
    fs::write(&b, pattern(3_000_000, 9)).unwrap();
    let file = fs::File::options().write(true).open(&b).unwrap();
    file.set_modified(modified).unwrap();

    assert!(attempt(&sources, dest.path(), u64::MAX).1);
    assert_eq!(tree(dest.path()), tree(source.path()));
}

#[test]
fn removes_only_old_partial_folders() {
    let (_source, root) = three_files();
    let dest = TempDir::new().unwrap();
    fs::create_dir(dest.path().join("mine")).unwrap();
    assert!(!attempt(&[root], dest.path(), 1_000_000).1);
    assert_eq!(fs::read_dir(dest.path()).unwrap().count(), 2);

    remove_stale_partials(dest.path(), Duration::from_secs(3600)).unwrap();
    assert_eq!(fs::read_dir(dest.path()).unwrap().count(), 2);
    std::thread::sleep(Duration::from_millis(20));
    remove_stale_partials(dest.path(), Duration::from_millis(1)).unwrap();
    assert_eq!(fs::read_dir(dest.path()).unwrap().count(), 1);
    assert!(dest.path().join("mine").is_dir());
}

/// Sends `text`; the receiver takes it or not.
fn exchange_text(text: &str, take: bool) -> (Result<(), Error>, Option<String>) {
    run(async {
        let (near, far) = duplex(1 << 16);
        let receiver = async {
            let Ok(Request::Text(incoming)) = receive_request(far).await else {
                return None;
            };
            assert_eq!(incoming.sender(), "test");
            if take {
                Some(incoming.accept().await)
            } else {
                incoming.decline("no thanks").await.unwrap();
                None
            }
        };
        tokio::join!(send_text(near, "test", text), receiver)
    })
}

#[test]
fn text_arrives_exactly() {
    let text = "https://example.org/?q=1\n\tsecond line è";
    let (sent, got) = exchange_text(text, true);
    sent.unwrap();
    assert_eq!(got.unwrap(), text);

    let (sent, _) = exchange_text("x", false);
    assert!(matches!(sent, Err(Error::Declined(_))));
}

#[test]
fn text_has_a_limit() {
    let (sent, got) = exchange_text(&"a".repeat(32 * 1024), true);
    sent.unwrap();
    assert_eq!(got.unwrap().len(), 32 * 1024);
    let (sent, got) = exchange_text(&"a".repeat(32 * 1024 + 1), true);
    assert!(matches!(sent, Err(Error::Source(_))));
    assert!(got.is_none());
}
