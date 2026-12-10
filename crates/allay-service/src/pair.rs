//! Pairing with another device, from the side that connects.

use std::net::SocketAddr;

use allay_core::{Device, Error, Pairing, PeerDetails, Session, pair_as_initiator};
use allay_net::{DEFAULT_PORT, Purpose, connect, local_addresses};
use tokio::io::{AsyncRead, AsyncWrite};
use tokio::net::TcpStream;
use tokio_rustls::client::TlsStream;

use crate::{Failure, Local};

/// A pairing under way from this side: the code is ready to compare.
pub struct Started {
    /// The exchange, waiting for the user's answer.
    pub pairing: Pairing<TlsStream<TcpStream>>,
    key_hash: [u8; 32],
    host: String,
}

/// Connects to a device waiting to pair at `address` (`host` or `host:port`)
/// and works out the code both sides show.
pub async fn start(local: &Local, address: &str) -> Result<Started, Failure> {
    let connection = connect(address, &local.identity, Purpose::Pairing, None)
        .await
        .map_err(|e| format!("cannot connect to {address}: {e}. Is `allay pair` running there?"))?;
    let session = Session {
        initiator: local.identity.fingerprint(),
        responder: connection.peer,
        binding: connection.binding,
    };
    let pairing = match pair_as_initiator(connection.stream, session).await {
        Ok(pairing) => pairing,
        // A running service hangs up when nobody there is pairing.
        Err(Error::Io(_)) => {
            return Err(format!(
                "{address} is not waiting to pair: run `allay pair` on that device first"
            )
            .into());
        }
        Err(error) => return Err(error.into()),
    };
    Ok(Started {
        pairing,
        key_hash: connection.peer.0,
        host: host(address),
    })
}

impl Started {
    /// Tells the other side whether the codes matched and, if both say so,
    /// remembers it. Returns its name here.
    pub async fn finish(self, local: &Local, accepted: bool) -> Result<String, Failure> {
        finish(
            local,
            self.pairing,
            accepted,
            self.key_hash,
            Some(self.host),
        )
        .await
    }
}

/// Ends a pairing from either side: `typed` is the host the user connected to.
pub async fn finish<S: AsyncRead + AsyncWrite + Unpin>(
    local: &Local,
    pairing: Pairing<S>,
    accepted: bool,
    key_hash: [u8; 32],
    typed: Option<String>,
) -> Result<String, Failure> {
    let mine = local_addresses(DEFAULT_PORT);
    let peer = pairing.finish(accepted, &local.name, mine).await?;
    remember(local, peer, key_hash, typed)
}

/// Stores a device that was just paired and returns its name here.
pub fn remember(
    local: &Local,
    peer: PeerDetails,
    key_hash: [u8; 32],
    typed: Option<String>,
) -> Result<String, Failure> {
    // The host the user typed is worth keeping too.
    let addresses: Vec<String> = peer.addresses.into_iter().chain(typed).collect();
    Ok(local.store.remember(Device {
        name: peer.name,
        key_hash,
        their_key: peer.their_key,
        our_key: peer.our_key,
        addresses: Some(addresses),
        manual: None,
    })?)
}

/// An address without its port, which was the one for pairing.
fn host(address: &str) -> String {
    if let Ok(socket) = address.parse::<SocketAddr>() {
        return socket.ip().to_string();
    }
    match address.rsplit_once(':') {
        Some((host, port)) if !host.contains(':') && port.parse::<u16>().is_ok() => host.to_owned(),
        _ => address.to_owned(),
    }
}
