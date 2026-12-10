//! The service: receives in the background and takes orders over the control
//! socket.

use std::fs::{self, DirBuilder, File, Permissions};
use std::os::unix::fs::{DirBuilderExt, MetadataExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::Duration;

use allay_core::remove_stale_partials;
use allay_linux::{Notifications, Snapshot, Tray};
use allay_net::{Listener, Purpose};
use allay_service::{self as intake, Arrival, Engine, Failure, KEEP_PARTIAL, PairTalk, Ui};
use tokio::io::AsyncReadExt;
use tokio::net::{UnixListener, UnixStream};
use tokio::signal::unix::{SignalKind, signal};
use tokio::task::{LocalSet, spawn_local};
use tokio::time::interval;

use crate::control::{self, Reply, Request as Order, Status};
use crate::local::{self, enabled};
use crate::{args, discover};

/// The Linux desktop as the service's screen.
struct Desktop {
    notifications: Notifications,
    tray: Tray,
}

impl Ui for Desktop {
    fn ask(&self, request: u32, body: String, open_for: Duration) {
        self.notifications.ask(request, body, open_for);
    }
    fn withdraw(&self, request: u32) {
        self.notifications.withdraw(request);
    }
    fn text(&self, text: u32, body: String, link: Option<String>) {
        self.notifications.text(text, body, link.is_some());
    }
    fn forget(&self, text: u32) {
        self.notifications.forget(text);
    }
    fn tell(&self, summary: &'static str, body: String) {
        self.notifications.tell(summary, body);
    }
    fn show(&self, snapshot: Snapshot) {
        self.tray.show(snapshot);
    }
    async fn copy(&self, text: String) -> Result<(), String> {
        allay_linux::copy(text).await
    }
    async fn open(&self, link: String) -> Result<(), String> {
        allay_linux::open(link).await
    }
    fn logs_output(&self) -> bool {
        logging_to_journal()
    }
}

type Daemon = Engine<Desktop>;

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
    let desktop = Desktop {
        notifications: desktop,
        tray,
    };
    let daemon = Rc::new(Engine::new(local, dir, port, advertisement, desktop));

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
                    spawn_local(obey(Rc::clone(&daemon), client?.0));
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
        let Desktop {
            notifications,
            tray,
        } = daemon.into_ui();
        tray.stop().await;
        notifications.stop().await;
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

/// Serves one command line client.
async fn obey(daemon: Rc<Daemon>, mut client: UnixStream) {
    // The folder already keeps others out; this does not depend on it.
    let allowed = client
        .peer_cred()
        .is_ok_and(|peer| own_uid() == Some(peer.uid()));
    if !allowed {
        return;
    }
    let _ = converse(&daemon, &mut client).await;
}

/// Shows a send made by another `allay` process until it hangs up.
async fn follow(daemon: &Daemon, client: &mut UnixStream, to: String) -> Result<(), Failure> {
    let tracked = daemon.track(false, to.chars().take(64).collect(), 0);
    while let Order::Progress { bytes, total } = control::read(client).await? {
        tracked.update(bytes, total);
    }
    Ok(())
}

async fn converse(daemon: &Rc<Daemon>, client: &mut UnixStream) -> Result<(), Failure> {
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
            Order::Status => Reply::Status(status(daemon)),
            Order::Answer { id, accept } => {
                if daemon.answer(id, accept) {
                    Reply::Done
                } else {
                    let message = format!("nothing is waiting with number {id}");
                    Reply::Error { message }
                }
            }
            Order::Visible { on } => {
                daemon.set_visible(on);
                Reply::Done
            }
            Order::Reload => {
                daemon.announce();
                Reply::Done
            }
            Order::Sending { to } => return follow(daemon, client, to).await,
            Order::Pair => match daemon.pair(&mut Asker(client)).await {
                Ok(name) => Reply::Paired { name },
                Err(error) => Reply::Error {
                    message: error.to_string(),
                },
            },
            Order::Hello { .. } | Order::Confirm { .. } | Order::Progress { .. } => Reply::Error {
                message: "unexpected request".into(),
            },
        };
        control::write(client, &reply).await?;
    }
}

fn status(daemon: &Daemon) -> Status {
    Status {
        dir: daemon.dir.display().to_string(),
        port: daemon.port,
        visible: daemon.visible().map(|left| left.as_secs()),
        waiting: daemon.waiting(),
    }
}

/// The command line client that asked to pair.
struct Asker<'a>(&'a mut UnixStream);

impl PairTalk for Asker<'_> {
    async fn listening(&mut self, port: u16) -> Result<(), Failure> {
        Ok(control::write(self.0, &Reply::Listening { port }).await?)
    }

    async fn code(&mut self, code: String) -> Result<bool, Failure> {
        control::write(self.0, &Reply::Code { code }).await?;
        let Order::Confirm { yes } = control::read(self.0).await? else {
            return Err("expected an answer".into());
        };
        Ok(yes)
    }

    async fn left(&mut self) {
        // The client sends nothing until asked, so this means it left.
        let mut gone = [0];
        let _ = self.0.read(&mut gone).await;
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
