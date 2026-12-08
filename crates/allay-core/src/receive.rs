//! The receiving side.

use std::collections::HashSet;
use std::io;
use std::path::{Path, PathBuf};
use std::time::{Duration, UNIX_EPOCH};

use allay_proto::{Fingerprint, FrameKind, MAX_TEXT_LEN, Message, Offer, RelPath, Resume};
use tokio::fs::OpenOptions;
use tokio::io::{AsyncRead, AsyncWrite, AsyncWriteExt, ReadHalf, WriteHalf};

use crate::send::printable;
use crate::staging::{Kept, Staging};
use crate::text::IncomingText;
use crate::wire::{Reader, Writer};
use crate::{Error, IDLE_TIMEOUT, Progress, socket_addresses, told};

/// How long a new connection has to make its offer.
const OFFER_TIMEOUT: Duration = Duration::from_secs(10);

/// An offer waiting for an answer.
pub struct Incoming<S> {
    reader: Reader<ReadHalf<S>>,
    writer: Writer<WriteHalf<S>>,
    offer: Offer,
}

/// What a new connection asks for.
pub enum Request<S> {
    /// To send files.
    Files(Incoming<S>),
    /// To send text.
    Text(IncomingText<S>),
}

/// Reads the request from a new connection.
pub async fn receive_request<S>(stream: S) -> Result<Request<S>, Error>
where
    S: AsyncRead + AsyncWrite + Unpin,
{
    let (input, output) = tokio::io::split(stream);
    let mut reader = Reader::new(input);
    let writer = Writer::new(output);
    let mut offer = match reader.message(OFFER_TIMEOUT).await? {
        Message::Offer(offer) => offer,
        Message::Text { sender, text } if text.len() <= MAX_TEXT_LEN => {
            let sender = short_name(&sender);
            return Ok(Request::Text(IncomingText {
                reader,
                writer,
                sender,
                text,
            }));
        }
        _ => return Err(Error::Protocol("expected an offer".into())),
    };

    // These are shown to the user before deciding.
    offer.sender = short_name(&offer.sender);
    offer.addresses = told(socket_addresses(offer.addresses.take()));
    for name in &offer.names {
        if name.contains('/') || RelPath::parse(name).is_err() {
            return Err(Error::Protocol("invalid name in offer".into()));
        }
    }

    Ok(Request::Files(Incoming {
        reader,
        writer,
        offer,
    }))
}

fn short_name(name: &str) -> String {
    printable(name).chars().take(64).collect()
}

impl<S: AsyncRead + AsyncWrite + Unpin> Incoming<S> {
    /// What the sender wants to transfer.
    pub fn offer(&self) -> &Offer {
        &self.offer
    }

    /// Refuses the offer.
    pub async fn decline(mut self, reason: &str) -> Result<(), Error> {
        let reason = reason.to_owned();
        self.writer.message(&Message::Decline { reason }).await?;
        self.writer.close().await?;
        self.reader.drain().await;
        Ok(())
    }

    /// Accepts the offer and stores it in the folder `dest`.
    ///
    /// Nothing in `dest` is overwritten: items whose name is taken are renamed.
    /// Files appear there only once the whole transfer has succeeded. Returns
    /// the paths of the new top-level items. `addresses` are where this device can
    /// be reached, to tell a paired sender; leave empty for any other.
    ///
    /// With `resume_for`, the sender's key, an interrupted transfer is kept and
    /// continued when the same items are offered again. Give it only for paired
    /// senders.
    pub async fn accept(
        mut self,
        dest: &Path,
        addresses: Vec<String>,
        resume_for: Option<Fingerprint>,
        progress: impl FnMut(Progress),
    ) -> Result<Vec<PathBuf>, Error> {
        match self.store(dest, addresses, resume_for, progress).await {
            Ok(paths) => {
                // The files are stored; losing this message does not undo that.
                let _ = self.finish(&Message::Complete).await;
                Ok(paths)
            }
            Err(error) => {
                let reason = error.public_reason();
                let _ = self.finish(&Message::Failed { reason }).await;
                self.reader.drain().await;
                Err(error)
            }
        }
    }

    async fn finish(&mut self, message: &Message) -> Result<(), Error> {
        self.writer.message(message).await?;
        self.writer.close().await
    }

    async fn store(
        &mut self,
        dest: &Path,
        addresses: Vec<String>,
        resume_for: Option<Fingerprint>,
        progress: impl FnMut(Progress),
    ) -> Result<Vec<PathBuf>, Error> {
        let (mut staging, mut kept) = match (resume_for, &self.offer.id) {
            (Some(sender), Some(id)) => Staging::resumable(dest, sender, id)?,
            _ => (Staging::fresh(dest)?, Kept::default()),
        };
        // The identifier is the sender's word, so check it against the offer.
        if kept.files > self.offer.files
            || kept.dirs > self.offer.dirs
            || kept.bytes > self.offer.bytes
        {
            staging.discard();
            return Err(Error::Protocol(
                "the offer does not match what was kept".into(),
            ));
        }

        let result = self
            .write(&mut staging, &mut kept, dest, addresses, progress)
            .await;
        match result {
            Ok(()) => Ok(staging.publish(dest)?),
            Err(error) => {
                // A broken connection can be picked up later; bad data cannot.
                if matches!(error, Error::Protocol(_) | Error::Corrupted(_)) {
                    staging.discard();
                }
                Err(error)
            }
        }
    }

    /// Accepts, then writes what arrives into `staging`.
    async fn write(
        &mut self,
        staging: &mut Staging,
        kept: &mut Kept,
        dest: &Path,
        addresses: Vec<String>,
        mut progress: impl FnMut(Progress),
    ) -> Result<(), Error> {
        let offer = &self.offer;
        let mut partial = kept.partial.take();
        let already = kept.bytes + partial.as_ref().map_or(0, |p| p.len);
        let space = rustix::fs::statvfs(dest).map_err(io::Error::from)?;
        let free = space.f_bavail.saturating_mul(space.f_frsize);
        let needed = offer.bytes.saturating_sub(already);
        if needed > free {
            return Err(Error::NoSpace { needed, free });
        }

        let resume = Some(Resume {
            items: kept.items,
            offset: partial.as_ref().map_or(0, |p| p.len),
            hash: partial
                .as_ref()
                .map_or([0; 32], |p| *p.hasher.finalize().as_bytes()),
        })
        .filter(|resume| resume.items > 0 || resume.offset > 0);
        let addresses = told(addresses);
        self.writer
            .message(&Message::Accept { addresses, resume })
            .await?;
        self.writer.flush().await?;

        let mut done = Progress {
            bytes: kept.bytes,
            total_bytes: offer.bytes,
            files: kept.files,
            total_files: offer.files,
        };
        let mut dirs = kept.dirs;
        let items = staging.items();
        let offered: HashSet<&str> = offer.names.iter().map(String::as_str).collect();

        loop {
            let message = self.reader.message(IDLE_TIMEOUT).await?;
            // The half written file, if any, must be what comes first.
            let half = partial.take();
            if let Some(half) = &half
                && !matches!(&message, Message::File { path, size, .. }
                    if *path == half.path && *size == half.size)
            {
                return Err(Error::Protocol("did not continue where asked".into()));
            }

            match message {
                Message::Dir { path } => {
                    dirs += 1;
                    if dirs > offer.dirs {
                        return Err(Error::Protocol("more folders than offered".into()));
                    }
                    let path = offered_path(&path, &offered)?;
                    staging.record(path.as_str(), None)?;
                    tokio::fs::create_dir_all(items.join(path.as_str())).await?;
                }
                Message::File {
                    path,
                    size,
                    mtime,
                    offset,
                } => {
                    if done.files >= offer.files || size > offer.bytes - done.bytes {
                        return Err(Error::Protocol("more files than offered".into()));
                    }
                    let path = offered_path(&path, &offered)?;
                    let target = items.join(path.as_str());
                    if let Some(parent) = target.parent() {
                        tokio::fs::create_dir_all(parent).await?;
                    }

                    let start = offset.unwrap_or(0);
                    let mut open = OpenOptions::new();
                    open.write(true);
                    let mut hasher = blake3::Hasher::new();
                    let continuing = half.is_some();
                    match half {
                        Some(half) if start == half.len => {
                            open.append(true);
                            hasher = half.hasher;
                        }
                        // The sender's file changed: begin it again.
                        Some(_) if start == 0 => {
                            open.truncate(true);
                        }
                        None if start == 0 => {
                            open.create_new(true);
                        }
                        _ => return Err(Error::Protocol("unexpected offset".into())),
                    }
                    // A half done file is in the journal already.
                    if !continuing {
                        staging.record(path.as_str(), Some(size))?;
                    }
                    let mut file = open.open(&target).await?;

                    done.bytes += start;
                    progress(done);
                    let mut left = size - start;
                    while left > 0 {
                        let (kind, data) = self.reader.frame(IDLE_TIMEOUT).await?;
                        let len = data.len() as u64;
                        if kind != FrameKind::Data || len == 0 || len > left {
                            return Err(Error::Protocol("bad file contents".into()));
                        }
                        hasher.update(data);
                        file.write_all(data).await?;
                        left -= len;
                        done.bytes += len;
                        progress(done);
                    }
                    file.flush().await?;

                    let Message::FileEnd { hash } = self.reader.message(IDLE_TIMEOUT).await? else {
                        return Err(Error::Protocol("expected the end of a file".into()));
                    };
                    if hasher.finalize() != blake3::Hash::from_bytes(hash) {
                        return Err(Error::Corrupted(path.as_str().to_owned()));
                    }
                    let modified =
                        mtime.and_then(|s| UNIX_EPOCH.checked_add(Duration::from_secs(s)));
                    if let Some(modified) = modified {
                        // Not every filesystem allows this; the contents matter more.
                        let _ = file.into_std().await.set_modified(modified);
                    }
                    done.files += 1;
                    progress(done);
                }
                Message::Done => break,
                _ => return Err(Error::Protocol("unexpected message".into())),
            }
        }

        if done.files != offer.files || done.bytes != offer.bytes || dirs != offer.dirs {
            return Err(Error::Protocol("less was sent than offered".into()));
        }
        Ok(())
    }
}

/// Validates a path and checks that it lies under a name the user was shown.
fn offered_path(path: &str, offered: &HashSet<&str>) -> Result<RelPath, Error> {
    let path = RelPath::parse(path)?;
    let top = path.as_str().split('/').next().unwrap_or_default();
    if !offered.contains(top) {
        return Err(Error::Protocol("an item that was not offered".into()));
    }
    Ok(path)
}
