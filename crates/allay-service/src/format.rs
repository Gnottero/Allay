//! Words for sizes and counts, and a line of progress.

use std::io::{IsTerminal, Write};
use std::time::{Duration, Instant};

use allay_core::Progress;

/// `1 file`, `2 files`.
pub fn count(number: u64, noun: &str) -> String {
    let plural = if number == 1 { "" } else { "s" };
    format!("{number} {noun}{plural}")
}

/// Formats a size with decimal units.
pub fn size(bytes: u64) -> String {
    if bytes < 1000 {
        return format!("{bytes} B");
    }
    let mut value = bytes as f64 / 1000.0;
    let mut unit = "kB";
    for next in ["MB", "GB", "TB"] {
        if value < 999.95 {
            break;
        }
        value /= 1000.0;
        unit = next;
    }
    format!("{value:.1} {unit}")
}

/// A single progress line on stderr, redrawn a few times a second.
pub struct Meter {
    started: Instant,
    drawn: Option<Instant>,
    terminal: bool,
    /// Bytes already there when this attempt began, which took no time.
    had: Option<u64>,
}

impl Default for Meter {
    fn default() -> Self {
        Self::new()
    }
}

impl Meter {
    /// Draws on the terminal, if stderr is one.
    pub fn new() -> Self {
        Self {
            started: Instant::now(),
            drawn: None,
            terminal: std::io::stderr().is_terminal(),
            had: None,
        }
    }

    /// Measures without drawing, for the service's log.
    pub fn quiet() -> Self {
        Self {
            terminal: false,
            ..Self::new()
        }
    }

    /// Takes note of progress, and draws it if due.
    pub fn update(&mut self, progress: Progress) {
        // The first report comes before anything is moved.
        self.had.get_or_insert(progress.bytes);
        let due = self
            .drawn
            .is_none_or(|at| at.elapsed() >= Duration::from_millis(200));
        let last = progress.files == progress.total_files && progress.bytes == progress.total_bytes;
        if !self.terminal || !(due || last) {
            return;
        }
        self.drawn = Some(Instant::now());
        let percent = (progress.bytes * 100)
            .checked_div(progress.total_bytes)
            .unwrap_or(100);
        eprint!(
            "\r\x1b[K{percent:3}%  {} of {}  {}/{} files  {}/s",
            size(progress.bytes),
            size(progress.total_bytes),
            progress.files,
            progress.total_files,
            size(self.rate(progress.bytes)),
        );
        let _ = std::io::stderr().flush();
    }

    /// Ends the progress line and returns how long it took and how fast it was.
    pub fn finish(self, bytes: u64) -> String {
        if self.drawn.is_some() {
            eprintln!();
        }
        let had = self.had.unwrap_or(0);
        let resumed = match had {
            0 => String::new(),
            had => format!(", resumed after {}", size(had)),
        };
        format!(
            "{} in {:.1} s ({}/s){resumed}",
            size(bytes),
            self.started.elapsed().as_secs_f64(),
            size(self.rate(bytes))
        )
    }

    fn rate(&self, bytes: u64) -> u64 {
        let moved = bytes.saturating_sub(self.had.unwrap_or(0));
        (moved as f64 / self.started.elapsed().as_secs_f64().max(0.001)) as u64
    }
}

#[cfg(test)]
mod tests {
    use super::size;

    #[test]
    fn formats_sizes() {
        assert_eq!(size(999), "999 B");
        assert_eq!(size(1500), "1.5 kB");
        assert_eq!(size(999_999), "1.0 MB");
        assert_eq!(size(2_000_000_000), "2.0 GB");
    }
}
