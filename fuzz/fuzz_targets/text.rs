//! What is done with received text: what reaches the browser is a web link, and
//! what is shown holds nothing that could drive a terminal.
#![no_main]

use allay_core::{displayable, web_link};
use libfuzzer_sys::fuzz_target;

fuzz_target!(|text: &str| {
    if let Some(link) = web_link(text) {
        let lower = link.to_ascii_lowercase();
        assert!(lower.starts_with("http://") || lower.starts_with("https://"));
        assert!(!link.chars().any(|c| c.is_control() || c.is_whitespace()));
    }
    let shown = displayable(text);
    assert!(!shown.chars().any(|c| c.is_control() && !"\n\t".contains(c)));
});
