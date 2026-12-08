//! The sending side.

use std::io::SeekFrom;
use std::pin::pin;
use std::time::Duration;

use allay_proto::{HEADER_LEN, MAX_CONTROL_LEN, MAX_DATA_LEN, Message, Offer, Resume};
use tokio::fs::File;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncSeekExt, AsyncWrite};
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
        id: Some(manifest.id),
        addresses: told(addresses),
    });
    if offer.encode().len() > MAX_CONTROL_LEN {
        return Err(Error::Source(
            "too many items to list in one offer; put them in a folder".into(),
        ));
    }
    writer.message(&offer).await?;
    writer.flush().await?;

    let (peer, resume) = match reader.message(ANSWER_TIMEOUT).await? {
        Message::Accept { addresses, resume } => (socket_addresses(addresses), resume),
        Message::Decline { reason } => return Err(Error::Declined(printable(&reason))),
        _ => return Err(Error::Protocol("expected an answer to the offer".into())),
    };

    // The receiver speaks only when it is finished or has given up, so listen
    // while sending. Its patience is bounded by our own write timeouts.
    let mut reply = pin!(reader.message(Duration::MAX));
    let result = tokio::select! {
        early = &mut reply => early,
        sent = send_items(&mut writer, manifest, resume, progress) => match sent {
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
    resume: Option<Resume>,
    mut progress: impl FnMut(Progress),
) -> Result<(), Error> {
    let resume = resume.unwrap_or(Resume {
        items: 0,
        offset: 0,
        hash: [0; 32],
    });
    let skip = usize::try_from(resume.items)
        .ok()
        .filter(|&skip| skip <= manifest.items.len())
        .ok_or_else(|| Error::Protocol("asked to skip more than there is".into()))?;
    let (had, rest) = manifest.items.split_at(skip);

    let mut done = Progress {
        bytes: 0,
        total_bytes: manifest.bytes,
        files: 0,
        total_files: manifest.files,
    };
    for item in had {
        if let Kind::File { size, .. } = item.kind {
            done.bytes += size;
            done.files += 1;
        }
    }
    let mut buf = vec![0; HEADER_LEN + MAX_DATA_LEN];
    // Only the first item sent can be continued part of the way through.
    let mut offset = resume.offset;

    // The first report must include what the receiver already has, so it is made
    // once the starting point of the first file is known.
    for Item { source, path, kind } in rest {
        let path = path.as_str().to_owned();
        let wanted = std::mem::take(&mut offset);
        let (size, mtime) = match *kind {
            Kind::Dir => {
                writer.message(&Message::Dir { path }).await?;
                continue;
            }
            Kind::File { size, mtime } => (size, mtime),
        };

        let context = |e| Error::Source(format!("{}: {e}", source.display()));
        let mut file = File::open(source).await.map_err(context)?;

        // Continue only if what the receiver has is how the file still begins.
        let mut hasher = blake3::Hasher::new();
        let mut start = 0;
        if wanted > 0 && wanted <= size {
            while start < wanted {
                let want = (wanted - start).min(MAX_DATA_LEN as u64) as usize;
                let read = file.read(&mut buf[..want]).await.map_err(context)?;
                if read == 0 {
                    break;
                }
                hasher.update(&buf[..read]);
                start += read as u64;
            }
            if start != wanted || hasher.finalize() != blake3::Hash::from_bytes(resume.hash) {
                hasher.reset();
                start = 0;
                file.seek(SeekFrom::Start(0)).await.map_err(context)?;
            }
        }
        let message = Message::File {
            path,
            size,
            mtime,
            offset: Some(start).filter(|&start| start > 0),
        };
        writer.message(&message).await?;
        done.bytes += start;
        progress(done);

        let mut left = size - start;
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

    // Also reports transfers that had nothing but folders left to send.
    progress(done);
    writer.message(&Message::Done).await?;
    writer.flush().await
}
