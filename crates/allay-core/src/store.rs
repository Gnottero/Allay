//! What a device remembers: its secrets and the devices it is paired with.

use std::fs::{self, DirBuilder, File, OpenOptions, Permissions};
use std::io::{self, Write};
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};

use allay_proto::Fingerprint;
use minicbor::{Decode, Encode};
use rustix::fs::{FlockOperation, flock};

use crate::random::random;
use crate::send::printable;

const DEVICES: &str = "devices";
const DISCOVERY_KEY: &str = "discovery-key";

/// A paired device.
#[derive(Debug, Clone, PartialEq, Eq, Encode, Decode)]
pub struct Device {
    /// What the user calls it.
    #[n(0)]
    pub name: String,
    /// Hash of its public key: this is what makes it trusted.
    #[cbor(n(1), with = "minicbor::bytes")]
    pub key_hash: [u8; 32],
    /// Lets us recognise it on a network.
    #[cbor(n(2), with = "minicbor::bytes")]
    pub discovery_key: [u8; 32],
    /// Where it was last reached, if known.
    #[n(3)]
    pub address: Option<String>,
}

impl Device {
    /// Hash of the device's public key.
    pub fn fingerprint(&self) -> Fingerprint {
        Fingerprint(self.key_hash)
    }
}

/// A private folder holding a device's state.
#[derive(Debug, Clone)]
pub struct Store {
    dir: PathBuf,
}

impl Store {
    /// Opens `dir`, creating it readable by its owner only.
    pub fn open(dir: impl Into<PathBuf>) -> io::Result<Self> {
        let dir = dir.into();
        DirBuilder::new().recursive(true).mode(0o700).create(&dir)?;
        fs::set_permissions(&dir, Permissions::from_mode(0o700))?;
        Ok(Self { dir })
    }

    /// The secret called `name`, made by `make` the first time.
    pub fn secret(
        &self,
        name: &str,
        make: impl FnOnce() -> io::Result<Vec<u8>>,
    ) -> io::Result<Vec<u8>> {
        let _lock = self.lock()?;
        let path = self.dir.join(name);
        match fs::read(&path) {
            Ok(secret) => Ok(secret),
            Err(e) if e.kind() == io::ErrorKind::NotFound => {
                let secret = make()?;
                write_private(&path, &secret)?;
                Ok(secret)
            }
            Err(e) => Err(e),
        }
    }

    /// The key that paired devices use to recognise this one.
    pub fn discovery_key(&self) -> io::Result<[u8; 32]> {
        self.secret(DISCOVERY_KEY, || Ok(random()?.to_vec()))?
            .try_into()
            .map_err(|_| io::Error::other("the discovery key is damaged"))
    }

    /// Every paired device.
    pub fn devices(&self) -> io::Result<Vec<Device>> {
        match fs::read(self.dir.join(DEVICES)) {
            Ok(bytes) => minicbor::decode(&bytes)
                .map_err(|e| io::Error::other(format!("the device list is damaged: {e}"))),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(Vec::new()),
            Err(e) => Err(e),
        }
    }

    /// The paired device with this key, if any.
    pub fn device(&self, fingerprint: Fingerprint) -> io::Result<Option<Device>> {
        let mut devices = self.devices()?.into_iter();
        Ok(devices.find(|device| device.key_hash == fingerprint.0))
    }

    /// Adds a device, or replaces the one with the same key. Returns the name it
    /// was stored under, which is made unique.
    pub fn remember(&self, mut device: Device) -> io::Result<String> {
        let _lock = self.lock()?;
        let mut devices = self.devices()?;
        devices.retain(|other| other.key_hash != device.key_hash);

        let wanted: String = printable(&device.name).trim().chars().take(64).collect();
        let wanted = if wanted.is_empty() {
            "device".to_owned()
        } else {
            wanted
        };
        device.name = wanted.clone();
        let mut number = 1;
        while devices.iter().any(|other| other.name == device.name) {
            number += 1;
            device.name = format!("{wanted}-{number}");
        }

        let name = device.name.clone();
        devices.push(device);
        self.save(&devices)?;
        Ok(name)
    }

    /// Stops trusting a device. Returns false if there is none by that name.
    ///
    /// The discovery key is replaced, so the forgotten device can no longer
    /// recognise this one. Other paired devices learn the new key when paired
    /// again.
    pub fn forget(&self, name: &str) -> io::Result<bool> {
        let _lock = self.lock()?;
        let mut devices = self.devices()?;
        let before = devices.len();
        devices.retain(|device| device.name != name);
        if devices.len() == before {
            return Ok(false);
        }
        self.save(&devices)?;
        match fs::remove_file(self.dir.join(DISCOVERY_KEY)) {
            Err(e) if e.kind() != io::ErrorKind::NotFound => Err(e),
            _ => Ok(true),
        }
    }

    fn save(&self, devices: &[Device]) -> io::Result<()> {
        // Writing into a Vec cannot fail.
        let bytes = minicbor::to_vec(devices).expect("encoding to memory");
        write_private(&self.dir.join(DEVICES), &bytes)
    }

    /// Keeps other processes out until the returned file is dropped.
    fn lock(&self) -> io::Result<File> {
        let file = OpenOptions::new()
            .create(true)
            .truncate(false)
            .write(true)
            .mode(0o600)
            .open(self.dir.join("lock"))?;
        flock(&file, FlockOperation::LockExclusive)?;
        Ok(file)
    }
}

/// Replaces `path` as a whole, readable by its owner only.
fn write_private(path: &Path, bytes: &[u8]) -> io::Result<()> {
    static NEXT: AtomicU32 = AtomicU32::new(0);
    let temporary = path.with_extension(format!(
        "tmp-{}-{}",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    ));
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&temporary)?;
    let written = file
        .write_all(bytes)
        .and_then(|()| file.sync_all())
        .and_then(|()| fs::rename(&temporary, path));
    if written.is_err() {
        let _ = fs::remove_file(&temporary);
    }
    written
}
