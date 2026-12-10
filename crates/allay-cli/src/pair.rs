use allay_core::{Pairing, Session, pair_as_responder};
use allay_net::{DEFAULT_PORT, Listener, Purpose};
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
    let started = allay_service::start(local, address).await?;
    println!("Code: {}", started.pairing.code());
    let accepted = confirm("Does the other device show the same code?").await?;
    done(started.finish(local, accepted).await?).await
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
            Ok(pairing) => return complete(local, pairing, connection.peer.0).await,
            Err(error) => eprintln!("{address}: {error}"),
        }
    }
}

async fn complete<S: AsyncRead + AsyncWrite + Unpin>(
    local: &Local,
    pairing: Pairing<S>,
    key_hash: [u8; 32],
) -> Result<(), Failure> {
    println!("Code: {}", pairing.code());
    let accepted = confirm("Does the other device show the same code?").await?;
    done(allay_service::finish(local, pairing, accepted, key_hash, None).await?).await
}

async fn done(name: String) -> Result<(), Failure> {
    control::reload().await;
    println!("Paired with {name}");
    Ok(())
}
