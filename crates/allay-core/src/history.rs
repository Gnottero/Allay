//! What was sent and received, one JSON object per line.
//!
//! Only this program reads the file, so the reader understands no more than the
//! writer produces: flat objects of strings, whole numbers and booleans.

use std::collections::HashMap;
use std::fmt::Write as _;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::os::unix::fs::OpenOptionsExt;
use std::str::Chars;
use std::time::{SystemTime, UNIX_EPOCH};

use rustix::fs::{FlockOperation, flock};

use crate::Store;

const HISTORY: &str = "history";
/// The previous file, once the current one has grown full.
const OLDER: &str = "history.1";
const FULL: u64 = 1024 * 1024;

/// Which way something went.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Direction {
    /// From this device.
    Sent,
    /// To this device.
    Received,
}

/// What went. The contents of a text are deliberately not kept.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Content {
    /// Files and folders.
    Files {
        /// How many files.
        files: u64,
        /// Their size together.
        bytes: u64,
        /// The top-level names, in words.
        names: String,
        /// Where received files were stored.
        folder: Option<String>,
    },
    /// A snippet or a link.
    Text {
        /// Its length.
        bytes: u64,
    },
}

/// One transfer with one device.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    /// Seconds since 1970.
    pub time: u64,
    /// Which way it went.
    pub direction: Direction,
    /// A paired device's name, or else whatever identifies the other side
    /// without relying on what it calls itself.
    pub peer: String,
    /// Whether the other side was a paired device.
    pub paired: bool,
    /// What was transferred.
    pub content: Content,
    /// Why it failed, if it did.
    pub error: Option<String>,
}

impl Entry {
    /// A transfer that succeeded just now.
    pub fn now(direction: Direction, peer: String, paired: bool, content: Content) -> Self {
        let time = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |since| since.as_secs());
        Self {
            time,
            direction,
            peer,
            paired,
            content,
            error: None,
        }
    }

    fn line(&self) -> String {
        let mut line = format!("{{\"time\":{}", self.time);
        let direction = match self.direction {
            Direction::Sent => "sent",
            Direction::Received => "received",
        };
        field(&mut line, "direction", direction);
        field(&mut line, "peer", &self.peer);
        // Writing into a String cannot fail.
        let _ = write!(line, ",\"paired\":{}", self.paired);
        match &self.content {
            Content::Files {
                files,
                bytes,
                names,
                folder,
            } => {
                let _ = write!(line, ",\"files\":{files},\"bytes\":{bytes}");
                field(&mut line, "names", names);
                if let Some(folder) = folder {
                    field(&mut line, "folder", folder);
                }
            }
            Content::Text { bytes } => {
                let _ = write!(line, ",\"text_bytes\":{bytes}");
            }
        }
        if let Some(error) = &self.error {
            field(&mut line, "error", error);
        }
        line.push_str("}\n");
        line
    }

    /// `None` for a line that is damaged or not understood.
    fn parse(line: &str) -> Option<Self> {
        let mut fields = object(line)?;
        let number = |value: &String| value.parse::<u64>().ok();
        let content = match fields.get("text_bytes") {
            Some(bytes) => Content::Text {
                bytes: number(bytes)?,
            },
            None => Content::Files {
                files: number(fields.get("files")?)?,
                bytes: number(fields.get("bytes")?)?,
                names: fields.remove("names")?,
                folder: fields.remove("folder"),
            },
        };
        Some(Self {
            time: number(fields.get("time")?)?,
            direction: match fields.get("direction")?.as_str() {
                "sent" => Direction::Sent,
                "received" => Direction::Received,
                _ => return None,
            },
            peer: fields.remove("peer")?,
            paired: fields.get("paired")? == "true",
            content,
            error: fields.remove("error"),
        })
    }
}

/// Appends `,"name":"value"`.
fn field(line: &mut String, name: &str, value: &str) {
    let _ = write!(line, ",\"{name}\":\"");
    for c in value.chars() {
        match c {
            '"' => line.push_str("\\\""),
            '\\' => line.push_str("\\\\"),
            c if c < ' ' => {
                let _ = write!(line, "\\u{:04x}", u32::from(c));
            }
            c => line.push(c),
        }
    }
    line.push('"');
}

/// The fields of a flat object, with numbers and booleans as written.
fn object(line: &str) -> Option<HashMap<String, String>> {
    let mut chars = line.strip_prefix('{')?.strip_suffix('}')?.chars();
    let mut fields = HashMap::new();
    loop {
        if chars.next()? != '"' {
            return None;
        }
        let name = string(&mut chars)?;
        if chars.next()? != ':' {
            return None;
        }
        let rest = chars.as_str();
        let (value, more) = if rest.starts_with('"') {
            chars.next();
            let value = string(&mut chars)?;
            let more = match chars.next() {
                None => false,
                Some(',') => true,
                Some(_) => return None,
            };
            (value, more)
        } else {
            let (value, more) = match rest.split_once(',') {
                Some((value, after)) => {
                    chars = after.chars();
                    (value, true)
                }
                None => (rest, false),
            };
            (value.to_owned(), more)
        };
        fields.insert(name, value);
        if !more {
            return Some(fields);
        }
    }
}

/// The rest of a string whose opening quote has been read.
fn string(chars: &mut Chars) -> Option<String> {
    let mut value = String::new();
    loop {
        match chars.next()? {
            '"' => return Some(value),
            '\\' => match chars.next()? {
                'u' => {
                    let code: String = chars.take(4).collect();
                    let code = u32::from_str_radix(&code, 16).ok()?;
                    value.push(char::from_u32(code)?);
                }
                c @ ('"' | '\\') => value.push(c),
                _ => return None,
            },
            c => value.push(c),
        }
    }
}

impl Store {
    /// Adds an entry to the history.
    pub fn record(&self, entry: &Entry) -> io::Result<()> {
        let _lock = self.history_lock(FlockOperation::LockExclusive)?;
        let path = self.dir().join(HISTORY);
        if fs::metadata(&path).is_ok_and(|file| file.len() >= FULL) {
            fs::rename(&path, self.dir().join(OLDER))?;
        }
        let mut file = OpenOptions::new()
            .create(true)
            .read(true)
            .append(true)
            .mode(0o600)
            .open(&path)?;
        let mut line = entry.line();
        // A write cut short must not take the next entry with it.
        if file.metadata()?.len() > 0 {
            let mut last = [0];
            file.seek(SeekFrom::End(-1))?;
            file.read_exact(&mut last)?;
            if last != *b"\n" {
                line.insert(0, '\n');
            }
        }
        file.write_all(line.as_bytes())
    }

    /// Everything remembered, the oldest first.
    pub fn history(&self) -> io::Result<Vec<Entry>> {
        let _lock = self.history_lock(FlockOperation::LockShared)?;
        let mut entries = Vec::new();
        for name in [OLDER, HISTORY] {
            let bytes = match fs::read(self.dir().join(name)) {
                Ok(bytes) => bytes,
                Err(e) if e.kind() == io::ErrorKind::NotFound => continue,
                Err(e) => return Err(e),
            };
            let lines = bytes.split(|&byte| byte == b'\n');
            entries.extend(lines.filter_map(|line| Entry::parse(std::str::from_utf8(line).ok()?)));
        }
        Ok(entries)
    }

    /// Its own lock, so that appending never waits for the device list.
    fn history_lock(&self, how: FlockOperation) -> io::Result<File> {
        let file = OpenOptions::new()
            .create(true)
            .truncate(false)
            .write(true)
            .mode(0o600)
            .open(self.dir().join("history.lock"))?;
        flock(&file, how)?;
        Ok(file)
    }
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::PermissionsExt;

    use super::*;

    fn store() -> (tempfile::TempDir, Store) {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(dir.path()).unwrap();
        (dir, store)
    }

    fn entry(names: &str) -> Entry {
        let content = Content::Files {
            files: 2,
            bytes: 3,
            names: names.into(),
            folder: Some("/a, \"b\"".into()),
        };
        Entry::now(Direction::Received, "laptop".into(), true, content)
    }

    #[test]
    fn keeps_what_was_recorded() {
        let (dir, store) = store();
        assert_eq!(store.history().unwrap(), []);
        let mut text = Entry::now(
            Direction::Sent,
            "a\"b\\".into(),
            false,
            Content::Text { bytes: 7 },
        );
        text.error = Some("no,\"}:".into());
        let odd = entry("\"q\" \\u0041 \n\t\x1b\u{202e} è 日 }, {");
        store.record(&odd).unwrap();
        store.record(&text).unwrap();
        assert_eq!(store.history().unwrap(), [odd, text]);

        let file = dir.path().join(HISTORY);
        assert_eq!(fs::read_to_string(&file).unwrap().lines().count(), 2);
        let mode = fs::metadata(file).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600);
    }

    #[test]
    fn a_damaged_line_costs_only_itself() {
        let (dir, store) = store();
        store.record(&entry("first")).unwrap();
        let mut file = OpenOptions::new()
            .append(true)
            .open(dir.path().join(HISTORY))
            .unwrap();
        file.write_all(b"\xff\n{}\n{\"time\":1,\"peer\":\"cut")
            .unwrap();
        store.record(&entry("second")).unwrap();
        assert_eq!(store.history().unwrap().len(), 2);
    }

    #[test]
    fn a_full_file_is_set_aside() {
        let (dir, store) = store();
        let long = "n".repeat(FULL as usize);
        for names in [long.as_str(), "second", long.as_str(), "fourth"] {
            store.record(&entry(names)).unwrap();
        }
        // The first file has made way for the second.
        assert_eq!(store.history().unwrap().len(), 3);
        assert!(fs::metadata(dir.path().join(HISTORY)).unwrap().len() < FULL);
    }

    #[test]
    fn writers_do_not_mix_their_lines() {
        let (_dir, store) = store();
        std::thread::scope(|scope| {
            for _ in 0..4 {
                scope.spawn(|| {
                    for _ in 0..50 {
                        store.record(&entry(&"x".repeat(5000))).unwrap();
                    }
                });
            }
        });
        assert_eq!(store.history().unwrap().len(), 200);
    }
}
