use std::net::SocketAddr;

use allay_core::{
    Device, Error, Pairing, PeerDetails, Session, pair_as_initiator, pair_as_responder,
};
use allay_net::{DEFAULT_PORT, Listener, Purpose, connect, local_addresses};
use tokio::io::{AsyncRead, AsyncWrite};

use crate::control::{self, Client, Reply, Request as Order};
use crate::local::{self, Local};
use crate::prompt::confirm;
use crate::{Failure, args};

pub async fn run(options: args::Pair) -> Result<(), Failure> {
    let local = local::open()?;
    match &options.address {
        Some(address) => initiate(&local, address).await,
        None => {
            // A port of one's own does not clash with the service.
            if options.port.is_none()
                && let Some(client) = Client::connect().await?
            {
                return through_service(client).await;
            }
            wait(&local, options.port.unwrap_or(DEFAULT_PORT)).await
        }
    }
}

fn instructions(port: u16) {
    println!("Listening on port {port}");
    println!("On the other computer, run:");
    println!("  allay pair <this computer's address>:{port}");
}

/// The service owns the port, so it does the pairing and we answer for it.
async fn through_service(mut client: Client) -> Result<(), Failure> {
    let Reply::Listening { port } = client.ask(&Order::Pair).await? else {
        return Err("unexpected reply from the service".into());
    };
    instructions(port);
    let Reply::Code { code } = client.next().await? else {
        return Err("unexpected reply from the service".into());
    };
    println!("Code: {code}");
    let yes = confirm("Does the other device show the same code?").await?;
    let Reply::Paired { name } = client.ask(&Order::Confirm { yes }).await? else {
        return Err("unexpected reply from the service".into());
    };
    println!("Paired with {name}");
    Ok(())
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
    complete(local, pairing, connection.peer.0, Some(host(address))).await
}

async fn wait(local: &Local, port: u16) -> Result<(), Failure> {
    let listener = Listener::bind(port, &local.identity, &[Purpose::Pairing])
        .await
        .map_err(|e| format!("cannot listen on port {port}: {e}"))?;
    let port = listener.port()?;
    instructions(port);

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
    let name = remember(local, peer, key_hash, typed)?;
    control::reload().await;
    println!("Paired with {name}");
    Ok(())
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
