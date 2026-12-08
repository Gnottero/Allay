use crate::Failure;
use crate::local::Local;

pub fn list() -> Result<(), Failure> {
    let devices = Local::open()?.store.devices()?;
    if devices.is_empty() {
        println!("No paired devices. Pair one with `allay pair`.");
    }
    for device in devices {
        let print = device.fingerprint().to_string();
        let address = device.address.as_deref().unwrap_or("");
        println!("{:24} {}  {address}", device.name, &print[..16]);
    }
    Ok(())
}

pub fn forget(name: &str) -> Result<(), Failure> {
    if !Local::open()?.store.forget(name)? {
        return Err(format!("no paired device is called {name:?}").into());
    }
    println!("Forgot {name}");
    Ok(())
}
