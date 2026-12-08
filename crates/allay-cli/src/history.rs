//! `allay history`, and what goes into it.

use std::io::{self, ErrorKind, Write};

use allay_core::{Content, Direction, Entry, displayable};
use allay_net::Fingerprint;

use crate::Failure;
use crate::local::Local;
use crate::progress::{count, size};

/// How many entries are shown unless all are asked for.
const SHOWN: usize = 20;

/// The other side of a transfer, as it will be remembered.
#[derive(Clone)]
pub struct Peer {
    name: String,
    paired: bool,
}

impl Peer {
    /// A paired device by its name; any other by where it was and its key,
    /// never by what it calls itself.
    pub fn new(paired: Option<&str>, address: &str, key: Fingerprint) -> Self {
        match paired {
            Some(name) => Self {
                name: name.to_owned(),
                paired: true,
            },
            None => Self {
                name: format!("{address}, {:.16}", key.to_string()),
                paired: false,
            },
        }
    }
}

/// Remembers a transfer. Not being able to is reported and nothing more: the
/// transfer itself is what matters.
pub fn record(
    local: &Local,
    direction: Direction,
    peer: &Peer,
    content: Content,
    error: Option<String>,
) {
    let mut entry = Entry::now(direction, peer.name.clone(), peer.paired, content);
    entry.error = error;
    if let Err(error) = local.store.record(&entry) {
        eprintln!("cannot record this in the history: {error}");
    }
}

/// Prints the latest entries, the newest last, next to the prompt.
pub fn show(all: bool) -> Result<(), Failure> {
    let entries = Local::open()?.store.history()?;
    let skip = match all {
        true => 0,
        false => entries.len().saturating_sub(SHOWN),
    };
    let shown = &entries[skip..];
    let times: Vec<u64> = shown.iter().map(|entry| entry.time).collect();
    let mut out = io::stdout().lock();
    if shown.is_empty() {
        writeln!(out, "Nothing sent or received yet")?;
    }
    for (entry, time) in shown.iter().zip(allay_linux::local_times(&times)) {
        match writeln!(out, "{time}  {}", described(entry)) {
            // Piped into something that has seen enough.
            Err(e) if e.kind() == ErrorKind::BrokenPipe => break,
            written => written?,
        }
    }
    Ok(())
}

fn described(entry: &Entry) -> String {
    let way = match (entry.direction, &entry.error) {
        (Direction::Sent, None) => "sent to",
        (Direction::Received, None) => "received from",
        (Direction::Sent, Some(_)) => "failed to send to",
        (Direction::Received, Some(_)) => "failed to receive from",
    };
    let unpaired = if entry.paired { "" } else { "unpaired " };
    let mut line = format!("{way} {unpaired}{}: ", entry.peer);
    match &entry.content {
        Content::Text { bytes } => line += &format!("text, {}", size(*bytes)),
        Content::Files {
            files,
            bytes,
            names,
            folder,
        } => {
            line += &format!("{}, {}: {names}", count(*files, "file"), size(*bytes));
            if let Some(folder) = folder {
                line += &format!(" (in {folder})");
            }
        }
    }
    if let Some(error) = &entry.error {
        line += &format!(" [{error}]");
    }
    // Names and reasons can come from the other side: one entry, one line.
    displayable(&line).replace(['\n', '\t'], " ")
}
