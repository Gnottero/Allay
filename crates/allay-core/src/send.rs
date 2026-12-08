//! The sending side.

use std::pin::pin;
use std::time::Duration;

use allay_proto::{HEADER_LEN, MAX_CONTROL_LEN, MAX_DATA_LEN, Message, Offer};
use tokio::fs::File;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite};
use tokio::time::timeout;

use crate::source::{Item, Kind};
use crate::wire::{Reader, Writer};
use crate::{ANSWER_TIMEOUT, Error, Manifest, Progress, socket_addresses, told};

/// Offers `manifest` over `stream` and, if accepted, sends it.
///
/// `addresses` are where this device can be reached, to tell a paired receiver;
/// leave empty for any other. Returns, once the receiver confirms that
/// everything is stored, the addresses it reported.
pub async fn send<S>(
    stream: S,
    sender: &str,
    manifest: &Manifest,
    addresses: Vec<String>,
    progress: impl FnMut(Progress),
) -> Result<Vec<String>, Error>
where
    S: AsyncRead + AsyncWrite + Unpin,
{
    let (input, output) = tokio::io::split(stream);
    let mut reader = Reader::new(input);
    let mut writer = Writer::new(output);

    let offer = Message::Offer(Offer {
        sender: sender.to_owned(),
        files: manifest.files,
        dirs: manifest.dirs,
        bytes: manifest.bytes,
        names: manifest.names.clone(),
        addresses: told(addresses),
    });
    if offer.encode().len() > MAX_CONTROL_LEN {
        return Err(Error::Source(
            "too many items to list in one offer; put them in a folder".into(),
        ));
    }
    writer.message(&offer).await?;
    writer.flush().await?;

    let peer = match reader.message(ANSWER_TIMEOUT).await? {
        Message::Accept { addresses } => socket_addresses(addresses),
        Message::Decline { reason } => return Err(Error::Declined(printable(&reason))),
        _ => return Err(Error::Protocol("expected an answer to the offer".into())),
    };

    // The receiver speaks only when it is finished or has given up, so listen
    // while sending. Its patience is bounded by our own write timeouts.
    let mut reply = pin!(reader.message(Duration::MAX));
    let result = tokio::select! {
        early = &mut reply => early,
        sent = send_items(&mut writer, manifest, progress) => match sent {
            Ok(()) => timeout(ANSWER_TIMEOUT, reply).await.map_err(|_| Error::Timeout)?,
            // A failed write often means the receiver closed after explaining why.
            Err(error) => match timeout(Duration::from_secs(2), reply).await {
                Ok(Ok(message @ Message::Failed { .. })) => Ok(message),
                _ => return Err(error),
            },
        },
    };

    match result? {
        Message::Complete => {
            let _ = writer.close().await;
            Ok(peer)
        }
        Message::Failed { reason } => Err(Error::Remote(printable(&reason))),
        _ => Err(Error::Protocol("unexpected reply".into())),
    }
}

/// Makes text from the peer safe to show in a terminal.
pub(crate) fn printable(text: &str) -> String {
    text.chars().filter(|c| !c.is_control()).take(200).collect()
}

async fn send_items<W: AsyncWrite + Unpin>(
    writer: &mut Writer<W>,
    manifest: &Manifest,
    mut progress: impl FnMut(Progress),
) -> Result<(), Error> {
    let mut done = Progress {
        bytes: 0,
        total_bytes: manifest.bytes,
        files: 0,
        total_files: manifest.files,
    };
    let mut buf = vec![0; HEADER_LEN + MAX_DATA_LEN];

    for Item { source, path, kind } in &manifest.items {
        let path = path.as_str().to_owned();
        let (size, mtime) = match *kind {
            Kind::Dir => {
                writer.message(&Message::Dir { path }).await?;
                continue;
            }
            Kind::File { size, mtime } => (size, mtime),
        };

        let context = |e| Error::Source(format!("{}: {e}", source.display()));
        let mut file = File::open(source).await.map_err(context)?;
        writer.message(&Message::File { path, size, mtime }).await?;

        let mut hasher = blake3::Hasher::new();
        let mut left = size;
        while left > 0 {
            let want = left.min(MAX_DATA_LEN as u64) as usize;
            let read = file
                .read(&mut buf[HEADER_LEN..HEADER_LEN + want])
                .await
                .map_err(context)?;
            if read == 0 {
                return Err(Error::Source(format!(
                    "{}: file shrank while being sent",
                    source.display()
                )));
            }
            hasher.update(&buf[HEADER_LEN..HEADER_LEN + read]);
            writer.data(&mut buf[..HEADER_LEN + read]).await?;
            left -= read as u64;
            done.bytes += read as u64;
            progress(done);
        }

        let hash = *hasher.finalize().as_bytes();
        writer.message(&Message::FileEnd { hash }).await?;
        done.files += 1;
        progress(done);
    }

    writer.message(&Message::Done).await?;
    writer.flush().await
}
