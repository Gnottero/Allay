//! The service itself: who may send, what is asked, what is received. The
//! screen is the platform's, behind [`Ui`]; what talks to the service from
//! outside (a socket, an app) is the platform's too.

use std::cell::RefCell;
use std::collections::{BTreeMap, VecDeque};
use std::net::SocketAddr;
use std::path::PathBuf;
use std::rc::Rc;
use std::time::Duration;

use allay_core::{
    Content, Direction, IncomingText, Offer, Request, Session, displayable, pair_as_responder,
    web_link,
};
use allay_net::{Advertisement, Connection, Fingerprint, local_addresses};
use tokio::net::TcpStream;
use tokio::sync::{Semaphore, mpsc, oneshot};
use tokio::task::spawn_local;
use tokio::time::{Instant, sleep_until, timeout};
use tokio_rustls::server::TlsStream;

use crate::{
    Choice, Failure, Local, Peer, Pending, ReceivedText, Snapshot, Transfer, Ui, VISIBLE_FOR,
    Waiting, count, size,
};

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

/// The service, for one device on one port.
pub struct Engine<U: Ui> {
    /// This device.
    pub local: Local,
    /// Where received files go.
    pub dir: PathBuf,
    /// The port it listens on.
    pub port: u16,
    advertisement: Option<Advertisement>,
    active: Semaphore,
    ui: U,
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
pub struct Tracked<'a, U: Ui + 'static> {
    daemon: &'a Engine<U>,
    id: u32,
}

impl<U: Ui + 'static> Tracked<'_, U> {
    /// Reports how far the transfer has got.
    pub fn update(&self, bytes: u64, total: u64) {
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
            self.daemon.show();
        }
    }
}

impl<U: Ui + 'static> Drop for Tracked<'_, U> {
    fn drop(&mut self) {
        self.daemon.state.borrow_mut().transfers.remove(&self.id);
        self.daemon.show();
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
        let who = crate::stranger(claimed, address, peer);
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
                (format!("{who} offers {}", crate::describe(offer)), amount)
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

/// How a person asking to pair is spoken to.
pub trait PairTalk {
    /// Says that pairing waits on `port`.
    fn listening(&mut self, port: u16) -> impl Future<Output = Result<(), Failure>>;
    /// Shows the code and says whether the other device showed the same.
    fn code(&mut self, code: String) -> impl Future<Output = Result<bool, Failure>>;
    /// Resolves once whoever asked has gone.
    fn left(&mut self) -> impl Future<Output = ()>;
}

impl<U: Ui + 'static> Engine<U> {
    /// A service receiving into `dir`, listening on `port`.
    pub fn new(
        local: Local,
        dir: PathBuf,
        port: u16,
        advertisement: Option<Advertisement>,
        ui: U,
    ) -> Self {
        Self {
            local,
            dir,
            port,
            advertisement,
            active: Semaphore::new(MAX_ACTIVE),
            ui,
            state: RefCell::default(),
        }
    }

    /// Gives the screen back, to stop it.
    pub fn into_ui(self) -> U {
        self.ui
    }

    /// The screen, for what only it can do.
    pub fn ui(&self) -> &U {
        &self.ui
    }

    /// What waits for the user's word, by number.
    pub fn waiting(&self) -> Vec<(u32, String)> {
        self.state
            .borrow()
            .asking
            .iter()
            .map(|(&id, (asked, _))| (id, asked.what.clone()))
            .collect()
    }

    /// How long unpaired devices may still ask.
    pub fn visible(&self) -> Option<Duration> {
        let until = self.state.borrow().visible_until?;
        until
            .checked_duration_since(Instant::now())
            .filter(|left| !left.is_zero())
    }

    /// Announces the current devices and visibility.
    pub fn announce(&self) {
        let updated =
            crate::announcement(&self.local, self.visible().is_some()).and_then(|properties| {
                self.ui.announced(&properties);
                match &self.advertisement {
                    Some(advertisement) => advertisement.update(&properties),
                    None => Ok(()),
                }
            });
        if let Err(error) = updated {
            eprintln!("cannot update the announcement: {error}");
        }
    }

    /// Switches visibility to unpaired devices, for a while.
    pub fn set_visible(self: &Rc<Self>, on: bool) {
        let until = on.then(|| Instant::now() + VISIBLE_FOR);
        self.state.borrow_mut().visible_until = until;
        self.announce();
        self.show();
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
    fn show(&self) {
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
        self.ui.show(Snapshot {
            transfers: state.transfers.values().cloned().collect(),
            texts,
            folder: self.dir.display().to_string(),
            visible_until: state.visible_until.map(Instant::into_std),
            waiting,
        });
    }

    /// Shows a transfer until the returned value is dropped.
    pub fn track(&self, incoming: bool, peer: String, total: u64) -> Tracked<'_, U> {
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
        self.show();
        Tracked { daemon: self, id }
    }

    /// Deals with a request from start to end, reporting what goes wrong.
    pub async fn receive(self: Rc<Self>, waiting: Waiting) {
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
                let offered = crate::listed(&offer.names);
                let from = name.clone().unwrap_or_else(|| address.to_string());
                println!("{from} sends {}", crate::describe(offer));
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
                        meter
                            .get_or_insert_with(crate::Meter::quiet)
                            .update(progress)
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
                    crate::record(&self.local, Direction::Received, &source, content, why);
                    let body = match error {
                        allay_core::Error::Io(cut) if crate::intake::hung_up(cut) => match name {
                            // Only a paired sender's transfer is kept.
                            Some(_) => format!(
                                "{from} lost the connection. What arrived is kept: \
                                 sending again continues."
                            ),
                            None => format!("{from} lost the connection."),
                        },
                        other => format!("From {from}: {other}"),
                    };
                    self.ui.tell("Transfer failed", body);
                })?;
                let names = crate::stored_names(&paths);
                let content = Content::Files {
                    files,
                    bytes,
                    names: crate::listed(&names),
                    folder: Some(self.dir.display().to_string()),
                };
                // Before saying so, so that whoever hears can look it up.
                crate::record(&self.local, Direction::Received, &source, content, None);
                let summary = meter.map_or_else(|| size(bytes), |meter| meter.finish(bytes));
                println!("Received {summary} from {from}");
                self.ui.tell(
                    "Files received",
                    format!(
                        "{} from {from}: {}\nSaved in {}",
                        size(bytes),
                        crate::listed(&names),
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
        crate::record(&self.local, Direction::Received, &source, content, None);
        // The journal is kept on disk, and the words of a message are not ours
        // to keep.
        if self.ui.logs_output() {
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
        let link = web_link(&text).map(str::to_owned);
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
            self.ui.forget(old);
        }
        self.ui.text(id, body, link);
        self.show();
    }

    /// Does what was chosen in a notification or in the tray.
    /// Does what was chosen in a notification or in the tray.
    pub fn choose(self: &Rc<Self>, choice: Choice) {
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
                daemon.ui.open(wanted).await
            } else {
                daemon.ui.copy(wanted).await
            };
            if let Err(error) = done {
                eprintln!("{failed}: {error}");
                daemon.ui.tell(failed, error);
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
            self.ui.ask(id, asked.what.clone(), ASK_FOR);
            state.asking.insert(id, (asked, sender));
            (id, answer)
        };
        self.show();
        let answer = timeout(ASK_FOR, answer).await;
        self.state.borrow_mut().asking.remove(&id);
        self.ui.withdraw(id);
        self.show();
        match answer {
            Ok(Ok(true)) => Ok(()),
            Ok(Ok(false)) => Err("the receiver said no"),
            _ => Err("nobody answered"),
        }
    }

    /// Gives the user's word on a waiting request. False if none has that number.
    /// Gives the user's word on a waiting request. False if none has that number.
    pub fn answer(&self, id: u32, accept: bool) -> bool {
        let asked = self.state.borrow_mut().asking.remove(&id);
        self.show();
        asked.is_some_and(|(_, answer)| answer.send(accept).is_ok())
    }

    /// Hands a pairing connection to whoever waits for one.
    /// Hands a pairing connection to whoever waits for one.
    pub fn route(&self, address: SocketAddr, connection: Connection<Stream>) {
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

    /// Waits for a device to pair, talking to whoever asked through `talk`.
    pub async fn pair(self: &Rc<Self>, talk: &mut impl PairTalk) -> Result<String, Failure> {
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
        talk.listening(self.port).await?;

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
        let (pairing, peer) = tokio::select! {
            paired = timeout(PAIR_FOR, paired) => paired.map_err(|_| "nobody tried to pair")??,
            () = talk.left() => return Err("cancelled".into()),
        };

        let yes = talk.code(pairing.code()).await?;
        let mine = local_addresses(self.port);
        let details = pairing.finish(yes, &self.local.name, mine).await?;
        let name = crate::remember(&self.local, details, peer.0, None)?;
        println!("Paired with {name}");
        self.announce();
        Ok(name)
    }
}
