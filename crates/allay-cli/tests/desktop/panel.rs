//! A stand-in for the panel: it takes tray icons, reads their menus and clicks
//! in them.

use std::collections::HashMap;
use std::sync::mpsc;
use std::thread::sleep;
use std::time::{Duration, Instant};

use zbus::blocking::{Connection, connection::Builder};
use zbus::zvariant::{OwnedValue, Value};

const WATCHER: &str = "org.kde.StatusNotifierWatcher";

struct Watcher(mpsc::Sender<String>);

#[zbus::interface(name = "org.kde.StatusNotifierWatcher")]
impl Watcher {
    fn register_status_notifier_item(&self, service: String) {
        let _ = self.0.send(service);
    }

    #[zbus(property)]
    fn is_status_notifier_host_registered(&self) -> bool {
        true
    }
}

/// A menu entry.
#[derive(Debug)]
pub struct Entry {
    id: i32,
    pub label: String,
    pub enabled: bool,
    pub checked: bool,
    pub children: Vec<Entry>,
}

type Layout = (i32, HashMap<String, OwnedValue>, Vec<OwnedValue>);

impl Entry {
    fn read((id, properties, children): Layout) -> Self {
        let get = |name| properties.get(name).map(|value| &**value);
        Self {
            id,
            label: match get("label") {
                Some(Value::Str(label)) => label.to_string(),
                _ => String::new(),
            },
            enabled: !matches!(get("enabled"), Some(Value::Bool(false))),
            checked: matches!(get("toggle-state"), Some(Value::I32(1))),
            children: children
                .into_iter()
                .map(|child| Self::read(child.try_into().unwrap()))
                .collect(),
        }
    }

    /// The first entry below this one whose label starts with `label`.
    pub fn find(&self, label: &str) -> Option<&Entry> {
        self.children
            .iter()
            .find(|child| child.label.starts_with(label))
    }
}

/// The panel, holding the one icon that registered with it.
pub struct Panel {
    connection: Connection,
    item: String,
}

/// A running panel that has not been handed an icon yet.
pub struct Waiting {
    connection: Connection,
    items: mpsc::Receiver<String>,
}

impl Waiting {
    pub fn icon(self) -> Panel {
        let item = self
            .items
            .recv_timeout(Duration::from_secs(20))
            .expect("no icon registered");
        Panel {
            connection: self.connection,
            item,
        }
    }
}

impl Panel {
    /// Starts the panel. Do this before the service, unless a late panel is what
    /// is tested: the tray library misses one that appears just as it first
    /// looks.
    pub fn start(bus: &str) -> Waiting {
        let (registered, items) = mpsc::channel();
        let connection = Builder::address(bus)
            .unwrap()
            .name(WATCHER)
            .unwrap()
            .serve_at("/StatusNotifierWatcher", Watcher(registered))
            .unwrap()
            .build()
            .unwrap();
        Waiting { connection, items }
    }

    pub fn status(&self) -> String {
        self.property("Status").try_into().unwrap()
    }

    pub fn icon_name(&self) -> String {
        self.property("IconName").try_into().unwrap()
    }

    /// The sizes of the drawn icons.
    pub fn drawn(&self) -> Vec<i32> {
        let value = self.property("IconPixmap");
        let icons: Vec<(i32, i32, Vec<u8>)> = value.try_into().unwrap();
        icons.into_iter().map(|(width, ..)| width).collect()
    }

    fn property(&self, name: &str) -> OwnedValue {
        let reply = self
            .connection
            .call_method(
                Some(self.item.as_str()),
                "/StatusNotifierItem",
                Some("org.freedesktop.DBus.Properties"),
                "Get",
                &("org.kde.StatusNotifierItem", name),
            )
            .unwrap();
        reply.body().deserialize().unwrap()
    }

    pub fn menu(&self) -> Entry {
        let reply = self
            .connection
            .call_method(
                Some(self.item.as_str()),
                "/MenuBar",
                Some("com.canonical.dbusmenu"),
                "GetLayout",
                &(0i32, -1i32, Vec::<&str>::new()),
            )
            .unwrap();
        let (_, root): (u32, Layout) = reply.body().deserialize().unwrap();
        Entry::read(root)
    }

    /// Reads the menu until it is as wanted.
    pub fn menu_when(&self, wanted: impl Fn(&Entry) -> bool) -> Entry {
        let started = Instant::now();
        loop {
            let menu = self.menu();
            if wanted(&menu) {
                return menu;
            }
            assert!(started.elapsed() < Duration::from_secs(20), "{menu:#?}");
            sleep(Duration::from_millis(20));
        }
    }

    pub fn click(&self, entry: &Entry) {
        self.connection
            .call_method(
                Some(self.item.as_str()),
                "/MenuBar",
                Some("com.canonical.dbusmenu"),
                "Event",
                &(entry.id, "clicked", Value::from(0i32), 0u32),
            )
            .unwrap();
    }
}
