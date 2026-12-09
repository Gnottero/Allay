use std::io::{IsTerminal, Write};
use std::time::{Duration, Instant};

use allay_core::Progress;
use allay_service::size;

/// A single progress line on stderr, redrawn a few times a second.
pub struct Meter {
    started: Instant,
    drawn: Option<Instant>,
    terminal: bool,
    /// Bytes already there when this attempt began, which took no time.
    had: Option<u64>,
}

impl Meter {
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
