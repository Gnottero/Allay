//! Desktop notifications, over `org.freedesktop.Notifications`.
//!
//! Everything shown may hold words chosen by a peer. They go only in the body,
//! which is cleaned, shortened and, if the server reads markup, escaped here, so
//! that callers cannot forget to. Summaries are fixed text for the same reason.

use std::collections::HashMap;
use std::time::Duration;

use allay_core::displayable;
use futures_lite::StreamExt;
use tokio::sync::mpsc;
use tokio::task::JoinHandle;
use tokio::time::timeout;
use zbus::zvariant::Value;
use zbus::{Connection, Proxy, proxy::SignalStream};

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

/// A button was chosen on a request's notification.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Answer {
    /// The number the request was shown with.
    pub request: u32,
    /// Whether it was Accept.
    pub accept: bool,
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
    /// Connects in the background. Answers arrive on the returned channel.
    pub fn start() -> (Self, mpsc::Receiver<Answer>) {
        let (commands, incoming) = mpsc::channel(QUEUE);
        let (answers, receiver) = mpsc::channel(QUEUE);
        let task = tokio::spawn(async move {
            if let Err(error) = serve(incoming, answers).await {
                eprintln!("no notifications: {error}");
            }
        });
        let notifications = Self {
            task: Some((commands, task)),
        };
        (notifications, receiver)
    }

    /// Shows nothing.
    pub fn off() -> (Self, mpsc::Receiver<Answer>) {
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

    fn send(&self, command: Command) {
        if let Some((commands, _)) = &self.task {
            let _ = commands.try_send(command);
        }
    }
}

async fn serve(
    mut commands: mpsc::Receiver<Command>,
    answers: mpsc::Sender<Answer>,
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
    // The server's number of each notification still asking, to ours.
    let mut asking = HashMap::new();

    loop {
        tokio::select! {
            command = commands.recv() => match command {
                Some(Command::Ask { request, body, open_for }) => {
                    let body = format!("{}\nallay accept {request}, or allay reject {request}", short(&body));
                    let actions = [REJECT, "Reject", ACCEPT, "Accept"];
                    let expire = i32::try_from(open_for.as_millis()).unwrap_or(0);
                    if let Some(id) = show(&server, "Incoming request", &body, &actions, expire).await {
                        asking.insert(id, request);
                    }
                }
                Some(Command::Withdraw { request }) => {
                    for id in take(&mut asking, request) {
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
                // Other programs' notifications are reported here too.
                let accept = match action.as_str() {
                    ACCEPT => true,
                    REJECT => false,
                    _ => continue,
                };
                // Kept, so that the withdrawal that follows closes it: not
                // every server does that by itself.
                if let Some(&request) = asking.get(&id) {
                    let _ = answers.send(Answer { request, accept }).await;
                }
            }
        }
    }

    for id in asking.into_keys() {
        close(&server, id).await;
    }
    Ok(())
}

/// Removes and returns the server's numbers for `request`.
fn take(asking: &mut HashMap<u32, u32>, request: u32) -> Vec<u32> {
    asking
        .extract_if(|_, ours| *ours == request)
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
    let body = displayable(body);
    match body.char_indices().nth(MAX_BODY) {
        Some((end, _)) => format!("{}…", &body[..end]),
        None => body,
    }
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
    fn long_bodies_are_cut_between_characters() {
        let long = "è".repeat(MAX_BODY + 1);
        assert_eq!(short(&long), format!("{}…", "è".repeat(MAX_BODY)));
        assert_eq!(short(&long[2..]), "è".repeat(MAX_BODY));
    }
}
