//! Announcing and finding devices with mDNS.

use std::collections::HashMap;
use std::io;
use std::net::{IpAddr, SocketAddr};

use mdns_sd::{ServiceDaemon, ServiceEvent, ServiceInfo};

const SERVICE: &str = "_allay._tcp.local.";

fn other(error: mdns_sd::Error) -> io::Error {
    io::Error::other(format!("discovery: {error}"))
}

/// Announces this device until dropped.
pub struct Advertisement {
    daemon: ServiceDaemon,
    /// Random, so that the announcement does not carry the host name.
    instance: String,
    port: u16,
}

impl Advertisement {
    /// Announces `properties` and the port listened on.
    pub fn start(port: u16, properties: &[(String, String)]) -> io::Result<Self> {
        let mut random = [0; 8];
        ::aws_lc_rs::rand::fill(&mut random).map_err(|_| io::Error::other("no randomness"))?;
        let instance = format!("allay-{:016x}", u64::from_ne_bytes(random));
        let daemon = ServiceDaemon::new().map_err(other)?;
        let advertisement = Self {
            daemon,
            instance,
            port,
        };
        advertisement.update(properties)?;
        Ok(advertisement)
    }

    /// Replaces what is announced.
    pub fn update(&self, properties: &[(String, String)]) -> io::Result<()> {
        let host = format!("{}.local.", self.instance);
        let properties: HashMap<String, String> = properties.iter().cloned().collect();
        let info = ServiceInfo::new(SERVICE, &self.instance, &host, "", self.port, properties)
            .map_err(other)?
            .enable_addr_auto();
        self.daemon.register(info).map_err(other)
    }
}

impl Drop for Advertisement {
    fn drop(&mut self) {
        // Tells the network we are gone; waits briefly for that to be sent.
        let name = format!("{}.{SERVICE}", self.instance);
        if let Ok(done) = self.daemon.unregister(&name) {
            let _ = done.recv_timeout(std::time::Duration::from_millis(200));
        }
        let _ = self.daemon.shutdown();
    }
}

/// An announcement seen on the network. Nothing in it is authenticated.
#[derive(Debug)]
pub struct Found {
    /// Identifies the announcement, to tell repeats apart.
    pub id: String,
    /// Where it says it can be reached, IPv4 first.
    pub addresses: Vec<SocketAddr>,
    properties: HashMap<String, String>,
}

impl Found {
    /// An announced value.
    pub fn value(&self, key: &str) -> Option<String> {
        self.properties.get(key).cloned()
    }
}

/// Watches the network for announcements.
pub struct Browser {
    daemon: ServiceDaemon,
    events: mdns_sd::Receiver<ServiceEvent>,
}

impl Browser {
    /// Starts looking.
    pub fn start() -> io::Result<Self> {
        let daemon = ServiceDaemon::new().map_err(other)?;
        let events = daemon.browse(SERVICE).map_err(other)?;
        Ok(Self { daemon, events })
    }

    /// The next announcement, or `None` if discovery stopped working.
    pub async fn next(&self) -> Option<Found> {
        loop {
            let ServiceEvent::ServiceResolved(service) = self.events.recv_async().await.ok()?
            else {
                continue;
            };
            let mut addresses: Vec<IpAddr> = service
                .addresses
                .iter()
                .map(|scoped| scoped.to_ip_addr())
                .filter(usable)
                .collect();
            addresses.sort_by_key(|ip| (ip.is_ipv6(), *ip));
            return Some(Found {
                id: service.fullname.clone(),
                addresses: addresses
                    .into_iter()
                    .map(|ip| SocketAddr::new(ip, service.port))
                    .collect(),
                properties: service
                    .txt_properties
                    .iter()
                    .map(|p| (p.key().to_owned(), p.val_str().to_owned()))
                    .collect(),
            });
        }
    }
}

impl Drop for Browser {
    fn drop(&mut self) {
        let _ = self.daemon.shutdown();
    }
}

/// Whether another machine could reach `ip` without knowing the interface.
fn usable(ip: &IpAddr) -> bool {
    match ip {
        IpAddr::V4(ip) => !ip.is_loopback() && !ip.is_link_local() && !ip.is_unspecified(),
        IpAddr::V6(ip) => !ip.is_loopback() && !ip.is_unicast_link_local() && !ip.is_unspecified(),
    }
}

/// This machine's addresses, VPNs included, paired with `port`.
pub fn local_addresses(port: u16) -> Vec<String> {
    let mut addresses: Vec<IpAddr> = if_addrs::get_if_addrs()
        .unwrap_or_default()
        .into_iter()
        .map(|interface| interface.ip())
        .filter(usable)
        .collect();
    addresses.sort_by_key(|ip| (ip.is_ipv6(), *ip));
    addresses.dedup();
    addresses
        .into_iter()
        .take(8)
        .map(|ip| SocketAddr::new(ip, port).to_string())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn filters_unreachable_addresses() {
        for ip in ["127.0.0.1", "169.254.1.1", "0.0.0.0", "::1", "fe80::1"] {
            assert!(!usable(&ip.parse().unwrap()), "{ip}");
        }
        for ip in ["192.168.1.2", "100.64.0.1", "2001:db8::1", "fd7a::1"] {
            assert!(usable(&ip.parse().unwrap()), "{ip}");
        }
    }
}
