//! This device: where it keeps its state, its key and its name.

use std::path::PathBuf;

pub use allay_service::Local;

use crate::Failure;

pub fn open() -> Result<Local, Failure> {
    let dir = state_dir()?;
    let name = rustix::system::uname()
        .nodename()
        .to_string_lossy()
        .into_owned();
    Local::open(&dir, name)
}

/// Whether a part of the desktop integration is wanted: it is unless its
/// variable says `off`.
pub fn enabled(variable: &str) -> bool {
    std::env::var_os(variable).is_none_or(|value| value != "off")
}

/// `$ALLAY_HOME`, else `allay` in the XDG data folder.
pub fn state_dir() -> Result<PathBuf, Failure> {
    let set = |name| std::env::var_os(name).filter(|value| !value.is_empty());
    if let Some(dir) = set("ALLAY_HOME") {
        return Ok(dir.into());
    }
    if let Some(data) = set("XDG_DATA_HOME") {
        return Ok(PathBuf::from(data).join("allay"));
    }
    let home = set("HOME").ok_or("neither ALLAY_HOME nor HOME is set")?;
    Ok(PathBuf::from(home).join(".local/share/allay"))
}
