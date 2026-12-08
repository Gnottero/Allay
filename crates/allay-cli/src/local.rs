//! This device: where it keeps its state, its key and its name.

use std::path::PathBuf;
use std::sync::Arc;

use allay_core::Store;
use allay_net::Identity;

use crate::Failure;

pub struct Local {
    pub store: Store,
    pub identity: Arc<Identity>,
    pub name: String,
}

impl Local {
    pub fn open() -> Result<Self, Failure> {
        let dir = state_dir()?;
        let store = Store::open(&dir)
            .map_err(|e| format!("cannot use the folder {}: {e}", dir.display()))?;
        let key = store.secret("identity-key", Identity::generate_key)?;
        let identity = Arc::new(Identity::from_key(key)?);
        let name = rustix::system::uname()
            .nodename()
            .to_string_lossy()
            .into_owned();
        Ok(Self {
            store,
            identity,
            name,
        })
    }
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
