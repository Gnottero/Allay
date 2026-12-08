//! A path that is accepted cannot leave the folder it is joined to, and can be
//! printed.
#![no_main]

use std::path::{Component, Path};

use allay_proto::{MAX_DEPTH, MAX_NAME_LEN, MAX_PATH_LEN, RelPath};
use libfuzzer_sys::fuzz_target;

fuzz_target!(|text: &str| {
    let Ok(path) = RelPath::parse(text) else {
        return;
    };
    assert_eq!(path.as_str(), text);
    assert!(text.len() <= MAX_PATH_LEN);
    assert!(!text.chars().any(char::is_control));
    let parts: Vec<_> = Path::new(text).components().collect();
    // One component for each name, so none was `.`, empty or a root.
    assert_eq!(parts.len(), text.split('/').count());
    assert!(parts.len() <= MAX_DEPTH);
    for part in parts {
        let Component::Normal(name) = part else {
            panic!("{part:?}");
        };
        assert!(name.len() <= MAX_NAME_LEN);
    }
});
