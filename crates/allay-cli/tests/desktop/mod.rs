//! A private session bus with stand-ins for the notification server and the
//! panel, so that tests can read what would be shown and click on it.

pub mod panel;
pub mod tools;

use std::collections::HashMap;
use std::io::{BufRead, BufReader};
use std::process::{Child, Command, Stdio};
use std::sync::mpsc;
use std::time::Duration;

use tempfile::TempDir;
use zbus::zvariant::OwnedValue;

#[derive(Debug)]
pub enum Event {
    Shown(Note),
    Closed(u32),
}

#[derive(Debug)]
pub struct Note {
    pub id: u32,
    pub summary: String,
    pub body: String,
    /// Keys and labels, alternating.
    pub actions: Vec<String>,
}

struct Server {
    events: mpsc::Sender<Event>,
    last: u32,
}

#[zbus::interface(name = "org.freedesktop.Notifications")]
impl Server {
    fn get_capabilities(&self) -> Vec<String> {
        vec!["actions".into(), "body".into(), "body-markup".into()]
    }

    #[allow(clippy::too_many_arguments)]
    fn notify(
        &mut self,
        _app: String,
        _replaces: u32,
        _icon: String,
        summary: String,
        body: String,
        actions: Vec<String>,
        _hints: HashMap<String, OwnedValue>,
        _expire: i32,
    ) -> u32 {
        self.last += 1;
        let _ = self.events.send(Event::Shown(Note {
            id: self.last,
            summary,
            body,
            actions,
        }));
        self.last
    }

    fn close_notification(&mut self, id: u32) {
        let _ = self.events.send(Event::Closed(id));
    }
}

pub struct Desktop {
    bus: Child,
    _folder: TempDir,
    pub address: String,
    events: mpsc::Receiver<Event>,
    // Both are `None` until the notification server runs.
    sender: Option<mpsc::Sender<Event>>,
    clicks: Option<tokio::sync::mpsc::UnboundedSender<(u32, &'static str)>>,
}

impl Desktop {
    pub fn start() -> Self {
        let mut desktop = Self::without_server();
        desktop.serve();
        desktop
    }

    /// Only the bus, as early in a session.
    pub fn without_server() -> Self {
        // No service folders, so that nothing installed here is ever started.
        let folder = TempDir::new().unwrap();
        let config = folder.path().join("bus.conf");
        let text = format!(
            "<busconfig><type>session</type><listen>unix:dir={}</listen>\
             <auth>EXTERNAL</auth><policy context=\"default\">\
             <allow send_destination=\"*\" eavesdrop=\"true\"/><allow eavesdrop=\"true\"/>\
             <allow own=\"*\"/>\
             </policy></busconfig>",
            folder.path().display()
        );
        std::fs::write(&config, text).unwrap();
        let mut bus = Command::new("dbus-daemon")
            .arg(format!("--config-file={}", config.display()))
            .args(["--nofork", "--print-address"])
            .stdout(Stdio::piped())
            .spawn()
            .expect("these tests need dbus-daemon");
        let mut address = String::new();
        BufReader::new(bus.stdout.take().unwrap())
            .read_line(&mut address)
            .unwrap();
        let address = address.trim().to_owned();

        let (sender, events) = mpsc::channel();
        Self {
            bus,
            _folder: folder,
            address,
            events,
            sender: Some(sender),
            clicks: None,
        }
    }

    /// Starts the notification server.
    pub fn serve(&mut self) {
        let sender = self.sender.take().expect("already serving");
        let (clicks, mut clicked) = tokio::sync::mpsc::unbounded_channel();
        let (ready, started) = mpsc::channel();
        let at = self.address.clone();
        // On its own thread, as the tests block while the server must answer.
        std::thread::spawn(move || {
            let runtime = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .unwrap();
            runtime.block_on(async {
                let server = Server {
                    events: sender,
                    last: 0,
                };
                let path = "/org/freedesktop/Notifications";
                let name = "org.freedesktop.Notifications";
                let connection = zbus::connection::Builder::address(at.as_str())
                    .unwrap()
                    .name(name)
                    .unwrap()
                    .serve_at(path, server)
                    .unwrap()
                    .build()
                    .await
                    .unwrap();
                ready.send(()).unwrap();
                while let Some(click) = clicked.recv().await {
                    connection
                        .emit_signal(None::<()>, path, name, "ActionInvoked", &click)
                        .await
                        .unwrap();
                }
            });
        });
        started.recv().unwrap();
        self.clicks = Some(clicks);
    }

    pub fn next(&self) -> Event {
        self.events
            .recv_timeout(Duration::from_secs(20))
            .expect("expected something from the service")
    }

    /// Whether nothing more has happened. Only meaningful once whatever could
    /// have caused it has exited.
    pub fn is_quiet(&self) -> bool {
        self.events.try_recv().is_err()
    }

    pub fn shown(&self) -> Note {
        match self.next() {
            Event::Shown(note) => note,
            other => panic!("expected a notification, not {other:?}"),
        }
    }

    pub fn closed(&self) -> u32 {
        match self.next() {
            Event::Closed(id) => id,
            other => panic!("expected a notification to close, not {other:?}"),
        }
    }

    pub fn click(&self, id: u32, action: &'static str) {
        let clicks = self.clicks.as_ref().expect("no server to click on");
        clicks.send((id, action)).unwrap();
    }
}

impl Drop for Desktop {
    fn drop(&mut self) {
        let _ = self.bus.kill();
        let _ = self.bus.wait();
    }
}
