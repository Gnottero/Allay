//! Working out what to send.

use std::collections::HashSet;
use std::fs::{self, Metadata};
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

use allay_proto::RelPath;

use crate::Error;

#[derive(Debug)]
pub(crate) enum Kind {
    Dir,
    File { size: u64, mtime: Option<u64> },
}

#[derive(Debug)]
pub(crate) struct Item {
    pub(crate) source: PathBuf,
    pub(crate) path: RelPath,
    pub(crate) kind: Kind,
}

/// Something inside a folder that will not be sent.
#[derive(Debug)]
pub struct Skipped {
    /// Where it is.
    pub path: PathBuf,
    /// Why it is left out.
    pub reason: String,
}

/// The files and folders making up one transfer.
#[derive(Debug, Default)]
pub struct Manifest {
    pub(crate) items: Vec<Item>,
    pub(crate) names: Vec<String>,
    /// Number of files.
    pub files: u64,
    /// Number of folders.
    pub dirs: u64,
    /// Total size of the files.
    pub bytes: u64,
    /// Hash of every item's path, size and time.
    pub(crate) id: [u8; 32],
    /// Entries left out, to report to the user.
    pub skipped: Vec<Skipped>,
}

/// Lists everything under `sources`.
///
/// A symbolic link named directly is followed. Links found inside folders are
/// skipped, as are special files and names the protocol cannot carry.
pub fn scan(sources: &[PathBuf]) -> Result<Manifest, Error> {
    let named = sources
        .iter()
        .map(|source| {
            let context = |e| Error::Source(format!("{}: {e}", source.display()));
            Ok((source.clone(), root_name(source).map_err(context)?))
        })
        .collect::<Result<Vec<_>, Error>>()?;
    scan_named(&named)
}

/// Like [`scan`], but each source is sent under the name given with it rather
/// than its own: an Android app reads shared files through `/proc/self/fd/N`.
pub fn scan_named(sources: &[(PathBuf, String)]) -> Result<Manifest, Error> {
    let mut manifest = Manifest::default();
    let mut roots = HashSet::new();

    for (source, name) in sources {
        let context = |e| Error::Source(format!("{}: {e}", source.display()));
        let name = name.clone();
        let path = RelPath::parse(&name)
            .map_err(|e| Error::Source(format!("{}: {e}", source.display())))?;
        if !roots.insert(name.clone()) {
            return Err(Error::Source(format!("two items are both called {name:?}")));
        }
        let meta = fs::metadata(source).map_err(context)?;
        if !meta.is_dir() && !meta.is_file() {
            return Err(Error::Source(format!(
                "{}: not a file or folder",
                source.display()
            )));
        }
        manifest.names.push(name);
        manifest.add(source.clone(), path, &meta)?;
    }

    if manifest.items.is_empty() {
        return Err(Error::Source("nothing to send".into()));
    }
    manifest.id = identify(&manifest.items);
    Ok(manifest)
}

fn identify(items: &[Item]) -> [u8; 32] {
    let mut hasher = blake3::Hasher::new_derive_key("allay 1 transfer id");
    for item in items {
        // Paths hold no NUL, so it separates them unambiguously.
        hasher.update(item.path.as_str().as_bytes()).update(&[0]);
        let (kind, size, mtime) = match item.kind {
            Kind::Dir => (0, 0, None),
            Kind::File { size, mtime } => (1, size, mtime),
        };
        hasher.update(&[kind]);
        hasher.update(&size.to_be_bytes());
        hasher.update(&mtime.unwrap_or(u64::MAX).to_be_bytes());
    }
    *hasher.finalize().as_bytes()
}

fn root_name(source: &Path) -> std::io::Result<String> {
    let name = match source.file_name() {
        Some(name) => name.to_owned(),
        // `.` and `..` have no name until resolved.
        None => fs::canonicalize(source)?
            .file_name()
            .ok_or_else(|| std::io::Error::other("cannot send the filesystem root"))?
            .to_owned(),
    };
    name.into_string()
        .map_err(|_| std::io::Error::other("name is not valid UTF-8"))
}

impl Manifest {
    /// The names of the top-level items.
    pub fn names(&self) -> &[String] {
        &self.names
    }

    /// Adds `source` and, for a folder, everything below it.
    fn add(&mut self, source: PathBuf, path: RelPath, meta: &Metadata) -> Result<(), Error> {
        let mut pending = vec![(source, path, meta.clone())];

        while let Some((source, path, meta)) = pending.pop() {
            if meta.is_file() {
                let mtime = meta
                    .modified()
                    .ok()
                    .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                    .map(|d| d.as_secs());
                let size = meta.len();
                self.files += 1;
                self.bytes += size;
                self.items.push(Item {
                    source,
                    path,
                    kind: Kind::File { size, mtime },
                });
                continue;
            }

            let context = |e| Error::Source(format!("{}: {e}", source.display()));
            let mut entries = fs::read_dir(&source)
                .map_err(context)?
                .collect::<Result<Vec<_>, _>>()
                .map_err(context)?;
            // Reversed because `pending` is a stack.
            entries.sort_by_key(|entry| std::cmp::Reverse(entry.file_name()));

            for entry in entries {
                let child = entry.path();
                let Some(name) = entry.file_name().to_str().map(str::to_owned) else {
                    self.skip(child, "name is not valid UTF-8");
                    continue;
                };
                let relative = match RelPath::parse(&format!("{}/{name}", path.as_str())) {
                    Ok(relative) => relative,
                    Err(e) => {
                        self.skip(child, &e.to_string());
                        continue;
                    }
                };
                // Does not follow symbolic links.
                let meta = entry.metadata().map_err(context)?;
                if meta.is_dir() || meta.is_file() {
                    pending.push((child, relative, meta));
                } else if meta.is_symlink() {
                    self.skip(child, "symbolic link");
                } else {
                    self.skip(child, "not a file or folder");
                }
            }

            self.dirs += 1;
            self.items.push(Item {
                source,
                path,
                kind: Kind::Dir,
            });
        }
        Ok(())
    }

    fn skip(&mut self, path: PathBuf, reason: &str) {
        self.skipped.push(Skipped {
            path,
            reason: reason.to_owned(),
        });
    }
}
