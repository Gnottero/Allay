use std::net::SocketAddr;

use allay_core::{Device, Pairing, Session, pair_as_initiator, pair_as_responder};
use allay_net::{DEFAULT_PORT, Listener, Purpose, connect, local_addresses};
use tokio::io::{AsyncRead, AsyncWrite};

use crate::local::Local;
use crate::prompt::confirm;
use crate::{Failure, args};

pub async fn run(options: args::Pair) -> Result<(), Failure> {
    let local = Local::open()?;
    match &options.address {
        Some(address) => initiate(&local, address).await,
        None => wait(&local, options.port).await,
    }
}

async fn initiate(local: &Local, address: &str) -> Result<(), Failure> {
    let connection = connect(address, &local.identity, Purpose::Pairing, None)
        .await
        .map_err(|e| format!("cannot connect to {address}: {e}. Is `allay pair` running there?"))?;
    let session = Session {
        initiator: local.identity.fingerprint(),
        responder: connection.peer,
        binding: connection.binding,
    };
    let pairing = pair_as_initiator(connection.stream, session).await?;
    complete(local, pairing, connection.peer.0, Some(host(address))).await
}

async fn wait(local: &Local, port: u16) -> Result<(), Failure> {
    let listener = Listener::bind(port, &local.identity, Purpose::Pairing)
        .await
        .map_err(|e| format!("cannot listen on port {port}: {e}"))?;
    let port = listener.port()?;
    println!("Listening on port {port}");
    println!("On the other computer, run:");
    println!("  allay pair <this computer's address>:{port}");

    loop {
        let pending = listener.accept().await?;
        let address = pending.address();
        // A failed attempt must not end the wait.
        let connection = match pending.handshake().await {
            Ok(connection) => connection,
            Err(error) => {
                eprintln!("{address}: {error}");
                continue;
            }
        };
        let session = Session {
            initiator: connection.peer,
            responder: local.identity.fingerprint(),
            binding: connection.binding,
        };
        match pair_as_responder(connection.stream, session).await {
            Ok(pairing) => return complete(local, pairing, connection.peer.0, None).await,
            Err(error) => eprintln!("{address}: {error}"),
        }
    }
}

async fn complete<S: AsyncRead + AsyncWrite + Unpin>(
    local: &Local,
    pairing: Pairing<S>,
    key_hash: [u8; 32],
    typed: Option<String>,
) -> Result<(), Failure> {
    println!("Code: {}", pairing.code());
    let accepted = confirm("Does the other device show the same code?").await?;
    let mine = local_addresses(DEFAULT_PORT);
    let peer = pairing.finish(accepted, &local.name, mine).await?;
    // The host the user typed is worth keeping too.
    let addresses: Vec<String> = peer.addresses.into_iter().chain(typed).collect();
    let name = local.store.remember(Device {
        name: peer.name,
        key_hash,
        their_key: peer.their_key,
        our_key: peer.our_key,
        addresses: Some(addresses),
        manual: None,
    })?;
    println!("Paired with {name}");
    Ok(())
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
