//! What a device remembers: its key and the devices it is paired with.

use std::fs::{self, DirBuilder, File, OpenOptions, Permissions};
use std::io::{self, Write};
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};

use allay_proto::Fingerprint;
use minicbor::{Decode, Encode};
use rustix::fs::{FlockOperation, flock};

use crate::displayable;
use crate::send::printable;

const DEVICES: &str = "devices";

/// A paired device.
#[derive(Debug, Clone, PartialEq, Eq, Encode, Decode)]
pub struct Device {
    /// What the user calls it.
    #[n(0)]
    pub name: String,
    /// Hash of its public key: this is what makes it trusted.
    #[cbor(n(1), with = "minicbor::bytes")]
    pub key_hash: [u8; 32],
    /// Made by the other device for this pairing: lets us recognise it.
    #[cbor(n(2), with = "minicbor::bytes")]
    pub their_key: [u8; 32],
    // Number 3 was used by a single address and must not be reused.
    /// Made by us for this pairing: lets the other device recognise us.
    #[cbor(n(4), with = "minicbor::bytes")]
    pub our_key: [u8; 32],
    /// Addresses the device reported, newest first.
    #[n(5)]
    pub addresses: Option<Vec<String>>,
    /// Addresses the user added.
    #[n(6)]
    pub manual: Option<Vec<String>>,
}

impl Device {
    /// Hash of the device's public key.
    pub fn fingerprint(&self) -> Fingerprint {
        Fingerprint(self.key_hash)
    }

    /// Every address worth trying, the user's first.
    pub fn candidates(&self) -> Vec<String> {
        let known = self.manual.iter().chain(&self.addresses);
        known.flatten().cloned().collect()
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

    /// The folder itself.
    pub(crate) fn dir(&self) -> &Path {
        &self.dir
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
        // Addresses the user added survive pairing again.
        let same = devices
            .iter()
            .find(|other| other.key_hash == device.key_hash);
        device.manual = device
            .manual
            .or_else(|| same.and_then(|old| old.manual.clone()));
        devices.retain(|other| other.key_hash != device.key_hash);
        device.name = unique(&device.name, &devices);
        let name = device.name.clone();
        devices.push(device);
        self.save(&devices)?;
        Ok(name)
    }

    /// Gives a device another name. Returns the name it was stored under, made
    /// unique like a paired one, or None if there is no device called `old`.
    pub fn rename(&self, old: &str, new: &str) -> io::Result<Option<String>> {
        let _lock = self.lock()?;
        let mut devices = self.devices()?;
        let Some(at) = devices.iter().position(|d| d.name == old) else {
            return Ok(None);
        };
        let mut device = devices.remove(at);
        device.name = unique(new, &devices);
        let name = device.name.clone();
        devices.insert(at, device);
        self.save(&devices)?;
        Ok(Some(name))
    }

    /// Records addresses a paired device reported, ahead of older ones.
    pub fn learn_addresses(&self, fingerprint: Fingerprint, fresh: &[String]) -> io::Result<()> {
        let _lock = self.lock()?;
        let mut devices = self.devices()?;
        let Some(device) = devices.iter_mut().find(|d| d.key_hash == fingerprint.0) else {
            return Ok(());
        };
        let mut merged: Vec<String> = Vec::new();
        // The fresh list can repeat itself: the address that worked is often one
        // the device reports too.
        for address in fresh.iter().chain(device.addresses.iter().flatten()) {
            if !merged.contains(address) {
                merged.push(address.clone());
            }
        }
        merged.truncate(12);
        let merged = Some(merged).filter(|list| !list.is_empty());
        if merged == device.addresses {
            return Ok(());
        }
        device.addresses = merged;
        self.save(&devices)
    }

    /// Adds an address the user knows, such as a VPN host name. Returns false if
    /// there is no device by that name.
    pub fn add_address(&self, name: &str, address: &str) -> io::Result<bool> {
        let _lock = self.lock()?;
        let mut devices = self.devices()?;
        let Some(device) = devices.iter_mut().find(|d| d.name == name) else {
            return Ok(false);
        };
        let manual = device.manual.get_or_insert_default();
        if !manual.iter().any(|known| known == address) {
            manual.push(address.to_owned());
            self.save(&devices)?;
        }
        Ok(true)
    }

    /// Stops trusting a device. Returns false if there is none by that name.
    ///
    /// Its discovery keys go with it; other pairings have their own and are not
    /// affected.
    pub fn forget(&self, name: &str) -> io::Result<bool> {
        let _lock = self.lock()?;
        let mut devices = self.devices()?;
        let before = devices.len();
        devices.retain(|device| device.name != name);
        if devices.len() == before {
            return Ok(false);
        }
        self.save(&devices)?;
        Ok(true)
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

/// `wanted`, cleaned and shortened, with a number added if another device in
/// `devices` already has that name. Characters that reorder text go too, so that
/// two names that look the same are the same.
fn unique(wanted: &str, devices: &[Device]) -> String {
    let wanted: String = printable(&displayable(wanted))
        .trim()
        .chars()
        .take(64)
        .collect();
    let wanted = if wanted.is_empty() {
        "device".to_owned()
    } else {
        wanted
    };
    let mut name = wanted.clone();
    let mut number = 1;
    while devices.iter().any(|other| other.name == name) {
        number += 1;
        name = format!("{wanted}-{number}");
    }
    name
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
