//! What a tap on received text does, through the desktop's own tools. Neither is
//! given to a shell.

use std::io::{self, Write};
use std::os::unix::process::CommandExt;
use std::process::{Command, Stdio};

use tokio::task::spawn_blocking;

/// Puts `text` on the clipboard with `wl-copy`.
pub async fn copy(text: String) -> Result<(), String> {
    let mut command = Command::new("wl-copy");
    // Without a type it is guessed from the contents, and a peer's markup could
    // then be pasted as rich text.
    command.args(["--type", "text/plain;charset=utf-8"]);
    // On the input, never as an argument, which could pass for an option.
    run(command, Some(text)).await
}

/// Opens a web link with `xdg-open`. Give it only what
/// [`allay_core::web_link`] returned.
pub async fn open(link: String) -> Result<(), String> {
    let mut command = Command::new("xdg-open");
    command.arg(link);
    run(command, None).await
}

async fn run(mut command: Command, input: Option<String>) -> Result<(), String> {
    let name = command.get_program().to_string_lossy().into_owned();
    command
        // `wl-copy` leaves a process behind that holds the clipboard. It must
        // keep no pipe of ours, nor be stopped by Ctrl+C meant for the service.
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
