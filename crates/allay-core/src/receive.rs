//! The receiving side.

use std::collections::HashSet;
use std::ffi::OsStr;
use std::fs::{self, DirBuilder};
use std::io;
use std::os::unix::fs::DirBuilderExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use allay_proto::{FrameKind, MAX_NAME_LEN, Message, Offer, RelPath};
use rustix::fs::{CWD, RenameFlags, renameat_with};
use rustix::io::Errno;
use tokio::fs::OpenOptions;
use tokio::io::{AsyncRead, AsyncWrite, AsyncWriteExt, ReadHalf, WriteHalf};

use crate::send::printable;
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

/// Reads the offer from a new connection.
pub async fn receive_offer<S>(stream: S) -> Result<Incoming<S>, Error>
where
    S: AsyncRead + AsyncWrite + Unpin,
{
    let (input, output) = tokio::io::split(stream);
    let mut reader = Reader::new(input);
    let Message::Offer(mut offer) = reader.message(OFFER_TIMEOUT).await? else {
        return Err(Error::Protocol("expected an offer".into()));
    };

    // These are shown to the user before deciding.
    offer.sender = printable(&offer.sender).chars().take(64).collect();
    offer.addresses = told(socket_addresses(offer.addresses.take()));
    for name in &offer.names {
        if name.contains('/') || RelPath::parse(name).is_err() {
            return Err(Error::Protocol("invalid name in offer".into()));
        }
    }

    Ok(Incoming {
        reader,
        writer: Writer::new(output),
        offer,
    })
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
    pub async fn accept(
        mut self,
        dest: &Path,
        addresses: Vec<String>,
        progress: impl FnMut(Progress),
    ) -> Result<Vec<PathBuf>, Error> {
        match self.store(dest, addresses, progress).await {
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
        mut progress: impl FnMut(Progress),
    ) -> Result<Vec<PathBuf>, Error> {
        let space = rustix::fs::statvfs(dest).map_err(io::Error::from)?;
        let free = space.f_bavail.saturating_mul(space.f_frsize);
        let offer = &self.offer;
        if offer.bytes > free {
            return Err(Error::NoSpace {
                needed: offer.bytes,
                free,
            });
        }

        // Everything is written inside a folder we have just created, so links
        // already present in `dest` can never redirect a write.
        let staging = Staging::create(dest)?;
        let addresses = told(addresses);
        self.writer.message(&Message::Accept { addresses }).await?;
        self.writer.flush().await?;

        let mut done = Progress {
            bytes: 0,
            total_bytes: offer.bytes,
            files: 0,
            total_files: offer.files,
        };
        let mut dirs = 0;
        let offered: HashSet<&str> = offer.names.iter().map(String::as_str).collect();

        loop {
            match self.reader.message(IDLE_TIMEOUT).await? {
                Message::Dir { path } => {
                    dirs += 1;
                    if dirs > offer.dirs {
                        return Err(Error::Protocol("more folders than offered".into()));
                    }
                    let path = offered_path(&path, &offered)?;
                    tokio::fs::create_dir_all(staging.0.join(path.as_str())).await?;
                }
                Message::File { path, size, mtime } => {
                    if done.files >= offer.files || size > offer.bytes - done.bytes {
                        return Err(Error::Protocol("more files than offered".into()));
                    }
                    let path = offered_path(&path, &offered)?;
                    let target = staging.0.join(path.as_str());
                    if let Some(parent) = target.parent() {
                        tokio::fs::create_dir_all(parent).await?;
                    }
                    let mut file = OpenOptions::new()
                        .write(true)
                        .create_new(true)
                        .open(&target)
                        .await?;

                    let mut hasher = blake3::Hasher::new();
                    let mut left = size;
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
        Ok(staging.publish(dest)?)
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

/// A private folder holding a transfer in progress, removed when dropped.
struct Staging(PathBuf);

impl Staging {
    fn create(dest: &Path) -> io::Result<Self> {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| d.as_nanos());
        let name = format!(
            ".allay-partial-{}-{nanos}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        );
        let path = dest.join(name);
        DirBuilder::new().mode(0o700).create(&path)?;
        Ok(Self(path))
    }

    /// Moves the finished items into `dest`.
    fn publish(&self, dest: &Path) -> io::Result<Vec<PathBuf>> {
        let mut entries = fs::read_dir(&self.0)?.collect::<Result<Vec<_>, _>>()?;
        entries.sort_by_key(|entry| entry.file_name());
        entries
            .into_iter()
            .map(|entry| move_without_replacing(&entry.path(), dest, &entry.file_name()))
            .collect()
    }
}

impl Drop for Staging {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// Moves `from` into `dest` as `name`, or as `name (1)` and so on if taken.
fn move_without_replacing(from: &Path, dest: &Path, name: &OsStr) -> io::Result<PathBuf> {
    let is_dir = from.is_dir();
    for attempt in 0..10_000 {
        let to = dest.join(numbered(&name.to_string_lossy(), attempt, is_dir));
        match renameat_with(CWD, from, CWD, &to, RenameFlags::NOREPLACE) {
            Ok(()) => return Ok(to),
            Err(Errno::EXIST) => {}
            // Some filesystems lack the flag, so check first instead.
            Err(Errno::INVAL | Errno::NOSYS | Errno::OPNOTSUPP) => {
                if to.symlink_metadata().is_err() {
                    fs::rename(from, &to)?;
                    return Ok(to);
                }
            }
            Err(e) => return Err(e.into()),
        }
    }
    Err(io::Error::other("too many items with the same name"))
}

/// `report.pdf` becomes `report (2).pdf`; folders keep their dots.
fn numbered(name: &str, number: u32, is_dir: bool) -> String {
    if number == 0 {
        return name.to_owned();
    }
    let dot = match name.rfind('.') {
        Some(dot) if !is_dir && dot > 0 && name.len() - dot <= 16 => dot,
        _ => name.len(),
    };
    let (stem, extension) = name.split_at(dot);
    let suffix = format!(" ({number}){extension}");
    let mut end = stem.len().min(MAX_NAME_LEN - suffix.len());
    while !stem.is_char_boundary(end) {
        end -= 1;
    }
    format!("{}{suffix}", &stem[..end])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbers_names() {
        assert_eq!(numbered("a.pdf", 0, false), "a.pdf");
        assert_eq!(numbered("a.pdf", 2, false), "a (2).pdf");
        assert_eq!(numbered(".env", 1, false), ".env (1)");
        assert_eq!(numbered("v1.2", 1, true), "v1.2 (1)");
        let long = "é".repeat(127);
        assert!(numbered(&long, 1, false).len() <= MAX_NAME_LEN);
    }
}
