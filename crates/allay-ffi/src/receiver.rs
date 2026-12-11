//! The receiving service, running on its own thread while Allay is on.

use std::collections::HashMap;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::mpsc as sync;
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use allay_core::{displayable, remove_stale_partials};
use allay_net::{Listener, Purpose, local_addresses};
use allay_service::{
    Arrival, Choice, Engine, Failure, KEEP_PARTIAL, Local, PairTalk, Snapshot, Ui, listen,
};
use tokio::sync::mpsc;
use tokio::task::{LocalSet, spawn_local};
use tokio::time::interval;

use crate::{AllayError, failed, open};

/// The app's side of the service: notifications and the pairing dialog.
///
/// Called on the service's thread. Nothing here may block for long.
#[uniffi::export(callback_interface)]
pub trait Screen: Send {
    /// Asks whether to accept request `request`, for `seconds`. Answer with
    /// [`Receiver::answer`].
    fn ask(&self, request: u32, body: String, seconds: u64);
    /// Takes back a question that was answered or timed out.
    fn withdraw(&self, request: u32);
    /// Announces received text. `link` is set if it is a web link.
    fn text(&self, text: u32, body: String, link: Option<String>);
    /// Takes back the announcement of a text that is no longer kept.
    fn forget(&self, text: u32);
    /// Tells the user something. The summary is fixed text, never a peer's.
    fn tell(&self, summary: String, body: String);
    /// What the service is doing, after any change.
    fn show(&self, status: Status);
    /// Puts the text on the clipboard.
    fn copy(&self, text: String);
    /// Pairing waits at these addresses.
    fn pair_waiting(&self, addresses: Vec<String>);
    /// The six digits to compare. Answer with [`Receiver::confirm`].
    fn pair_code(&self, code: String);
    /// Pairing is over: the paired device's name, or why not.
    fn pair_ended(&self, name: Option<String>, error: Option<String>);
    /// The service stopped on its own, and why.
    fn stopped(&self, reason: String);
    /// What to announce on the network, now and after each change: the TXT
    /// entries of the `_allay._tcp` service.
    fn announce(&self, properties: HashMap<String, String>);
}

/// What the service is doing.
#[derive(uniffi::Record, Debug, Clone, PartialEq, Eq)]
pub struct Status {
    /// Seconds unpaired devices may still ask, if they may.
    pub visible_for: Option<u64>,
    /// Files on their way here.
    pub transfers: Vec<Progress>,
}

/// One transfer arriving.
#[derive(uniffi::Record, Debug, Clone, PartialEq, Eq)]
pub struct Progress {
    /// The other device, safe to show.
    pub peer: String,
    /// Bytes received so far.
    pub bytes: u64,
    /// Bytes in all.
    pub total: u64,
}

enum Order {
    Choose(Choice),
    Pair,
    /// Yes or no to the code; no also cancels a pairing that waits.
    Say(bool),
    /// The paired devices changed outside the service.
    Reload,
    Stop,
}

/// Receives into a folder and listens for pairing, until stopped.
#[derive(uniffi::Object)]
pub struct Receiver {
    orders: mpsc::UnboundedSender<Order>,
    thread: Mutex<Option<JoinHandle<()>>>,
}

#[uniffi::export]
impl Receiver {
    /// Starts listening on `port`, keeping state in `dir` and storing received
    /// files in `downloads`. `name` is what other devices call this one. Fails
    /// if the port cannot be used.
    #[uniffi::constructor]
    pub fn start(
        dir: String,
        name: String,
        downloads: String,
        port: u16,
        screen: Box<dyn Screen>,
    ) -> Result<Arc<Self>, AllayError> {
        let local = open(&dir, name)?;
        let downloads = PathBuf::from(downloads);
        let (orders, inbox) = mpsc::unbounded_channel();
        let (started, result) = sync::channel();
        let thread = std::thread::Builder::new()
            .name("allay-receiver".into())
            .spawn(move || run(local, downloads, port, screen, inbox, started))
            .map_err(failed)?;
        match result.recv() {
            Ok(Ok(())) => Ok(Arc::new(Self {
                orders,
                thread: Mutex::new(Some(thread)),
            })),
            Ok(Err(reason)) => {
                let _ = thread.join();
                Err(AllayError::Failed { reason })
            }
            Err(_) => Err(failed("the service ended while starting")),
        }
    }

    /// Accepts or rejects a request.
    pub fn answer(&self, request: u32, accept: bool) {
        self.send(Order::Choose(Choice::Answer { request, accept }));
    }

    /// Lets unpaired devices ask for ten minutes, or stops that.
    pub fn visible(&self, on: bool) {
        self.send(Order::Choose(Choice::Visible(on)));
    }

    /// Copies received text.
    pub fn copy(&self, text: u32) {
        self.send(Order::Choose(Choice::Copy(text)));
    }

    /// Waits for a computer to pair (`allay pair ADDRESS` there).
    pub fn pair(&self) {
        self.send(Order::Pair);
    }

    /// Says whether the codes matched; no also cancels a pairing that waits.
    pub fn confirm(&self, yes: bool) {
        self.send(Order::Say(yes));
    }

    /// Announces the paired devices again, after pairing or removing one
    /// outside the service.
    pub fn reload(&self) {
        self.send(Order::Reload);
    }

    /// Stops listening and returns once the port is free. What was being
    /// received from a paired device is kept, to be resumed.
    pub fn stop(&self) {
        self.send(Order::Stop);
        if let Some(thread) = self.thread.lock().unwrap().take() {
            let _ = thread.join();
        }
    }
}

impl Receiver {
    fn send(&self, order: Order) {
        // Gone already if the service stopped, which it has said.
        let _ = self.orders.send(order);
    }
}

fn run(
    local: Local,
    downloads: PathBuf,
    port: u16,
    screen: Box<dyn Screen>,
    mut inbox: mpsc::UnboundedReceiver<Order>,
    started: sync::Sender<Result<(), String>>,
) {
    let runtime = match tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
    {
        Ok(runtime) => runtime,
        Err(error) => return drop(started.send(Err(error.to_string()))),
    };
    let tasks = LocalSet::new();
    tasks.block_on(&runtime, async {
        let both = [Purpose::Transfer, Purpose::Pairing];
        let listener = match Listener::bind(port, &local.identity, &both).await {
            Ok(listener) => listener,
            Err(error) => {
                let _ = started.send(Err(format!("cannot listen on port {port}: {error}")));
                return;
            }
        };
        let _ = started.send(Ok(()));
        let engine = Rc::new(Engine::new(local, downloads, port, None, Phone { screen }));
        engine.announce();
        if let Err(error) = serve(&engine, listener, &mut inbox).await {
            engine.ui().screen.stopped(error.to_string());
        }
    });
    // Dropping the tasks drops every transfer, which keeps what can be resumed.
    drop(tasks);
}

/// Characters of a notification body, as on the desktop.
const MAX_BODY: usize = 400;

/// A peer's words made safe to show: no control or bidi characters, not too long.
fn clean(body: &str) -> String {
    let body = displayable(body);
    match body.char_indices().nth(MAX_BODY) {
        Some((end, _)) => format!("{}…", &body[..end]),
        None => body,
    }
}

/// The app as the service's screen.
struct Phone {
    screen: Box<dyn Screen>,
}

impl Ui for Phone {
    fn ask(&self, request: u32, body: String, open_for: Duration) {
        self.screen.ask(request, clean(&body), open_for.as_secs());
    }
    fn withdraw(&self, request: u32) {
        self.screen.withdraw(request);
    }
    fn text(&self, text: u32, body: String, link: Option<String>) {
        self.screen.text(text, clean(&body), link);
    }
    fn forget(&self, text: u32) {
        self.screen.forget(text);
    }
    fn tell(&self, summary: &'static str, body: String) {
        self.screen.tell(summary.to_owned(), clean(&body));
    }
    fn announced(&self, properties: &[(String, String)]) {
        self.screen.announce(properties.iter().cloned().collect());
    }
    fn show(&self, snapshot: Snapshot) {
        let visible_for = snapshot
            .visible_until
            .map(|until| until.saturating_duration_since(Instant::now()).as_secs());
        let transfers = snapshot
            .transfers
            .into_iter()
            .filter(|transfer| transfer.incoming)
            .map(|transfer| Progress {
                peer: displayable(&transfer.peer),
                bytes: transfer.bytes,
                total: transfer.total,
            })
            .collect();
        self.screen.show(Status {
            visible_for,
            transfers,
        });
    }
    async fn copy(&self, text: String) -> Result<(), String> {
        self.screen.copy(text);
        Ok(())
    }
    async fn open(&self, _link: String) -> Result<(), String> {
        // The notification opens links itself: Android lets only it start
        // an activity from the background.
        Err("open the link from its notification".into())
    }
}

/// The pairing dialog, for pairing started from a computer.
struct Talk<'a> {
    screen: &'a dyn Screen,
    said: mpsc::UnboundedReceiver<bool>,
}

impl PairTalk for Talk<'_> {
    async fn listening(&mut self, port: u16) -> Result<(), Failure> {
        self.screen.pair_waiting(local_addresses(port));
        Ok(())
    }

    async fn code(&mut self, code: String) -> Result<bool, Failure> {
        self.screen.pair_code(code);
        Ok(self.said.recv().await.unwrap_or(false))
    }

    async fn left(&mut self) {
        // Any word before the code is shown cancels.
        let _ = self.said.recv().await;
    }
}

async fn serve(
    engine: &Rc<Engine<Phone>>,
    listener: Listener,
    inbox: &mut mpsc::UnboundedReceiver<Order>,
) -> Result<(), Failure> {
    let mut arrivals = listen(listener);
    let mut daily = interval(Duration::from_secs(24 * 60 * 60));
    // Yes or no for the pairing that waits, if one does.
    let mut saying: Option<mpsc::UnboundedSender<bool>> = None;
    loop {
        tokio::select! {
            arrival = arrivals.recv() => match arrival.ok_or("stopped listening")? {
                Arrival::Offer(waiting) => {
                    spawn_local(Rc::clone(engine).receive(*waiting));
                }
                Arrival::Pairing(address, connection) => engine.route(address, *connection),
            },
            order = inbox.recv() => match order.unwrap_or(Order::Stop) {
                Order::Choose(choice) => engine.choose(choice),
                Order::Pair => {
                    let (say, said) = mpsc::unbounded_channel();
                    saying = Some(say);
                    let engine = Rc::clone(engine);
                    spawn_local(async move {
                        let screen = &*engine.ui().screen;
                        let ended = engine.pair(&mut Talk { screen, said }).await;
                        match ended {
                            Ok(name) => screen.pair_ended(Some(displayable(&name)), None),
                            Err(error) => screen.pair_ended(None, Some(error.to_string())),
                        }
                    });
                }
                Order::Say(yes) => {
                    if let Some(say) = &saying {
                        let _ = say.send(yes);
                    }
                }
                Order::Reload => engine.announce(),
                Order::Stop => return Ok(()),
            },
            // The first tick is at once.
            _ = daily.tick() => {
                if let Err(error) = remove_stale_partials(&engine.dir, KEEP_PARTIAL) {
                    eprintln!("cannot clear old partial files: {error}");
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{PhonePairing, devices};

    /// Each call as a line, sent to the test.
    struct Heard(Mutex<sync::Sender<String>>);

    impl Heard {
        fn say(&self, line: String) {
            let _ = self.0.lock().unwrap().send(line);
        }
    }

    impl Screen for Heard {
        fn ask(&self, request: u32, _: String, _: u64) {
            self.say(format!("ask {request}"));
        }
        fn withdraw(&self, _: u32) {}
        fn text(&self, _: u32, _: String, _: Option<String>) {}
        fn forget(&self, _: u32) {}
        fn tell(&self, summary: String, _: String) {
            self.say(summary);
        }
        fn show(&self, _: Status) {}
        fn copy(&self, _: String) {}
        fn pair_waiting(&self, _: Vec<String>) {
            self.say("waiting".into());
        }
        fn pair_code(&self, code: String) {
            self.say(format!("code {code}"));
        }
        fn pair_ended(&self, name: Option<String>, error: Option<String>) {
            self.say(format!("ended {name:?} {error:?}"));
        }
        fn stopped(&self, reason: String) {
            self.say(format!("stopped {reason}"));
        }
        fn announce(&self, _: HashMap<String, String>) {}
    }

    fn path(dir: &tempfile::TempDir) -> String {
        dir.path().to_str().unwrap().to_owned()
    }

    #[test]
    fn cleans_and_shortens_bodies() {
        assert_eq!(clean("a\u{202e}b\u{7}"), displayable("a\u{202e}b\u{7}"));
        assert_eq!(
            clean(&"è".repeat(MAX_BODY + 5)),
            format!("{}…", "è".repeat(MAX_BODY))
        );
    }

    #[test]
    fn pairs_when_a_computer_asks_and_frees_the_port() {
        let (phone, computer, downloads) = (
            tempfile::tempdir().unwrap(),
            tempfile::tempdir().unwrap(),
            tempfile::tempdir().unwrap(),
        );
        let port = std::net::TcpListener::bind("127.0.0.1:0")
            .unwrap()
            .local_addr()
            .unwrap()
            .port();
        let start = || {
            let (lines, heard) = sync::channel();
            let screen = Box::new(Heard(Mutex::new(lines)));
            let receiver =
                Receiver::start(path(&phone), "phone".into(), path(&downloads), port, screen);
            (receiver.unwrap(), heard)
        };
        let (receiver, heard) = start();

        receiver.pair();
        assert_eq!(heard.recv().unwrap(), "waiting");
        let (dir, address) = (path(&computer), format!("127.0.0.1:{port}"));
        let asking = std::thread::spawn(move || {
            let pairing = PhonePairing::connect(dir, "desk".into(), address).unwrap();
            (pairing.code(), pairing.finish(true).unwrap())
        });
        let shown = heard.recv().unwrap();
        receiver.confirm(true);
        assert_eq!(heard.recv().unwrap(), r#"ended Some("desk") None"#);
        let (code, name) = asking.join().unwrap();
        assert_eq!(shown, format!("code {code}"));
        assert_eq!(name, "phone");
        assert_eq!(devices(path(&phone)).unwrap()[0].name, "desk");

        receiver.stop();
        start().0.stop();
    }
}
