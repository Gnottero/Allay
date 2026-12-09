//! This device: its state, its key and its name.

use std::path::Path;
use std::sync::Arc;

use allay_core::Store;
use allay_net::Identity;

/// Errors only ever reach the user as text.
type Failure = Box<dyn std::error::Error>;

/// The state of this device.
pub struct Local {
    /// Paired devices and history.
    pub store: Store,
    /// Its key and certificate.
    pub identity: Arc<Identity>,
    /// What it is called to others.
    pub name: String,
}

impl Local {
    /// Opens the state kept in `dir`, making the device's key if it has none.
    pub fn open(dir: &Path, name: String) -> Result<Self, Failure> {
        let store = Store::open(dir)
            .map_err(|e| format!("cannot use the folder {}: {e}", dir.display()))?;
        let key = store.secret("identity-key", Identity::generate_key)?;
        let identity = Arc::new(Identity::from_key(key)?);
        Ok(Self {
            store,
            identity,
            name,
        })
    }
}
