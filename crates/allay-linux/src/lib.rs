//! Linux desktop integration.

mod actions;
mod clock;
mod launcher;
mod notifications;
mod ring;
mod session;
mod tray;

pub use actions::{copy, open};
pub use clock::local_times;
pub use launcher::{launcher, pick};
pub use notifications::Notifications;
pub use session::{Services, installed, services};
pub use tray::{Pending, ReceivedText, Snapshot, Transfer, Tray};

/// Something the user chose, in a notification or in the tray menu.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Choice {
    /// Accept or Reject on the request with this number.
    Answer {
        /// The number the request was shown with.
        request: u32,
        /// Whether it was Accept.
        accept: bool,
    },
    /// The visibility switch.
    Visible(bool),
    /// Copy the received text with this number.
    Copy(u32),
    /// Open the link which that text is.
    Open(u32),
}
