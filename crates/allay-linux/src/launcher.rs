//! Choosing from a list in the desktop's launcher, in its `dmenu` mode, or in a
//! `zenity` dialog.

use std::ffi::OsStr;
use std::io::{self, Write};
use std::process::{Command, Stdio};

use tokio::task::spawn_blocking;

use crate::installed;

type Launcher = (&'static str, &'static [&'static str]);

// Only rofi and zenity are asked to allow several choices.
const ROFI: Launcher = (
    "rofi",
    &[
        "-dmenu",
        "-i",
        "-no-custom",
        "-multi-select",
        "-p",
        "Send to",
        "-mesg",
        "Shift+Enter marks several",
    ],
);
const FUZZEL: Launcher = ("fuzzel", &["--dmenu", "--prompt", "Send to "]);
const WOFI: Launcher = ("wofi", &["--dmenu", "--insensitive", "--prompt", "Send to"]);
const ZENITY: Launcher = (
    "zenity",
    &[
        "--list",
        "--title=Send with Allay",
        "--text=Ctrl+click chooses several",
        "--column=Send to",
        "--multiple",
        // A real line break: no shell is involved.
        "--separator=\n",
    ],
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

/// The launcher [`pick`] would use on `desktop`, if any is on `path`.
pub fn launcher(desktop: &str, path: &OsStr) -> Option<&'static str> {
    let mut names = launchers(desktop).into_iter().map(|(name, _)| name);
    names.find(|name| installed(name, path))
}

/// Offers `entries`, one per line, and returns the positions of the chosen ones,
/// none if the launcher was closed without choosing. Entries must hold no line
/// breaks.
pub async fn pick(entries: Vec<String>) -> Result<Vec<usize>, String> {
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

fn run(name: &str, args: &[&str], entries: &[String]) -> io::Result<Vec<usize>> {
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
        return Ok(Vec::new());
    }
    // Some launchers hand back whatever was typed, which chooses nothing.
    let chosen = String::from_utf8_lossy(&out.stdout);
    let mut positions: Vec<usize> = chosen
        .lines()
        .filter_map(|line| entries.iter().position(|e| e == line))
        .collect();
    positions.sort_unstable();
    positions.dedup();
    Ok(positions)
}
