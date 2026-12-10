//! What the Allay service does, whatever the platform around it: taking
//! connections, remembering devices and keeping the history. Each platform
//! supplies its own screen, folders and ways to be reached.

mod engine;
mod format;
mod history;
mod intake;
mod local;
mod pair;
mod send;
mod ui;

pub use engine::{Engine, PairTalk, Tracked};
pub use format::{Meter, count, size};
pub use history::{Peer, history_line, record};
pub use intake::*;
pub use local::Local;
pub use pair::{Started, finish, remember, start};
pub use send::{Load, Outcome, Platform, Wanted, deliver, together};
pub use ui::{Choice, Pending, ReceivedText, Snapshot, Transfer, Ui, percent};

/// Errors only ever reach the user as text.
pub type Failure = Box<dyn std::error::Error>;
