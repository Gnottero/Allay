//! Linux desktop integration.

mod actions;
mod clock;
mod launcher;
mod notifications;
mod ring;
mod session;
mod tray;

pub use actions::{copy, open};
pub use allay_service::{Choice, Pending, ReceivedText, Snapshot, Transfer, percent};
pub use clock::local_times;
pub use launcher::{launcher, pick};
pub use notifications::Notifications;
pub use session::{Services, installed, services};
pub use tray::Tray;
