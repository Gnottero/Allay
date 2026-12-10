//! `allay history`, and what goes into it.

use std::io::{self, ErrorKind, Write};

pub use allay_service::{Peer, record};

use crate::Failure;
use crate::local;
use allay_service::history_line;

/// How many entries are shown unless all are asked for.
const SHOWN: usize = 20;

/// Prints the latest entries, the newest last, next to the prompt.
pub fn show(all: bool) -> Result<(), Failure> {
    let entries = local::open()?.store.history()?;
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
        match writeln!(out, "{time}  {}", history_line(entry)) {
            // Piped into something that has seen enough.
            Err(e) if e.kind() == ErrorKind::BrokenPipe => break,
            written => written?,
        }
    }
    Ok(())
}
