//! Local time, from the system's own `date`.

use std::io::Write;
use std::process::{Command, Stdio};

/// Each moment, in seconds since 1970, as local date and time. Without a working
/// `date`, the seconds themselves.
pub fn local_times(seconds: &[u64]) -> Vec<String> {
    formatted(seconds)
        .filter(|times| times.len() == seconds.len())
        .unwrap_or_else(|| seconds.iter().map(|s| format!("@{s}")).collect())
}

fn formatted(seconds: &[u64]) -> Option<Vec<String>> {
    let asked: String = seconds.iter().map(|s| format!("@{s}\n")).collect();
    let mut date = Command::new("date")
        .args(["--file=-", "+%Y-%m-%d %H:%M"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    let mut input = date.stdin.take()?;
    // Written from the side: a long list would fill both pipes.
    let output = std::thread::scope(|scope| {
        scope.spawn(move || input.write_all(asked.as_bytes()));
        date.wait_with_output()
    })
    .ok()?;
    let times = String::from_utf8(output.stdout).ok()?;
    output
        .status
        .success()
        .then(|| times.lines().map(str::to_owned).collect())
}
