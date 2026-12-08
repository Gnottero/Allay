//! Choosing from a list in the desktop's launcher, in its `dmenu` mode, or in a
//! `zenity` dialog.

use std::io::{self, Write};
use std::process::{Command, Stdio};

use tokio::task::spawn_blocking;

type Launcher = (&'static str, &'static [&'static str]);

const ROFI: Launcher = ("rofi", &["-dmenu", "-i", "-no-custom", "-p", "Send to"]);
const FUZZEL: Launcher = ("fuzzel", &["--dmenu", "--prompt", "Send to "]);
const WOFI: Launcher = ("wofi", &["--dmenu", "--insensitive", "--prompt", "Send to"]);
const ZENITY: Launcher = (
    "zenity",
    &["--list", "--title=Send with Allay", "--column=Send to"],
);

/// In the order to try them; the first one installed is used. GNOME's compositor
/// gives the others no way to show themselves, so there the dialog comes first.
fn launchers(desktop: &str) -> [Launcher; 4] {
    if desktop.split(':').any(|name| name == "GNOME") {
        [ZENITY, ROFI, FUZZEL, WOFI]
    } else {
        [ROFI, FUZZEL, WOFI, ZENITY]
    }
}

/// Offers `entries`, one per line, and returns the position of the chosen one,
/// or `None` if the launcher was closed without choosing. Entries must hold no
/// line breaks.
pub async fn pick(entries: Vec<String>) -> Result<Option<usize>, String> {
    let desktop = std::env::var("XDG_CURRENT_DESKTOP").unwrap_or_default();
    spawn_blocking(move || {
        for (name, args) in launchers(&desktop) {
            match run(name, args, &entries) {
                Err(error) if error.kind() == io::ErrorKind::NotFound => continue,
                chosen => return chosen.map_err(|error| format!("cannot run {name}: {error}")),
            }
        }
        Err("no launcher found: install zenity, rofi, fuzzel or wofi".to_owned())
    })
    .await
    .map_err(|error| error.to_string())?
}

fn run(name: &str, args: &[&str], entries: &[String]) -> io::Result<Option<usize>> {
    let mut child = Command::new(name)
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()?;
    if let Some(mut pipe) = child.stdin.take() {
        // A launcher closed early reads no more, which is the user's choice.
        let _ = pipe.write_all(entries.join("\n").as_bytes());
    }
    let out = child.wait_with_output()?;
    if !out.status.success() {
        return Ok(None);
    }
    // Some launchers hand back whatever was typed, which chooses nothing.
    let chosen = String::from_utf8_lossy(&out.stdout);
    Ok(entries
        .iter()
        .position(|e| e == chosen.trim_end_matches('\n')))
}
