//! What goes into the history.

use allay_core::{Content, Direction, Entry};
use allay_net::Fingerprint;

use crate::Local;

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
