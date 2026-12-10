//! What the Android app can call. Kept small: the app asks the core for what it
//! needs and the core never calls back into platform code from here.

use std::path::Path;

use allay_service::Local;

uniffi::setup_scaffolding!();

/// What went wrong, in words fit for the user.
#[derive(Debug, uniffi::Error, PartialEq, Eq)]
pub enum AllayError {
    /// The state could not be opened or the key could not be made.
    Failed {
        /// Why. Not called `message`: that clashes with Kotlin's `Throwable`.
        reason: String,
    },
}

impl std::fmt::Display for AllayError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let Self::Failed { reason } = self;
        f.write_str(reason)
    }
}

/// The version of the Rust core.
#[uniffi::export]
pub fn core_version() -> String {
    env!("CARGO_PKG_VERSION").to_owned()
}

/// Opens this device's state in `dir`, making its key on the first call, and
/// returns the fingerprint other devices will see.
///
/// It runs the storage and the crypto of the core, so it is the first proof that
/// they work on the phone.
#[uniffi::export]
pub fn device_fingerprint(dir: String, name: String) -> Result<String, AllayError> {
    let local = Local::open(Path::new(&dir), name).map_err(|error| AllayError::Failed {
        reason: error.to_string(),
    })?;
    Ok(local.identity.fingerprint().to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_fingerprint_is_made_once_and_kept() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().to_str().unwrap().to_owned();
        let first = device_fingerprint(path.clone(), "phone".into()).unwrap();
        assert_eq!(first.len(), 64);
        assert_eq!(device_fingerprint(path, "phone".into()), Ok(first));
    }

    #[test]
    fn a_folder_that_cannot_be_used_is_an_error() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("file");
        std::fs::write(&file, "").unwrap();
        let path = file.to_str().unwrap().to_owned();
        assert!(device_fingerprint(path, "phone".into()).is_err());
    }
}
