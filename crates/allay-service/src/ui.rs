//! What the service needs from the screen around it: asking, telling, showing.

use std::time::{Duration, Instant};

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

/// What the tray shows.
#[derive(Debug, Clone, Default)]
pub struct Snapshot {
    /// Where files are stored.
    pub folder: String,
    /// Until when unpaired devices may ask.
    pub visible_until: Option<Instant>,
    /// What waits for an answer.
    pub waiting: Vec<Pending>,
    /// Received text still at hand, the newest first.
    pub texts: Vec<ReceivedText>,
    /// Files on their way.
    pub transfers: Vec<Transfer>,
}

/// Files being sent or received.
#[derive(Debug, Clone)]
pub struct Transfer {
    /// Whether they are coming here.
    pub incoming: bool,
    /// The other device.
    pub peer: String,
    /// Bytes moved so far.
    pub bytes: u64,
    /// Bytes in all.
    pub total: u64,
}

impl Transfer {
    /// How far it has got, from 0 to 100.
    pub fn percent(&self) -> u8 {
        percent(self.bytes, self.total)
    }
}

/// How far `bytes` of `total` is, from 0 to 100.
pub fn percent(bytes: u64, total: u64) -> u8 {
    let done = u128::from(bytes) * 100;
    done.checked_div(u128::from(total)).unwrap_or(0).min(100) as u8
}

/// Received text that can be copied.
#[derive(Debug, Clone)]
pub struct ReceivedText {
    /// The number it is chosen by.
    pub text: u32,
    /// Who sent it and how it begins.
    pub title: String,
    /// Whether it is a web link, which can be opened.
    pub link: bool,
}

/// A request waiting for an answer.
#[derive(Debug, Clone)]
pub struct Pending {
    /// The number it is answered with.
    pub request: u32,
    /// Who asks for what, in a few words.
    pub title: String,
    /// More to read before deciding.
    pub details: Vec<String>,
}

/// The platform's screen: notifications and whatever shows the state. The
/// service tells it what happens and it tells the service what the user chose,
/// through a channel of [`Choice`] that the caller owns.
///
/// Nothing here may make the caller wait.
pub trait Ui {
    /// Asks whether to accept a request, for `open_for`.
    fn ask(&self, request: u32, body: String, open_for: Duration);
    /// Takes back a question that was answered or timed out.
    fn withdraw(&self, request: u32);
    /// Announces received text, with Copy and, if it is a web link, Open.
    fn text(&self, text: u32, body: String, link: Option<String>);
    /// Takes back the announcement of a text that is no longer kept.
    fn forget(&self, text: u32);
    /// Tells the user something. The summary is fixed text, never a peer's.
    fn tell(&self, summary: &'static str, body: String);
    /// Shows what the service is doing, after any change.
    fn show(&self, snapshot: Snapshot);
    /// Puts the text on the clipboard.
    fn copy(&self, text: String) -> impl Future<Output = Result<(), String>>;
    /// Opens the web link.
    fn open(&self, link: String) -> impl Future<Output = Result<(), String>>;
    /// The announcement changed: what to announce on the network now. For
    /// platforms that announce through the system, such as Android.
    fn announced(&self, _properties: &[(String, String)]) {}
    /// Whether what the service prints is kept in a log, where the words of a
    /// message do not belong.
    fn logs_output(&self) -> bool {
        false
    }
}
