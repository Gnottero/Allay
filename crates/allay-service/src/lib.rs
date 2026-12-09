//! What the Allay service does, whatever the platform around it: taking
//! connections, remembering devices and keeping the history. Each platform
//! supplies its own screen, folders and ways to be reached.

mod format;
mod history;
mod intake;
mod local;

pub use format::{count, size};
pub use history::{Peer, record};
pub use intake::*;
pub use local::Local;
