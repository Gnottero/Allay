//! What a tap on received text does, through the desktop's own tools. Neither is
//! given to a shell.
//!
//! Both leave processes behind: `wl-copy` one that holds the clipboard, and
//! `xdg-open` perhaps the browser. systemd stops everything a service started
//! along with it, so under a service each tool is given a scope of its own.

use std::io::{self, Write};
use std::os::unix::process::CommandExt;
use std::process::{Command, Stdio};

use tokio::task::spawn_blocking;

/// Puts `text` on the clipboard with `wl-copy`.
pub async fn copy(text: String) -> Result<(), String> {
    let mut command = tool("wl-copy");
    // Without a type it is guessed from the contents, and a peer's markup could
    // then be pasted as rich text.
    command.args(["--type", "text/plain;charset=utf-8"]);
    // On the input, never as an argument, which could pass for an option.
    run("wl-copy", command, Some(text)).await
}

/// Opens a web link with `xdg-open`. Give it only what
/// [`allay_core::web_link`] returned.
pub async fn open(link: String) -> Result<(), String> {
    let mut command = tool("xdg-open");
    command.arg(link);
    run("xdg-open", command, None).await
}

/// The command that runs `name`, ready for its arguments.
fn tool(name: &str) -> Command {
    // Set by systemd for what a service runs. A tool that is missing is run
    // directly, so that the error says which.
    let service = std::env::var_os("INVOCATION_ID").is_some();
    if !(service && installed(name) && installed("systemd-run")) {
        return Command::new(name);
    }
    let mut command = Command::new("systemd-run");
    command.args(["--user", "--scope", "--collect", "--quiet"]);
    // Without one, systemd describes the scope by its whole command line and
    // writes that to the journal, a received link included.
    command.arg(format!("--description=Allay: {name}"));
    command.args(["--", name]);
    command
}

fn installed(name: &str) -> bool {
    let path = std::env::var_os("PATH").unwrap_or_default();
    std::env::split_paths(&path).any(|folder| folder.join(name).is_file())
}

async fn run(name: &str, mut command: Command, input: Option<String>) -> Result<(), String> {
    command
        // What is left behind must keep no pipe of ours, nor be stopped by
        // Ctrl+C meant for the service.
        .process_group(0)
        .stdin(if input.is_some() {
            Stdio::piped()
        } else {
            Stdio::null()
        })
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    // `xdg-open` may last as long as the browser it starts.
    let ran = spawn_blocking(move || {
        let mut child = command.spawn()?;
        let written = match (child.stdin.take(), input) {
            (Some(mut pipe), Some(input)) => pipe.write_all(input.as_bytes()),
            _ => Ok(()),
        };
        let status = child.wait()?;
        written?;
        Ok::<_, io::Error>(status)
    });
    match ran.await {
        Ok(Ok(status)) if status.success() => Ok(()),
        Ok(Ok(status)) => Err(format!("{name} failed ({status})")),
        Ok(Err(error)) => Err(format!("cannot run {name}: {error}")),
        Err(error) => Err(error.to_string()),
    }
}
