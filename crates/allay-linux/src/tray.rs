//! The tray icon, a `StatusNotifierItem`: what the service is doing, what waits
//! for an answer, and the switch for being visible.
//!
//! Menu labels hold words chosen by peers and go through [`label`]. The title
//! and tooltip are our own text only, as some panels read markup there.

use std::time::{Duration, Instant};

use allay_core::displayable;
use ksni::menu::{CheckmarkItem, StandardItem, SubMenu};
use ksni::{MenuItem, Status, ToolTip, TrayMethods};
use tokio::sync::{mpsc, watch};
use tokio::task::JoinHandle;
use tokio::time::{sleep, timeout};

use crate::Choice;
use crate::ring::ring;

/// Characters of a menu entry that are shown.
const MAX_LABEL: usize = 70;
/// Choices that may wait to be taken; more are dropped.
const QUEUE: usize = 16;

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

fn percent(bytes: u64, total: u64) -> u8 {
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

/// The icon, updated without ever making the caller wait. Without a session bus
/// there is none; without a panel it appears when one starts.
#[derive(Default)]
pub struct Tray {
    task: Option<(watch::Sender<Snapshot>, JoinHandle<()>)>,
}

impl Tray {
    /// Puts up the icon in the background. Choices arrive on the returned
    /// channel.
    pub fn start(snapshot: Snapshot) -> (Self, mpsc::Receiver<Choice>) {
        let (updates, latest) = watch::channel(snapshot);
        let (choices, receiver) = mpsc::channel(QUEUE);
        let task = tokio::spawn(serve(latest, choices));
        let tray = Self {
            task: Some((updates, task)),
        };
        (tray, receiver)
    }

    /// No icon.
    pub fn off() -> (Self, mpsc::Receiver<Choice>) {
        (Self::default(), mpsc::channel(1).1)
    }

    /// Shows how things are now.
    pub fn show(&self, snapshot: Snapshot) {
        if let Some((updates, _)) = &self.task {
            let _ = updates.send(snapshot);
        }
    }

    /// Takes the icon away.
    pub async fn stop(self) {
        if let Some((updates, task)) = self.task {
            drop(updates);
            let _ = timeout(Duration::from_secs(2), task).await;
        }
    }
}

async fn serve(mut latest: watch::Receiver<Snapshot>, choices: mpsc::Sender<Choice>) {
    let icon = Icon {
        shown: latest.borrow_and_update().clone(),
        choices,
    };
    // The service may well start before the panel does.
    let handle = match icon.assume_sni_available(true).spawn().await {
        Ok(handle) => handle,
        Err(error) => return eprintln!("no tray icon: {error}"),
    };
    loop {
        // The minutes left are part of the menu.
        let tick = latest.borrow().visible_until.and_then(next_minute);
        tokio::select! {
            changed = latest.changed() => if changed.is_err() {
                break;
            },
            () = sleep(tick.unwrap_or_default()), if tick.is_some() => {}
        }
        let snapshot = latest.borrow_and_update().clone();
        handle.update(|icon| icon.shown = snapshot).await;
    }
    handle.shutdown().await;
}

struct Icon {
    shown: Snapshot,
    choices: mpsc::Sender<Choice>,
}

impl Icon {
    fn choose(&self, choice: Choice) {
        let _ = self.choices.try_send(choice);
    }

    /// How far all transfers together have got, while any are under way and
    /// nothing waits for an answer, which matters more.
    fn progress(&self) -> Option<u8> {
        let transfers = &self.shown.transfers;
        if transfers.is_empty() || !self.shown.waiting.is_empty() {
            return None;
        }
        let sum = |of: fn(&Transfer) -> u64| transfers.iter().map(of).sum();
        Some(percent(sum(|t| t.bytes), sum(|t| t.total)))
    }

    /// One line on what is going on.
    fn state(&self) -> String {
        if let Some(done) = self.progress() {
            let incoming = self.shown.transfers.iter().filter(|t| t.incoming).count();
            let doing = match incoming {
                0 => "Sending",
                n if n == self.shown.transfers.len() => "Receiving",
                _ => "Transferring",
            };
            return format!("{doing}, {done}%");
        }
        match self.shown.waiting.len() {
            0 if minutes_left(self.shown.visible_until).is_some() => {
                "Visible to unpaired devices".into()
            }
            0 => "Receiving from paired devices".into(),
            1 => "1 request waiting".into(),
            n => format!("{n} requests waiting"),
        }
    }

    fn received(received: &ReceivedText) -> MenuItem<Self> {
        let text = received.text;
        let mut submenu = vec![Self::button("Copy", Choice::Copy(text))];
        if received.link {
            submenu.push(Self::button("Open", Choice::Open(text)));
        }
        SubMenu {
            label: label(&received.title),
            submenu,
            ..Default::default()
        }
        .into()
    }

    fn button(words: &str, choice: Choice) -> MenuItem<Self> {
        StandardItem {
            label: words.into(),
            activate: Box::new(move |icon: &mut Self| icon.choose(choice)),
            ..Default::default()
        }
        .into()
    }

    /// A submenu, so that answering takes a second, deliberate click.
    fn request(pending: &Pending) -> MenuItem<Self> {
        let request = pending.request;
        let mut submenu: Vec<MenuItem<Self>> = pending.details.iter().map(|d| text(d)).collect();
        submenu.push(MenuItem::Separator);
        // Reject first, as in the notification.
        for (words, accept) in [("Reject", false), ("Accept", true)] {
            submenu.push(Self::button(words, Choice::Answer { request, accept }));
        }
        SubMenu {
            label: label(&pending.title),
            submenu,
            ..Default::default()
        }
        .into()
    }
}

impl ksni::Tray for Icon {
    // A click on the icon only ever opens the menu.
    const MENU_ON_ACTIVATE: bool = true;

    fn id(&self) -> String {
        "allay".into()
    }

    fn title(&self) -> String {
        "Allay".into()
    }

    fn status(&self) -> Status {
        if self.shown.waiting.is_empty() {
            Status::Active
        } else {
            Status::NeedsAttention
        }
    }

    // Not every panel acts on the status, so the icon changes as well.
    fn icon_name(&self) -> String {
        if !self.shown.waiting.is_empty() {
            "dialog-question".into()
        } else if self.progress().is_some() {
            // A name would be preferred over the drawing.
            String::new()
        } else {
            "document-send".into()
        }
    }

    fn icon_pixmap(&self) -> Vec<ksni::Icon> {
        let Some(done) = self.progress() else {
            return Vec::new();
        };
        [22, 44]
            .map(|size| ksni::Icon {
                width: size,
                height: size,
                data: ring(size as u32, done),
            })
            .into()
    }

    fn attention_icon_name(&self) -> String {
        "dialog-question".into()
    }

    fn tool_tip(&self) -> ToolTip {
        ToolTip {
            title: "Allay".into(),
            description: self.state(),
            ..Default::default()
        }
    }

    fn menu(&self) -> Vec<MenuItem<Self>> {
        let mut menu = vec![
            text(&self.state()),
            text(&format!("Saving into {}", self.shown.folder)),
            MenuItem::Separator,
        ];
        if !self.shown.transfers.is_empty() {
            menu.extend(self.shown.transfers.iter().map(|transfer| {
                let way = match transfer.incoming {
                    true => "Receiving from",
                    false => "Sending to",
                };
                text(&format!("{way} {}: {}%", transfer.peer, transfer.percent()))
            }));
            menu.push(MenuItem::Separator);
        }
        if !self.shown.waiting.is_empty() {
            menu.extend(self.shown.waiting.iter().map(Self::request));
            menu.push(MenuItem::Separator);
        }
        if !self.shown.texts.is_empty() {
            menu.push(text("Received text"));
            menu.extend(self.shown.texts.iter().map(Self::received));
            menu.push(MenuItem::Separator);
        }
        let left = minutes_left(self.shown.visible_until);
        let switch = match left {
            Some(minutes) => format!("Visible to unpaired devices ({minutes} min left)"),
            None => "Visible to unpaired devices for 10 minutes".into(),
        };
        let on = left.is_none();
        menu.push(
            CheckmarkItem {
                label: switch,
                checked: left.is_some(),
                activate: Box::new(move |icon: &mut Self| icon.choose(Choice::Visible(on))),
                ..Default::default()
            }
            .into(),
        );
        menu
    }
}

/// An entry that is only there to be read.
fn text(words: &str) -> MenuItem<Icon> {
    StandardItem {
        label: label(words),
        enabled: false,
        ..Default::default()
    }
    .into()
}

/// One line, cut when too long. A single `_` marks a keyboard shortcut in menus,
/// so each is doubled to be shown.
fn label(words: &str) -> String {
    let line = displayable(words).replace(['\n', '\t'], " ");
    let line = match line.char_indices().nth(MAX_LABEL) {
        Some((end, _)) => format!("{}…", &line[..end]),
        None => line,
    };
    line.replace('_', "__")
}

/// Whole minutes, rounded up, or `None` once the time has passed.
fn minutes_left(until: Option<Instant>) -> Option<u64> {
    let left = until?.checked_duration_since(Instant::now())?;
    (!left.is_zero()).then(|| left.as_secs_f64().div_euclid(60.0) as u64 + 1)
}

/// How long until the number of minutes left changes.
fn next_minute(until: Instant) -> Option<Duration> {
    let left = until.checked_duration_since(Instant::now())?;
    let into = Duration::new(left.as_secs() % 60, left.subsec_nanos());
    // Just past the change, never exactly on it.
    Some(into + Duration::from_millis(10))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn labels_are_one_safe_line() {
        assert_eq!(label("a_b\n\u{202e}c"), "a__b c");
        assert_eq!(
            label(&"è".repeat(MAX_LABEL + 1)),
            format!("{}…", "è".repeat(MAX_LABEL))
        );
    }

    #[test]
    fn shows_progress_unless_something_waits() {
        let moving = |incoming, bytes, total| Transfer {
            incoming,
            peer: "pc".into(),
            bytes,
            total,
        };
        let mut icon = Icon {
            shown: Snapshot {
                transfers: vec![moving(false, 30, 100), moving(false, 90, 300)],
                ..Snapshot::default()
            },
            choices: mpsc::channel(1).0,
        };
        assert_eq!(icon.state(), "Sending, 30%");
        icon.shown.transfers.push(moving(true, 0, 0));
        assert_eq!(icon.state(), "Transferring, 30%");
        icon.shown.waiting.push(Pending {
            request: 1,
            title: "a".into(),
            details: Vec::new(),
        });
        assert_eq!(icon.progress(), None);
        assert_eq!(moving(true, u64::MAX, u64::MAX).percent(), 100);
    }

    #[test]
    fn counts_the_minutes_left() {
        let now = Instant::now();
        assert_eq!(minutes_left(Some(now + Duration::from_secs(599))), Some(10));
        assert_eq!(minutes_left(Some(now + Duration::from_secs(30))), Some(1));
        assert_eq!(minutes_left(Some(now)), None);
        assert_eq!(minutes_left(None), None);
        let wait = next_minute(now + Duration::from_secs(150)).unwrap();
        assert!(wait > Duration::from_secs(29) && wait <= Duration::from_secs(31));
    }
}
