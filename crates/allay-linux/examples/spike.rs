//! Shows a tray icon and a notification with two buttons, then reports what was
//! clicked. Run with `cargo run --release -p allay-linux --example spike`.

use std::collections::HashMap;
use std::time::Duration;

use futures_util::StreamExt;
use ksni::TrayMethods;
use ksni::menu::StandardItem;
use zbus::zvariant::Value;

struct Icon {
    clicked: tokio::sync::mpsc::UnboundedSender<&'static str>,
}

impl ksni::Tray for Icon {
    fn id(&self) -> String {
        "allay-spike".into()
    }

    fn title(&self) -> String {
        "Allay spike".into()
    }

    fn icon_name(&self) -> String {
        "document-send".into()
    }

    fn menu(&self) -> Vec<ksni::MenuItem<Self>> {
        vec![
            StandardItem {
                label: "Test menu item".into(),
                activate: Box::new(|icon: &mut Self| {
                    let _ = icon.clicked.send("the tray menu item");
                }),
                ..Default::default()
            }
            .into(),
        ]
    }
}

#[tokio::main(flavor = "current_thread")]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let (clicked, mut clicks) = tokio::sync::mpsc::unbounded_channel();
    // Does not fail if the panel is not running yet.
    let tray = Icon { clicked }.assume_sni_available(true).spawn().await?;

    let connection = zbus::Connection::session().await?;
    let notifications = zbus::Proxy::new(
        &connection,
        "org.freedesktop.Notifications",
        "/org/freedesktop/Notifications",
        "org.freedesktop.Notifications",
    )
    .await?;
    let mut actions = notifications.receive_signal("ActionInvoked").await?;
    let hints: HashMap<&str, Value> = HashMap::new();
    let id: u32 = notifications
        .call(
            "Notify",
            &(
                "Allay",
                0u32,
                "document-send",
                "Allay spike",
                "Try the buttons (middle click, or dunstctl context)",
                &["accept", "Accept", "reject", "Reject"][..],
                hints,
                60_000i32,
            ),
        )
        .await?;
    println!("Tray icon shown and notification {id} sent. Stops after one minute.");

    let deadline = tokio::time::sleep(Duration::from_secs(60));
    tokio::pin!(deadline);
    loop {
        tokio::select! {
            Some(signal) = actions.next() => {
                let (from, action): (u32, String) = signal.body().deserialize()?;
                if from == id {
                    println!("Notification button: {action}");
                }
            }
            Some(what) = clicks.recv() => println!("Clicked {what}"),
            () = &mut deadline => break,
        }
    }
    tray.shutdown().await;
    Ok(())
}
