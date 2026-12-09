//! The service: receives in the background and takes orders over the control
//! socket.

use std::cell::RefCell;
use std::collections::{BTreeMap, VecDeque};
use std::fs::{self, DirBuilder, File, Permissions};
use std::net::SocketAddr;
use std::os::unix::fs::{DirBuilderExt, MetadataExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::Duration;

use allay_core::{
    Content, Direction, IncomingText, Offer, Request, Session, displayable, pair_as_responder,
    remove_stale_partials, web_link,
};
use allay_linux::{Choice, Notifications, Pending, ReceivedText, Snapshot, Transfer, Tray};
use allay_net::{Advertisement, Connection, Fingerprint, Listener, Purpose, local_addresses};
use tokio::io::AsyncReadExt;
use tokio::net::{TcpStream, UnixListener, UnixStream};
use tokio::signal::unix::{SignalKind, signal};
use tokio::sync::{Semaphore, mpsc, oneshot};
use tokio::task::{LocalSet, spawn_local};
use tokio::time::{Instant, interval, sleep_until, timeout};
use tokio_rustls::server::TlsStream;

use crate::control::{self, Reply, Request as Order, Status};
use crate::history::{self, Peer};
use crate::local::{self, Local, enabled};
use crate::progress::Meter;
use crate::{Failure, args, discover, pair};
use allay_service::{self as intake, Arrival, KEEP_PARTIAL, VISIBLE_FOR, Waiting};
use allay_service::{count, size};

/// Transfers written at the same time.
const MAX_ACTIVE: usize = 4;
/// Requests from unpaired devices that may wait for an answer.
const MAX_ASKING: usize = 4;
/// Shorter than a sender waits, so that it hears why.
const ASK_FOR: Duration = Duration::from_secs(4 * 60);
/// Received texts kept for copying, until the service stops.
const MAX_TEXTS: usize = 5;
/// The least time between two changes of the progress shown.
const SHOW_EVERY: Duration = Duration::from_millis(250);
/// How long pairing stays open.
const PAIR_FOR: Duration = Duration::from_secs(5 * 60);

type Stream = TlsStream<TcpStream>;

struct Daemon {
    local: Local,
    dir: PathBuf,
    port: u16,
    advertisement: Option<Advertisement>,
    active: Semaphore,
    desktop: Notifications,
    tray: Tray,
    state: RefCell<State>,
}

#[derive(Default)]
struct State {
    next_id: u32,
    /// What waits for the user's word.
    asking: BTreeMap<u32, (Asked, oneshot::Sender<bool>)>,
    visible_until: Option<Instant>,
    next_text: u32,
    /// Received text and who from, the newest first.
    texts: VecDeque<(u32, String, String)>,
    /// Where pairing connections go, while someone waits for one.
    pairing: Option<mpsc::Sender<(SocketAddr, Connection<Stream>)>>,
    next_transfer: u32,
    /// Files on their way, in either direction.
    transfers: BTreeMap<u32, Transfer>,
    /// When the tray was last given new progress.
    progressed: Option<Instant>,
}

/// A transfer shown in the tray until this is dropped.
struct Tracked<'a> {
    daemon: &'a Daemon,
    id: u32,
}

impl Tracked<'_> {
    fn update(&self, bytes: u64, total: u64) {
        let due = {
            let mut state = self.daemon.state.borrow_mut();
            let recent = state.progressed.is_some_and(|at| at.elapsed() < SHOW_EVERY);
            let Some(transfer) = state.transfers.get_mut(&self.id) else {
                return;
            };
            let before = transfer.percent();
            (transfer.bytes, transfer.total) = (bytes, total);
            let due = !recent && transfer.percent() != before;
            if due {
                state.progressed = Some(Instant::now());
            }
            due
        };
        if due {
            self.daemon.refresh_tray();
        }
    }
}

impl Drop for Tracked<'_> {
    fn drop(&mut self) {
        self.daemon.state.borrow_mut().transfers.remove(&self.id);
        self.daemon.refresh_tray();
    }
}

/// A request from an unpaired device, in words.
struct Asked {
    /// The whole of it, for the notification and `allay status`.
    what: String,
    /// The same in parts, for the tray menu.
    title: String,
    details: Vec<String>,
}

impl Asked {
    fn new(claimed: &str, address: SocketAddr, peer: Fingerprint, offer: Option<&Offer>) -> Self {
        let who = intake::stranger(claimed, address, peer);
        let print = peer.to_string();
        let mut details = vec![format!("{address}, {}", &print[..16])];
        let short: String = claimed.chars().take(24).collect();
        let (what, wants) = match offer {
            Some(offer) => {
                details.extend(offer.names.iter().take(5).cloned());
                if offer.names.len() > 5 {
                    details.push(format!("and {} more", offer.names.len() - 5));
                }
                let amount = format!("{}, {}", count(offer.files, "file"), size(offer.bytes));
                (format!("{who} offers {}", intake::describe(offer)), amount)
            }
            None => (format!("{who} wants to send text"), "text".into()),
        };
        Self {
            what,
            // "Unpaired" first, so that no chosen name can pass for a device.
            title: format!("Unpaired {short:?}: {wants}"),
            details,
        }
    }
}

/// Runs until told to stop.
pub async fn run(options: args::Daemon) -> Result<(), Failure> {
    let local = local::open()?;
    let dir = match options.dir {
        Some(dir) => dir,
        None => {
            let dir = download_dir()?;
            fs::create_dir_all(&dir)?;
            dir
        }
    };
    if !dir.is_dir() {
        return Err(format!("{} is not a folder", dir.display()).into());
    }

    let (control, _socket) = control_socket()?;
    let both = [Purpose::Transfer, Purpose::Pairing];
    let listener = Listener::bind(options.port, &local.identity, &both)
        .await
        .map_err(|e| format!("cannot listen on port {}: {e}", options.port))?;
    let port = listener.port()?;
    println!("Receiving into {}", dir.display());
    println!("Listening on port {port}");

    let advertisement = discover::enabled()
        .then(|| intake::advertise(&local, port, false))
        .flatten();
    let (desktop, mut clicked) = if enabled("ALLAY_NOTIFICATIONS") {
        Notifications::start()
    } else {
        Notifications::off()
    };
    let snapshot = Snapshot {
        folder: dir.display().to_string(),
        ..Snapshot::default()
    };
    let (tray, mut picked) = if enabled("ALLAY_TRAY") {
        Tray::start(snapshot)
    } else {
        Tray::off()
    };
    let daemon = Rc::new(Daemon {
        local,
        dir,
        port,
        advertisement,
        active: Semaphore::new(MAX_ACTIVE),
        desktop,
        tray,
        state: RefCell::default(),
    });

    let mut terminate = signal(SignalKind::terminate())?;
    let mut interrupt = signal(SignalKind::interrupt())?;
    // Dropping the set drops every transfer, which keeps what can be resumed.
    let tasks = LocalSet::new();
    let serving = tasks.run_until(async {
        let mut arrivals = intake::listen(listener);
        let mut daily = interval(Duration::from_secs(24 * 60 * 60));
        loop {
            tokio::select! {
                arrival = arrivals.recv() => match arrival.ok_or("stopped listening")? {
                    Arrival::Offer(waiting) => {
                        spawn_local(Rc::clone(&daemon).receive(*waiting));
                    }
                    Arrival::Pairing(address, connection) => daemon.route(address, *connection),
                },
                Some(choice) = clicked.recv() => daemon.choose(choice),
                Some(choice) = picked.recv() => daemon.choose(choice),
                client = control.accept() => {
                    spawn_local(Rc::clone(&daemon).obey(client?.0));
                }
                _ = daily.tick() => {
                    if let Err(error) = remove_stale_partials(&daemon.dir, KEEP_PARTIAL) {
                        eprintln!("cannot clear old partial files: {error}");
                    }
                }
            }
        }
    });
    let result = tokio::select! {
        result = serving => result,
        _ = terminate.recv() => Ok(()),
        _ = interrupt.recv() => Ok(()),
    };
    // The transfers hold on to the service until they are dropped.
    drop(tasks);
    if let Some(daemon) = Rc::into_inner(daemon) {
        daemon.tray.stop().await;
        daemon.desktop.stop().await;
    }
    result
}

/// Removes the socket when the service ends. The lock is held until then.
struct Socket {
    path: PathBuf,
    _lock: File,
}

impl Drop for Socket {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.path);
    }
}

fn control_socket() -> Result<(UnixListener, Socket), Failure> {
    let folder = control::folder()?;
    DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(&folder)?;
    fs::set_permissions(&folder, Permissions::from_mode(0o700))?;
    let lock = File::create(folder.join("daemon.lock"))?;
    if lock.try_lock().is_err() {
        return Err("the Allay service is already running".into());
    }
    // We hold the lock, so a socket still there is left over.
    let path = folder.join(control::SOCKET);
    let _ = fs::remove_file(&path);
    let listener = UnixListener::bind(&path)?;
    fs::set_permissions(&path, Permissions::from_mode(0o600))?;
    Ok((listener, Socket { path, _lock: lock }))
}

/// The user's download folder, which may have a translated name.
fn download_dir() -> Result<PathBuf, Failure> {
    let set = |name| std::env::var_os(name).filter(|value| !value.is_empty());
    let home = PathBuf::from(set("HOME").ok_or("HOME is not set; give --dir")?);
    let config = set("XDG_CONFIG_HOME").map_or_else(|| home.join(".config"), PathBuf::from);
    let listed = fs::read_to_string(config.join("user-dirs.dirs")).unwrap_or_default();
    Ok(listed_download_dir(&listed, &home).unwrap_or_else(|| home.join("Downloads")))
}

/// Reads `XDG_DOWNLOAD_DIR="$HOME/..."` from the text of `user-dirs.dirs`.
fn listed_download_dir(listed: &str, home: &Path) -> Option<PathBuf> {
    let value = listed
        .lines()
        .find_map(|line| line.trim().strip_prefix("XDG_DOWNLOAD_DIR="))?
        .trim_matches('"');
    let dir = match value.strip_prefix("$HOME/") {
        Some(rest) => home.join(rest),
        None => PathBuf::from(value),
    };
    // Pointing it at the home folder is how it is switched off.
    (dir.is_absolute() && dir != home).then_some(dir)
}

impl Daemon {
    fn visible(&self) -> Option<Duration> {
        let until = self.state.borrow().visible_until?;
        until
            .checked_duration_since(Instant::now())
            .filter(|left| !left.is_zero())
    }

    /// Announces the current devices and visibility.
    fn announce(&self) {
        let Some(advertisement) = &self.advertisement else {
            return;
        };
        let updated = intake::announcement(&self.local, self.visible().is_some())
            .and_then(|properties| advertisement.update(&properties));
        if let Err(error) = updated {
            eprintln!("cannot update the announcement: {error}");
        }
    }

    fn set_visible(self: &Rc<Self>, on: bool) {
        let until = on.then(|| Instant::now() + VISIBLE_FOR);
        self.state.borrow_mut().visible_until = until;
        self.announce();
        self.refresh_tray();
        if let Some(until) = until {
            let daemon = Rc::clone(self);
            spawn_local(async move {
                sleep_until(until).await;
                // Not if it was switched again meanwhile.
                if daemon.state.borrow().visible_until == Some(until) {
                    daemon.set_visible(false);
                }
            });
        }
    }

    /// Call after any change to what the tray shows.
    fn refresh_tray(&self) {
        let state = self.state.borrow();
        let waiting = state
            .asking
            .iter()
            .map(|(&request, (asked, _))| Pending {
                request,
                title: asked.title.clone(),
                details: asked.details.clone(),
            })
            .collect();
        let texts = state
            .texts
            .iter()
            .map(|(text, from, words)| ReceivedText {
                text: *text,
                title: format!("{from}: {}", words.trim()),
                link: web_link(words).is_some(),
            })
            .collect();
        self.tray.show(Snapshot {
            transfers: state.transfers.values().cloned().collect(),
            texts,
            folder: self.dir.display().to_string(),
            visible_until: state.visible_until.map(Instant::into_std),
            waiting,
        });
    }

    fn track(&self, incoming: bool, peer: String, total: u64) -> Tracked<'_> {
        let id = {
            let mut state = self.state.borrow_mut();
            state.next_transfer += 1;
            let id = state.next_transfer;
            let transfer = Transfer {
                incoming,
                peer,
                bytes: 0,
                total,
            };
            state.transfers.insert(id, transfer);
            id
        };
        self.refresh_tray();
        Tracked { daemon: self, id }
    }

    /// Shows a send made by another `allay` process until it hangs up.
    async fn follow(&self, client: &mut UnixStream, to: String) -> Result<(), Failure> {
        let tracked = self.track(false, to.chars().take(64).collect(), 0);
        while let Order::Progress { bytes, total } = control::read(client).await? {
            tracked.update(bytes, total);
        }
        Ok(())
    }

    async fn receive(self: Rc<Self>, waiting: Waiting) {
        let address = waiting.address;
        if let Err(error) = self.handle(waiting).await {
            eprintln!("{address}: {error}");
        }
    }

    async fn handle(&self, waiting: Waiting) -> Result<(), Failure> {
        let Waiting {
            address,
            peer,
            request,
            _place,
        } = waiting;
        let paired = self.local.store.device(peer)?;

        if paired.is_none() {
            let asked = match &request {
                Request::Files(incoming) => {
                    let offer = incoming.offer();
                    Asked::new(&offer.sender, address, peer, Some(offer))
                }
                Request::Text(incoming) => Asked::new(incoming.sender(), address, peer, None),
            };
            let refusal = match self.visible() {
                None => Some("the two devices are not paired, and the receiver is not visible"),
                Some(_) => self.ask(asked).await.err(),
            };
            if let Some(why) = refusal {
                match request {
                    Request::Files(incoming) => incoming.decline(why).await?,
                    Request::Text(incoming) => incoming.decline(why).await?,
                }
                return Err(format!("refused: {why}").into());
            }
        }

        let name = paired.map(|device| device.name);
        let source = Peer::new(name.as_deref(), &address.to_string(), peer);
        match request {
            Request::Text(incoming) => self.text(incoming, name, address, source).await,
            Request::Files(incoming) => {
                let offer = incoming.offer();
                let (files, bytes) = (offer.files, offer.bytes);
                let offered = intake::listed(&offer.names);
                let from = name.clone().unwrap_or_else(|| address.to_string());
                println!("{from} sends {}", intake::describe(offer));
                // Only paired devices are told our addresses, and only their
                // interrupted transfers are kept.
                let (mine, resume_for) = match &name {
                    Some(_) => {
                        if let Some(theirs) = &offer.addresses {
                            self.local.store.learn_addresses(peer, theirs)?;
                        }
                        (local_addresses(self.port), Some(peer))
                    }
                    None => (Vec::new(), None),
                };
                let _turn = self.active.acquire().await?;
                let mut meter = None;
                let tracked = self.track(true, from.clone(), bytes);
                let stored = incoming
                    .accept(&self.dir, mine, resume_for, |progress| {
                        tracked.update(progress.bytes, progress.total_bytes);
                        meter.get_or_insert_with(Meter::quiet).update(progress)
                    })
                    .await;
                drop(tracked);
                // Only what was let in is announced, so that strangers cannot
                // fill the screen.
                let paths = stored.inspect_err(|error| {
                    let content = Content::Files {
                        files,
                        bytes,
                        names: offered,
                        folder: None,
                    };
                    let why = Some(error.to_string());
                    history::record(&self.local, Direction::Received, &source, content, why);
                    self.desktop
                        .tell("Transfer failed", format!("From {from}: {error}"));
                })?;
                let names = intake::stored_names(&paths);
                let content = Content::Files {
                    files,
                    bytes,
                    names: intake::listed(&names),
                    folder: Some(self.dir.display().to_string()),
                };
                // Before saying so, so that whoever hears can look it up.
                history::record(&self.local, Direction::Received, &source, content, None);
                let summary = meter.map_or_else(|| size(bytes), |meter| meter.finish(bytes));
                println!("Received {summary} from {from}");
                self.desktop.tell(
                    "Files received",
                    format!(
                        "{} from {from}: {}\nSaved in {}",
                        size(bytes),
                        intake::listed(&names),
                        self.dir.display()
                    ),
                );
                for path in paths {
                    println!("{}", path.display());
                }
                Ok(())
            }
        }
    }

    async fn text(
        &self,
        incoming: IncomingText<Stream>,
        name: Option<String>,
        address: SocketAddr,
        source: Peer,
    ) -> Result<(), Failure> {
        let from = name.unwrap_or_else(|| address.to_string());
        let text = incoming.accept().await;
        let content = Content::Text {
            bytes: text.len() as u64,
        };
        history::record(&self.local, Direction::Received, &source, content, None);
        // The journal is kept on disk, and the words of a message are not ours
        // to keep.
        if logging_to_journal() {
            println!("{from} sent text, {}", size(text.len() as u64));
        } else {
            println!("{from} says:");
            println!("{}", displayable(&text));
        }
        self.keep(from, text);
        Ok(())
    }

    /// Announces received text and keeps it for copying. Nothing is copied or
    /// opened until the user says so.
    fn keep(&self, from: String, text: String) {
        let body = format!("From {from}:\n{text}");
        let link = web_link(&text).is_some();
        let (id, dropped) = {
            let mut state = self.state.borrow_mut();
            state.next_text += 1;
            let id = state.next_text;
            state.texts.push_front((id, from, text));
            let full = state.texts.len() > MAX_TEXTS;
            let dropped = full.then(|| state.texts.pop_back()).flatten();
            (id, dropped)
        };
        if let Some((old, ..)) = dropped {
            self.desktop.forget(old);
        }
        self.desktop.text(id, body, link);
        self.refresh_tray();
    }

    /// Does what was chosen in a notification or in the tray.
    fn choose(self: &Rc<Self>, choice: Choice) {
        match choice {
            // It may have been answered or given up meanwhile.
            Choice::Answer { request, accept } => {
                self.answer(request, accept);
            }
            Choice::Visible(on) => self.set_visible(on),
            Choice::Copy(text) => self.act(text, false),
            Choice::Open(text) => self.act(text, true),
        }
    }

    /// Copies a received text, or opens it if it is a web link.
    fn act(self: &Rc<Self>, id: u32, open: bool) {
        let state = self.state.borrow();
        let Some((.., text)) = state.texts.iter().find(|(kept, ..)| *kept == id) else {
            return;
        };
        let (failed, wanted) = if open {
            // Checked again here, where it matters.
            let Some(link) = web_link(text) else {
                return;
            };
            ("Could not open the link", link.to_owned())
        } else {
            // What was shown is what gets pasted: no hidden control characters.
            ("Could not copy", displayable(text))
        };
        let daemon = Rc::clone(self);
        spawn_local(async move {
            let done = if open {
                allay_linux::open(wanted).await
            } else {
                allay_linux::copy(wanted).await
            };
            if let Err(error) = done {
                eprintln!("{failed}: {error}");
                daemon.desktop.tell(failed, error);
            }
        });
    }

    /// Waits for the user to decide. The error says why the answer is no.
    async fn ask(&self, asked: Asked) -> Result<(), &'static str> {
        let (id, answer) = {
            let mut state = self.state.borrow_mut();
            if state.asking.len() >= MAX_ASKING {
                return Err("too many requests are waiting for an answer");
            }
            state.next_id += 1;
            let id = state.next_id;
            let (sender, answer) = oneshot::channel();
            println!("{}\n  allay accept {id}, or allay reject {id}", asked.what);
            self.desktop.ask(id, asked.what.clone(), ASK_FOR);
            state.asking.insert(id, (asked, sender));
            (id, answer)
        };
        self.refresh_tray();
        let answer = timeout(ASK_FOR, answer).await;
        self.state.borrow_mut().asking.remove(&id);
        self.desktop.withdraw(id);
        self.refresh_tray();
        match answer {
            Ok(Ok(true)) => Ok(()),
            Ok(Ok(false)) => Err("the receiver said no"),
            _ => Err("nobody answered"),
        }
    }

    /// Gives the user's word on a waiting request. False if none has that number.
    fn answer(&self, id: u32, accept: bool) -> bool {
        let asked = self.state.borrow_mut().asking.remove(&id);
        self.refresh_tray();
        asked.is_some_and(|(_, answer)| answer.send(accept).is_ok())
    }

    /// Hands a pairing connection to whoever waits for one.
    fn route(&self, address: SocketAddr, connection: Connection<Stream>) {
        let taken = self
            .state
            .borrow()
            .pairing
            .as_ref()
            .is_some_and(|waiting| waiting.try_send((address, connection)).is_ok());
        if !taken {
            eprintln!("{address}: refused pairing, as nobody is waiting to pair");
        }
    }

    /// Serves one command line client.
    async fn obey(self: Rc<Self>, mut client: UnixStream) {
        // The folder already keeps others out; this does not depend on it.
        let allowed = client
            .peer_cred()
            .is_ok_and(|peer| own_uid() == Some(peer.uid()));
        if !allowed {
            return;
        }
        let _ = self.converse(&mut client).await;
    }

    async fn converse(self: &Rc<Self>, client: &mut UnixStream) -> Result<(), Failure> {
        let Order::Hello { version } = control::read(client).await? else {
            return Ok(());
        };
        let hello = Reply::Hello {
            version: control::VERSION,
        };
        control::write(client, &hello).await?;
        if version != control::VERSION {
            return Ok(());
        }

        loop {
            let reply = match control::read(client).await? {
                Order::Status => Reply::Status(self.status()),
                Order::Answer { id, accept } => {
                    if self.answer(id, accept) {
                        Reply::Done
                    } else {
                        let message = format!("nothing is waiting with number {id}");
                        Reply::Error { message }
                    }
                }
                Order::Visible { on } => {
                    self.set_visible(on);
                    Reply::Done
                }
                Order::Reload => {
                    self.announce();
                    Reply::Done
                }
                Order::Sending { to } => return self.follow(client, to).await,
                Order::Pair => match self.pair(client).await {
                    Ok(name) => Reply::Paired { name },
                    Err(error) => Reply::Error {
                        message: error.to_string(),
                    },
                },
                Order::Hello { .. } | Order::Confirm { .. } | Order::Progress { .. } => {
                    Reply::Error {
                        message: "unexpected request".into(),
                    }
                }
            };
            control::write(client, &reply).await?;
        }
    }

    fn status(&self) -> Status {
        let waiting = self
            .state
            .borrow()
            .asking
            .iter()
            .map(|(&id, (asked, _))| (id, asked.what.clone()))
            .collect();
        Status {
            dir: self.dir.display().to_string(),
            port: self.port,
            visible: self.visible().map(|left| left.as_secs()),
            waiting,
        }
    }

    /// Waits for a device to pair, showing the code to `client`.
    async fn pair(self: &Rc<Self>, client: &mut UnixStream) -> Result<String, Failure> {
        let (sender, mut connections) = mpsc::channel(1);
        {
            let mut state = self.state.borrow_mut();
            // One that has stopped waiting left a closed channel behind.
            if state
                .pairing
                .as_ref()
                .is_some_and(|other| !other.is_closed())
            {
                return Err("pairing is already waiting elsewhere".into());
            }
            state.pairing = Some(sender);
        }
        control::write(client, &Reply::Listening { port: self.port }).await?;

        let paired = async {
            loop {
                let (address, connection) = connections.recv().await.ok_or("stopped")?;
                let session = Session {
                    initiator: connection.peer,
                    responder: self.local.identity.fingerprint(),
                    binding: connection.binding,
                };
                match pair_as_responder(connection.stream, session).await {
                    Ok(pairing) => return Ok::<_, Failure>((pairing, connection.peer)),
                    // A failed attempt must not end the wait.
                    Err(error) => eprintln!("{address}: {error}"),
                }
            }
        };
        let mut gone = [0];
        let (pairing, peer) = tokio::select! {
            paired = timeout(PAIR_FOR, paired) => paired.map_err(|_| "nobody tried to pair")??,
            // The client sends nothing until asked, so this means it left.
            _ = client.read(&mut gone) => return Err("cancelled".into()),
        };

        let code = Reply::Code {
            code: pairing.code(),
        };
        control::write(client, &code).await?;
        let Order::Confirm { yes } = control::read(client).await? else {
            return Err("expected an answer".into());
        };
        let mine = local_addresses(self.port);
        let details = pairing.finish(yes, &self.local.name, mine).await?;
        let name = pair::remember(&self.local, details, peer.0, None)?;
        println!("Paired with {name}");
        self.announce();
        Ok(name)
    }
}

/// Whether what we print goes into systemd's journal. `JOURNAL_STREAM` alone
/// does not tell: a terminal started by a service inherits it.
fn logging_to_journal() -> bool {
    let Ok(output) = fs::metadata("/proc/self/fd/1") else {
        return false;
    };
    let ours = format!("{}:{}", output.dev(), output.ino());
    std::env::var("JOURNAL_STREAM").is_ok_and(|journal| journal == ours)
}

/// Our own user id: the owner of our entry in `/proc`.
fn own_uid() -> Option<u32> {
    fs::metadata("/proc/self").map(|m| m.uid()).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_the_translated_download_folder() {
        let home = Path::new("/home/a");
        let listed =
            "# comment\nXDG_DESKTOP_DIR=\"$HOME/D\"\nXDG_DOWNLOAD_DIR=\"$HOME/Scaricati\"\n";
        assert_eq!(
            listed_download_dir(listed, home),
            Some(home.join("Scaricati"))
        );
        assert_eq!(
            listed_download_dir("XDG_DOWNLOAD_DIR=\"/data/in\"", home),
            Some("/data/in".into())
        );
        assert_eq!(
            listed_download_dir("XDG_DOWNLOAD_DIR=\"$HOME/\"", home),
            None
        );
        assert_eq!(
            listed_download_dir("XDG_DOWNLOAD_DIR=\"relative\"", home),
            None
        );
        assert_eq!(listed_download_dir("", home), None);
    }
}
