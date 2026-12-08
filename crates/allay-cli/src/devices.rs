use crate::local::Local;
use crate::{Failure, control};

pub fn list() -> Result<(), Failure> {
    let devices = Local::open()?.store.devices()?;
    if devices.is_empty() {
        println!("No paired devices. Pair one with `allay pair`.");
    }
    for device in devices {
        let print = device.fingerprint().to_string();
        println!(
            "{:24} {}  {}",
            device.name,
            &print[..16],
            device.candidates().join(", ")
        );
    }
    Ok(())
}

pub fn add_address(name: &str, address: &str) -> Result<(), Failure> {
    if !Local::open()?.store.add_address(name, address)? {
        return Err(format!("no paired device is called {name:?}").into());
    }
    println!("Will try {name} at {address}");
    Ok(())
}

pub async fn forget(name: &str) -> Result<(), Failure> {
    if !Local::open()?.store.forget(name)? {
        return Err(format!("no paired device is called {name:?}").into());
    }
    control::reload().await;
    println!("Forgot {name}");
    Ok(())
}
