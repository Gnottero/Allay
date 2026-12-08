//! Linux desktop integration.

mod notifications;
mod tray;

pub use notifications::{Answer, Notifications};
pub use tray::{Choice, Pending, Snapshot, Tray};
