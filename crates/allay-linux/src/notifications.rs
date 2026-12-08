//! Desktop notifications, over `org.freedesktop.Notifications`.
//!
//! Everything shown may hold words chosen by a peer. They go only in the body,
//! which is cleaned, shortened and, if the server reads markup, escaped here, so
//! that callers cannot forget to. Summaries are fixed text for the same reason.
//! Some servers also offer to open the links they find in a body, so only web
//! links are left for them to find.

use std::collections::HashMap;
use std::time::Duration;

use allay_core::displayable;
use futures_lite::StreamExt;
use tokio::sync::mpsc;
use tokio::task::JoinHandle;
use tokio::time::timeout;
use zbus::zvariant::Value;
use zbus::{Connection, Proxy, proxy::SignalStream};

use crate::Choice;

/// Characters of a body that are shown.
const MAX_BODY: usize = 400;
/// How long the notification server may take, which includes starting it.
const PATIENCE: Duration = Duration::from_secs(30);
/// Messages that may wait for the server; more are dropped.
const QUEUE: usize = 64;

// No action is called `default`, which a click on the notification itself would
// invoke. Reject comes first, for menus that select the first entry.
const REJECT: &str = "allay.reject";
const ACCEPT: &str = "allay.accept";
const COPY: &str = "allay.copy";
const OPEN: &str = "allay.open";

/// What a notification with buttons is about.
#[derive(Clone, Copy, PartialEq, Eq)]
enum About {
    Request(u32),
    Text(u32),
}

enum Command {
    Ask {
        request: u32,
        body: String,
        open_for: Duration,
    },
    Withdraw {
        request: u32,
    },
    Text {
        text: u32,
        body: String,
        link: bool,
    },
    Forget {
        text: u32,
    },
    Tell {
        summary: &'static str,
        body: String,
    },
}

/// Shows notifications without ever making the caller wait. Without a session
/// bus or a notification server, nothing is shown.
#[derive(Default)]
pub struct Notifications {
    task: Option<(mpsc::Sender<Command>, JoinHandle<()>)>,
}

impl Notifications {
    /// Connects in the background. Choices arrive on the returned channel.
    pub fn start() -> (Self, mpsc::Receiver<Choice>) {
        let (commands, incoming) = mpsc::channel(QUEUE);
        let (choices, receiver) = mpsc::channel(QUEUE);
        let task = tokio::spawn(async move {
            if let Err(error) = serve(incoming, choices).await {
                eprintln!("no notifications: {error}");
            }
        });
        let notifications = Self {
            task: Some((commands, task)),
        };
        (notifications, receiver)
    }

    /// Shows nothing.
    pub fn off() -> (Self, mpsc::Receiver<Choice>) {
        (Self::default(), mpsc::channel(1).1)
    }

    /// Asks about a request, with Reject and Accept.
    pub fn ask(&self, request: u32, body: String, open_for: Duration) {
        self.send(Command::Ask {
            request,
            body,
            open_for,
        });
    }

    /// Takes a request's notification away, as it no longer waits.
    pub fn withdraw(&self, request: u32) {
        self.send(Command::Withdraw { request });
    }

    /// Announces received text, with Copy, and Open if it is a web link.
    pub fn text(&self, text: u32, body: String, link: bool) {
        self.send(Command::Text { text, body, link });
    }

    /// Takes away the notification of a text that is no longer kept.
    pub fn forget(&self, text: u32) {
        self.send(Command::Forget { text });
    }

    /// Announces something that needs no answer.
    pub fn tell(&self, summary: &'static str, body: String) {
        self.send(Command::Tell { summary, body });
    }

    /// Takes away what still asks, whose buttons would no longer work.
    pub async fn stop(self) {
        if let Some((commands, task)) = self.task {
            drop(commands);
            let _ = timeout(Duration::from_secs(2), task).await;
        }
    }

    /// Waits until everything told has been shown, for a program about to exit.
    pub async fn finish(self) {
        if let Some((commands, task)) = self.task {
            drop(commands);
            let _ = timeout(PATIENCE, task).await;
        }
    }

    fn send(&self, command: Command) {
        if let Some((commands, _)) = &self.task {
            let _ = commands.try_send(command);
        }
    }
}

async fn serve(
    mut commands: mpsc::Receiver<Command>,
    choices: mpsc::Sender<Choice>,
) -> zbus::Result<()> {
    let connection = Connection::session().await?;
    let server = Proxy::new(
        &connection,
        "org.freedesktop.Notifications",
        "/org/freedesktop/Notifications",
        "org.freedesktop.Notifications",
    )
    .await?;
    // Before anything is shown, so that no click is missed.
    let mut clicks: SignalStream = server.receive_signal("ActionInvoked").await?;
    // The server's number of each notification with buttons, to what it is about.
    let mut buttons = HashMap::new();

    loop {
        tokio::select! {
            command = commands.recv() => match command {
                Some(Command::Ask { request, body, open_for }) => {
                    let body = format!("{}\nallay accept {request}, or allay reject {request}", short(&body));
                    let actions = [REJECT, "Reject", ACCEPT, "Accept"];
                    let expire = i32::try_from(open_for.as_millis()).unwrap_or(0);
                    if let Some(id) = show(&server, "Incoming request", &body, &actions, expire).await {
                        buttons.insert(id, About::Request(request));
                    }
                }
                Some(Command::Withdraw { request }) => {
                    for id in take(&mut buttons, About::Request(request)) {
                        close(&server, id).await;
                    }
                }
                Some(Command::Text { text, body, link }) => {
                    let mut actions = vec![COPY, "Copy"];
                    if link {
                        actions.extend([OPEN, "Open"]);
                    }
                    let shown = show(&server, "Text received", &short(&body), &actions, -1).await;
                    if let Some(id) = shown {
                        buttons.insert(id, About::Text(text));
                    }
                }
                Some(Command::Forget { text }) => {
                    for id in take(&mut buttons, About::Text(text)) {
                        close(&server, id).await;
                    }
                }
                Some(Command::Tell { summary, body }) => {
                    // -1 leaves the time shown to the server.
                    show(&server, summary, &short(&body), &[], -1).await;
                }
                None => break,
            },
            Some(click) = clicks.next() => {
                let Ok((id, action)) = click.body().deserialize::<(u32, String)>() else {
                    continue;
                };
                // Other programs' notifications are reported here too. Entries
                // are kept after a click: not every server closes what was
                // clicked, and text can be copied again.
                let Some(&about) = buttons.get(&id) else {
                    continue;
                };
                let choice = match (about, action.as_str()) {
                    (About::Request(request), ACCEPT) => Choice::Answer { request, accept: true },
                    (About::Request(request), REJECT) => Choice::Answer { request, accept: false },
                    (About::Text(text), COPY) => Choice::Copy(text),
                    (About::Text(text), OPEN) => Choice::Open(text),
                    _ => continue,
                };
                let _ = choices.send(choice).await;
            }
        }
    }

    for id in buttons.into_keys() {
        close(&server, id).await;
    }
    Ok(())
}

/// Removes and returns the server's numbers of what is about `this`.
fn take(buttons: &mut HashMap<u32, About>, this: About) -> Vec<u32> {
    buttons
        .extract_if(|_, about| *about == this)
        .map(|(id, _)| id)
        .collect()
}

/// The server's number for the notification, or `None` if it was not shown.
async fn show(
    server: &Proxy<'_>,
    summary: &str,
    body: &str,
    actions: &[&str],
    expire: i32,
) -> Option<u32> {
    let shown = async {
        // Asked each time: the server may have been replaced.
        let can: Vec<String> = server.call("GetCapabilities", &()).await?;
        let body = if can.iter().any(|c| c == "body-markup") {
            escape(body)
        } else {
            body.to_owned()
        };
        let hints: HashMap<&str, Value> = HashMap::new();
        let message = (
            "Allay",
            0u32,
            "document-send",
            summary,
            body,
            actions,
            hints,
            expire,
        );
        server.call::<_, _, u32>("Notify", &message).await
    };
    match timeout(PATIENCE, shown).await {
        Ok(Ok(id)) => Some(id),
        Ok(Err(error)) => {
            eprintln!("cannot show a notification: {error}");
            None
        }
        Err(_) => {
            eprintln!("cannot show a notification: the server did not answer");
            None
        }
    }
}

async fn close(server: &Proxy<'_>, id: u32) {
    // It may be gone already, which is as good.
    let _ = timeout(PATIENCE, server.call::<_, _, ()>("CloseNotification", &id)).await;
}

/// Drops control and reordering characters, and cuts what is too long. Done
/// before escaping, so that no entity is cut in half.
fn short(body: &str) -> String {
    let body = unlinked(&displayable(body));
    match body.char_indices().nth(MAX_BODY) {
        Some((end, _)) => format!("{}…", &body[..end]),
        None => body,
    }
}

/// Keeps a server from taking anything but a web address for a link, by putting
/// an invisible joiner after the colon of the schemes servers look for.
fn unlinked(text: &str) -> String {
    const SCHEMES: [&str; 5] = ["file:", "ftp:", "ftps:", "mailto:", "news:"];
    // Lowercasing ASCII leaves every position where it was.
    let lower = text.to_ascii_lowercase();
    let mut colons: Vec<usize> = SCHEMES
        .iter()
        .flat_map(|scheme| lower.match_indices(scheme).map(|(at, _)| at + scheme.len()))
        .collect();
    colons.sort_unstable();
    let mut out = text.to_owned();
    for at in colons.into_iter().rev() {
        out.insert(at, '\u{2060}');
    }
    out
}

fn escape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            c => out.push(c),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn markup_from_a_peer_stays_text() {
        assert_eq!(
            escape(&short("<a href=\"x\">'&'</a>\u{202e}\x1b")),
            "&lt;a href=&quot;x&quot;&gt;&apos;&amp;&apos;&lt;/a&gt;"
        );
    }

    #[test]
    fn only_web_addresses_stay_links() {
        assert_eq!(
            unlinked("FILE:///x mailto:a@b https://c.org sftp://d"),
            "FILE:\u{2060}///x mailto:\u{2060}a@b https://c.org sftp:\u{2060}//d"
        );
    }

    #[test]
    fn long_bodies_are_cut_between_characters() {
        let long = "è".repeat(MAX_BODY + 1);
        assert_eq!(short(&long), format!("{}…", "è".repeat(MAX_BODY)));
        assert_eq!(short(&long[2..]), "è".repeat(MAX_BODY));
    }
}
