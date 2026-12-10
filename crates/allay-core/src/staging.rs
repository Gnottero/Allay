//! Where a transfer is written before it is complete.
//!
//! A staging folder lies inside the destination and holds the items under
//! `items`. Everything is written into folders created by Allay itself, so
//! links already present in the destination can never redirect a write.
//!
//! A resumable one also keeps a journal naming each item as it is started.
//! Items arrive in order, so all but the last journalled are complete.

use std::ffi::OsStr;
use std::fs::{self, DirBuilder, File, OpenOptions};
use std::io::{self, Read, Write};
use std::os::unix::fs::DirBuilderExt;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use allay_proto::{Fingerprint, MAX_NAME_LEN, RelPath};
use minicbor::{Decode, Encode};
use rustix::fs::{CWD, FlockOperation, RenameFlags, flock, renameat_with};
use rustix::io::Errno;

const PREFIX: &str = ".allay-partial-";

/// One journalled item. A folder has no size.
#[derive(Debug, Encode, Decode)]
struct Record {
    #[n(0)]
    path: String,
    #[n(1)]
    size: Option<u64>,
}

/// The file that was being written when a transfer stopped.
pub(crate) struct Partial {
    pub(crate) path: String,
    pub(crate) size: u64,
    pub(crate) len: u64,
    /// Over the `len` bytes already there.
    pub(crate) hasher: blake3::Hasher,
}

/// What an earlier attempt left behind.
#[derive(Default)]
pub(crate) struct Kept {
    /// Items complete, counted from the first.
    pub(crate) items: u64,
    pub(crate) files: u64,
    pub(crate) dirs: u64,
    pub(crate) bytes: u64,
    pub(crate) partial: Option<Partial>,
}

/// A private folder holding a transfer in progress. Removed when dropped, unless
/// it is resumable and has not been discarded.
pub(crate) struct Staging {
    root: PathBuf,
    journal: Option<File>,
    keep: bool,
}

/// Folders in use by this process where `flock` does not work, as in Android's
/// shared storage. Only the app writes there, so this process is enough to ask.
static HELD: Mutex<Vec<PathBuf>> = Mutex::new(Vec::new());

fn held() -> std::sync::MutexGuard<'static, Vec<PathBuf>> {
    HELD.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// Takes `root` for this process. False if it is already taken.
fn hold(root: &Path) -> bool {
    let mut held = held();
    let free = !held.iter().any(|other| other == root);
    if free {
        held.push(root.to_owned());
    }
    free
}

/// Locks `journal`, the one in `root`. False if another holds it.
fn lock(journal: &File, root: &Path) -> bool {
    match flock(journal, FlockOperation::NonBlockingLockExclusive) {
        Ok(()) => true,
        Err(Errno::NOSYS | Errno::OPNOTSUPP) => hold(root),
        Err(_) => false,
    }
}

/// Whether the folder with `journal` is in use, here or in another process.
fn in_use(journal: &File, root: &Path) -> bool {
    match flock(journal, FlockOperation::NonBlockingLockExclusive) {
        Ok(()) => false,
        Err(Errno::NOSYS | Errno::OPNOTSUPP) => held().iter().any(|other| other == root),
        Err(_) => true,
    }
}

fn private_dir(path: &Path) -> io::Result<()> {
    DirBuilder::new().mode(0o700).create(path)
}

impl Staging {
    /// A folder for a transfer that cannot be resumed.
    pub(crate) fn fresh(dest: &Path) -> io::Result<Self> {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| d.as_nanos());
        let name = format!(
            "{PREFIX}{}-{nanos}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        );
        let root = dest.join(name);
        private_dir(&root)?;
        let staging = Self {
            root,
            journal: None,
            keep: false,
        };
        DirBuilder::new().create(staging.items())?;
        Ok(staging)
    }

    /// The folder for transfer `id` from `sender`, with whatever it already
    /// holds. Falls back to a fresh one if another process is using it.
    pub(crate) fn resumable(
        dest: &Path,
        sender: Fingerprint,
        id: &[u8; 32],
    ) -> io::Result<(Self, Kept)> {
        let mut hasher = blake3::Hasher::new_derive_key("allay 1 staging folder");
        hasher.update(&sender.0).update(id);
        let root = dest.join(format!("{PREFIX}{}", &hasher.finalize().to_hex()[..32]));
        match private_dir(&root) {
            Err(e) if e.kind() != io::ErrorKind::AlreadyExists => return Err(e),
            _ => {}
        }
        // A link here would not be ours.
        if !root.symlink_metadata()?.is_dir() {
            return Ok((Self::fresh(dest)?, Kept::default()));
        }
        let journal = OpenOptions::new()
            .read(true)
            .append(true)
            .create(true)
            .open(root.join("journal"))?;
        if !lock(&journal, &root) {
            return Ok((Self::fresh(dest)?, Kept::default()));
        }
        let mut staging = Self {
            root,
            journal: Some(journal),
            keep: true,
        };
        match DirBuilder::new().create(staging.items()) {
            Err(e) if e.kind() != io::ErrorKind::AlreadyExists => return Err(e),
            _ => {}
        }
        let kept = staging.take_stock()?;
        Ok((staging, kept))
    }

    /// Where the items go.
    pub(crate) fn items(&self) -> PathBuf {
        self.root.join("items")
    }

    /// Notes that an item is about to be written.
    pub(crate) fn record(&mut self, path: &str, size: Option<u64>) -> io::Result<()> {
        let Some(journal) = &mut self.journal else {
            return Ok(());
        };
        let record = Record {
            path: path.to_owned(),
            size,
        };
        // Writing into a Vec cannot fail.
        journal.write_all(&minicbor::to_vec(record).expect("encoding to memory"))
    }

    /// Gives up on resuming: the contents cannot be trusted.
    pub(crate) fn discard(&mut self) {
        self.keep = false;
    }

    /// Works out how far an earlier attempt got, and trims the journal and the
    /// folder to the complete items.
    fn take_stock(&mut self) -> io::Result<Kept> {
        let bytes = fs::read(self.root.join("journal"))?;
        let mut decoder = minicbor::Decoder::new(&bytes);
        // A record cut short by a crash ends the list.
        let records: Vec<Record> = std::iter::from_fn(|| decoder.decode().ok()).collect();

        let mut kept = Kept::default();
        // What the journal will hold: the complete items and the half done one.
        let mut listed = Vec::new();
        let mut rest = records.into_iter().peekable();
        while let Some(record) = rest.next() {
            let Ok(path) = RelPath::parse(&record.path) else {
                break;
            };
            let target = self.items().join(path.as_str());
            let meta = target.symlink_metadata().ok();
            match record.size {
                None if meta.as_ref().is_some_and(|m| m.is_dir()) => kept.dirs += 1,
                // The last file may not have been verified yet.
                Some(size) if rest.peek().is_some() && is_file_of(&meta, size) => {
                    kept.files += 1;
                    kept.bytes += size;
                }
                Some(size) => {
                    if meta.is_some_and(|m| m.is_file() && m.len() <= size) {
                        kept.partial = Some(read_partial(&target, record.path.clone(), size)?);
                        // Stays listed, in case we are cut off again before
                        // it is continued.
                        listed.push(record);
                    } else {
                        let _ = fs::remove_file(&target);
                    }
                    break;
                }
                None => break,
            }
            kept.items += 1;
            listed.push(record);
        }

        // Anything written after the point we resume from is written again.
        for record in rest {
            if let (Ok(path), Some(_)) = (RelPath::parse(&record.path), record.size) {
                let _ = fs::remove_file(self.items().join(path.as_str()));
            }
        }
        if let Some(journal) = &mut self.journal {
            journal.set_len(0)?;
            for record in &listed {
                let bytes = minicbor::to_vec(record).expect("encoding to memory");
                journal.write_all(&bytes)?;
            }
        }
        Ok(kept)
    }

    /// Moves the finished items into `dest` and removes the folder.
    pub(crate) fn publish(mut self, dest: &Path) -> io::Result<Vec<PathBuf>> {
        let mut entries = fs::read_dir(self.items())?.collect::<Result<Vec<_>, _>>()?;
        entries.sort_by_key(|entry| entry.file_name());
        let moved = entries
            .into_iter()
            .map(|entry| move_without_replacing(&entry.path(), dest, &entry.file_name()))
            .collect::<io::Result<Vec<_>>>()?;
        self.keep = false;
        Ok(moved)
    }
}

impl Drop for Staging {
    fn drop(&mut self) {
        if !self.keep {
            let _ = fs::remove_dir_all(&self.root);
        }
        held().retain(|other| *other != self.root);
    }
}

fn is_file_of(meta: &Option<fs::Metadata>, size: u64) -> bool {
    meta.as_ref()
        .is_some_and(|m| m.is_file() && m.len() == size)
}

fn read_partial(target: &Path, path: String, size: u64) -> io::Result<Partial> {
    let mut file = File::open(target)?;
    let mut hasher = blake3::Hasher::new();
    let mut buf = vec![0; 256 * 1024];
    let mut len = 0;
    loop {
        let read = file.read(&mut buf)?;
        if read == 0 {
            return Ok(Partial {
                path,
                size,
                len,
                hasher,
            });
        }
        hasher.update(&buf[..read]);
        len += read as u64;
    }
}

/// Removes what unfinished transfers left in `dest` more than `age` ago.
pub fn remove_stale_partials(dest: &Path, age: Duration) -> io::Result<()> {
    for entry in fs::read_dir(dest)? {
        let entry = entry?;
        let ours = entry.file_name().to_string_lossy().starts_with(PREFIX);
        // Does not follow links.
        if !ours || !entry.file_type()?.is_dir() {
            continue;
        }
        let journal = File::open(entry.path().join("journal"));
        let touched = match &journal {
            Ok(journal) => journal.metadata()?.modified()?,
            Err(_) => entry.metadata()?.modified()?,
        };
        let in_use = journal
            .as_ref()
            .is_ok_and(|journal| in_use(journal, &entry.path()));
        if !in_use && touched.elapsed().is_ok_and(|elapsed| elapsed > age) {
            fs::remove_dir_all(entry.path())?;
        }
    }
    Ok(())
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

    #[test]
    fn holds_a_folder_once_without_flock() {
        let root = Path::new("/nowhere/.allay-partial-test");
        assert!(hold(root));
        assert!(!hold(root));
        held().retain(|other| other != root);
        assert!(hold(root));
        held().retain(|other| other != root);
    }
}
