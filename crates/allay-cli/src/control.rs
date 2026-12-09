//! How the command line talks to the running service: CBOR messages, each
//! preceded by its length, over a Unix socket only the owner can use.

use std::io;
use std::path::PathBuf;

use minicbor::{Decode, Encode};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::net::UnixStream;

use crate::Failure;

/// Raise when a message changes meaning. The two `Hello`s must never change.
pub const VERSION: u32 = 1;
const MAX_LEN: u32 = 64 * 1024;

#[derive(Debug, Encode, Decode)]
pub enum Request {
    #[n(0)]
    Hello {
        #[n(0)]
        version: u32,
    },
    #[n(1)]
    Status,
    /// Accept or reject a waiting request.
    #[n(2)]
    Answer {
        #[n(0)]
        id: u32,
        #[n(1)]
        accept: bool,
    },
    #[n(3)]
    Visible {
        #[n(0)]
        on: bool,
    },
    /// Wait for a device to pair.
    #[n(4)]
    Pair,
    /// Whether the pairing codes match.
    #[n(5)]
    Confirm {
        #[n(0)]
        yes: bool,
    },
    /// The paired devices changed.
    #[n(6)]
    Reload,
    /// A send is under way: `Progress` follows until the connection closes.
    /// Neither is answered.
    #[n(7)]
    Sending {
        #[n(0)]
        to: String,
    },
    #[n(8)]
    Progress {
        #[n(0)]
        bytes: u64,
        #[n(1)]
        total: u64,
    },
}

#[derive(Debug, Encode, Decode)]
pub enum Reply {
    #[n(0)]
    Hello {
        #[n(0)]
        version: u32,
    },
    #[n(1)]
    Done,
    #[n(2)]
    Error {
        #[n(0)]
        message: String,
    },
    #[n(3)]
    Status(#[n(0)] Status),
    #[n(4)]
    Listening {
        #[n(0)]
        port: u16,
    },
    #[n(5)]
    Code {
        #[n(0)]
        code: String,
    },
    #[n(6)]
    Paired {
        #[n(0)]
        name: String,
    },
}

#[derive(Debug, Encode, Decode)]
pub struct Status {
    #[n(0)]
    pub dir: String,
    #[n(1)]
    pub port: u16,
    /// Seconds left of being visible to unpaired devices.
    #[n(2)]
    pub visible: Option<u64>,
    #[n(3)]
    pub waiting: Vec<(u32, String)>,
}

pub async fn write<M: Encode<()>>(
    stream: &mut (impl AsyncWrite + Unpin),
    message: &M,
) -> io::Result<()> {
    let body = minicbor::to_vec(message).map_err(io::Error::other)?;
    let len = u32::try_from(body.len())
        .ok()
        .filter(|&len| len <= MAX_LEN)
        .ok_or_else(|| io::Error::other("message too long"))?;
    stream.write_all(&len.to_be_bytes()).await?;
    stream.write_all(&body).await
}

pub async fn read<M>(stream: &mut (impl AsyncRead + Unpin)) -> io::Result<M>
where
    M: for<'b> Decode<'b, ()>,
{
    let len = stream.read_u32().await?;
    if len > MAX_LEN {
        return Err(io::Error::other("message too long"));
    }
    let mut body = vec![0; len as usize];
    stream.read_exact(&mut body).await?;
    minicbor::decode(&body).map_err(io::Error::other)
}

/// The folder of the socket: `$ALLAY_HOME` if set, so that separate identities
/// get separate services, else `allay` in the session's runtime folder.
pub fn folder() -> Result<PathBuf, Failure> {
    let set = |name| std::env::var_os(name).filter(|value| !value.is_empty());
    if let Some(dir) = set("ALLAY_HOME") {
        return Ok(dir.into());
    }
    let runtime = set("XDG_RUNTIME_DIR").ok_or("XDG_RUNTIME_DIR is not set")?;
    Ok(PathBuf::from(runtime).join("allay"))
}

pub const SOCKET: &str = "control.sock";

/// A connection to the running service.
pub struct Client(UnixStream);

impl Client {
    /// `None` if no service is running.
    pub async fn connect() -> Result<Option<Self>, Failure> {
        // Without a place for the socket there can be no service to find.
        let Ok(folder) = folder() else {
            return Ok(None);
        };
        let Ok(stream) = UnixStream::connect(folder.join(SOCKET)).await else {
            return Ok(None);
        };
        let mut client = Self(stream);
        match client.ask(&Request::Hello { version: VERSION }).await? {
            Reply::Hello { version } if version == VERSION => Ok(Some(client)),
            _ => Err(
                "the running Allay service is from another version: stop it and start it again"
                    .into(),
            ),
        }
    }

    /// The process the service runs as.
    pub fn pid(&self) -> Option<i32> {
        self.0.peer_cred().ok()?.pid()
    }

    pub async fn require() -> Result<Self, Failure> {
        Self::connect()
            .await?
            .ok_or_else(|| "the Allay service is not running. Start it with `allay daemon`".into())
    }

    /// Sends a request that gets no reply.
    pub async fn tell(&mut self, request: &Request) -> Result<(), Failure> {
        Ok(write(&mut self.0, request).await?)
    }

    /// Sends a request and reads one reply, turning a refusal into an error.
    pub async fn ask(&mut self, request: &Request) -> Result<Reply, Failure> {
        write(&mut self.0, request).await?;
        self.next().await
    }

    pub async fn next(&mut self) -> Result<Reply, Failure> {
        match read(&mut self.0).await {
            Ok(Reply::Error { message }) => Err(message.into()),
            Ok(reply) => Ok(reply),
            Err(error) => Err(format!("lost the Allay service: {error}").into()),
        }
    }
}

/// Tells a running service that the paired devices changed. Without one there is
/// nothing to do.
pub async fn reload() {
    if let Ok(Some(mut client)) = Client::connect().await {
        let _ = client.ask(&Request::Reload).await;
    }
}
