//! What the desktop session offers.

use std::ffi::OsStr;

use zbus::{Connection, Proxy};

/// Whether a program called `name` is in one of the folders of `path`.
pub fn installed(name: &str, path: &OsStr) -> bool {
    std::env::split_paths(path).any(|folder| folder.join(name).is_file())
}

/// Parts of the desktop that Allay talks to over the session bus.
#[derive(Debug)]
pub struct Services {
    /// Something shows notifications, or is started when one is sent.
    pub notifications: bool,
    /// A panel takes tray icons.
    pub tray: bool,
}

/// Asks the session bus what is there. The error says why it cannot be asked.
pub async fn services() -> Result<Services, String> {
    ask().await.map_err(|error| error.to_string())
}

async fn ask() -> zbus::Result<Services> {
    const NOTIFICATIONS: &str = "org.freedesktop.Notifications";
    let connection = Connection::session().await?;
    let bus = Proxy::new(
        &connection,
        "org.freedesktop.DBus",
        "/org/freedesktop/DBus",
        "org.freedesktop.DBus",
    )
    .await?;
    let owned: bool = bus.call("NameHasOwner", &NOTIFICATIONS).await?;
    let startable: Vec<String> = bus.call("ListActivatableNames", &()).await?;
    Ok(Services {
        notifications: owned || startable.iter().any(|name| name == NOTIFICATIONS),
        tray: bus
            .call("NameHasOwner", &"org.kde.StatusNotifierWatcher")
            .await?,
    })
}
