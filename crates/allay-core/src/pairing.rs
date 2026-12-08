//! Pairing two devices by comparing a short code.
//!
//! Each side contributes a random number, and the initiator commits to its own
//! before seeing the other. The code also covers both public keys and a value
//! unique to the TLS session. A man in the middle therefore ends up with two
//! different codes, and gets one blind guess in a million at making them match.
//! See `docs/decisions/0006-pairing.md`.

use std::time::Duration;

use allay_proto::{Fingerprint, PairMessage};
use tokio::io::{AsyncRead, AsyncWrite, ReadHalf, WriteHalf};

use crate::random::random;
use crate::send::printable;
use crate::wire::{Reader, Writer};
use crate::{ANSWER_TIMEOUT, Error, socket_addresses, told};

/// How long the automatic part of the exchange may take per message.
const STEP_TIMEOUT: Duration = Duration::from_secs(10);

/// Facts about the connection, supplied by the transport.
#[derive(Debug, Clone, Copy)]
pub struct Session {
    /// Key of the device that connected.
    pub initiator: Fingerprint,
    /// Key of the device that accepted.
    pub responder: Fingerprint,
    /// A secret unique to this connection, the same at both ends.
    pub binding: [u8; 32],
}

/// What the other device asked us to remember about it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PeerDetails {
    /// Its name.
    pub name: String,
    /// Key it made for this pairing, by which we can recognise it.
    pub their_key: [u8; 32],
    /// Key we made for this pairing and gave to it.
    pub our_key: [u8; 32],
    /// Where it says it can be reached.
    pub addresses: Vec<String>,
}

/// An exchange waiting for the person to compare codes.
pub struct Pairing<S> {
    reader: Reader<ReadHalf<S>>,
    writer: Writer<WriteHalf<S>>,
    code: u32,
}

fn halves<S: AsyncRead + AsyncWrite + Unpin>(
    stream: S,
) -> (Reader<ReadHalf<S>>, Writer<WriteHalf<S>>) {
    let (input, output) = tokio::io::split(stream);
    (Reader::new(input), Writer::new(output))
}

async fn send<W: AsyncWrite + Unpin>(
    writer: &mut Writer<W>,
    message: PairMessage,
) -> Result<(), Error> {
    writer.control(&message.encode()).await?;
    writer.flush().await
}

async fn receive<R: AsyncRead + Unpin>(
    reader: &mut Reader<R>,
    limit: Duration,
) -> Result<PairMessage, Error> {
    Ok(PairMessage::decode(reader.control(limit).await?)?)
}

fn unexpected() -> Error {
    Error::Protocol("unexpected pairing message".into())
}

fn commitment(nonce: &[u8; 32]) -> [u8; 32] {
    blake3::derive_key("allay 1 pairing commitment", nonce)
}

fn code(session: &Session, initiator: &[u8; 32], responder: &[u8; 32]) -> u32 {
    let mut hasher = blake3::Hasher::new_derive_key("allay 1 pairing code");
    // Every part has a fixed length, so the concatenation is unambiguous.
    for part in [
        &session.binding,
        &session.initiator.0,
        &session.responder.0,
        initiator,
        responder,
    ] {
        hasher.update(part);
    }
    let mut first = [0; 8];
    first.copy_from_slice(&hasher.finalize().as_bytes()[..8]);
    (u64::from_be_bytes(first) % 1_000_000) as u32
}

/// Starts pairing on a connection we opened.
pub async fn pair_as_initiator<S>(stream: S, session: Session) -> Result<Pairing<S>, Error>
where
    S: AsyncRead + AsyncWrite + Unpin,
{
    let (mut reader, mut writer) = halves(stream);
    let mine = random()?;
    let hash = commitment(&mine);
    send(&mut writer, PairMessage::Commit { hash }).await?;
    let PairMessage::Nonce { nonce: theirs } = receive(&mut reader, STEP_TIMEOUT).await? else {
        return Err(unexpected());
    };
    send(&mut writer, PairMessage::Reveal { nonce: mine }).await?;
    let code = code(&session, &mine, &theirs);
    Ok(Pairing {
        reader,
        writer,
        code,
    })
}

/// Answers a pairing request on a connection we accepted.
pub async fn pair_as_responder<S>(stream: S, session: Session) -> Result<Pairing<S>, Error>
where
    S: AsyncRead + AsyncWrite + Unpin,
{
    let (mut reader, mut writer) = halves(stream);
    let PairMessage::Commit { hash } = receive(&mut reader, STEP_TIMEOUT).await? else {
        return Err(unexpected());
    };
    let mine = random()?;
    send(&mut writer, PairMessage::Nonce { nonce: mine }).await?;
    let PairMessage::Reveal { nonce: theirs } = receive(&mut reader, STEP_TIMEOUT).await? else {
        return Err(unexpected());
    };
    if commitment(&theirs) != hash {
        return Err(Error::Protocol("the pairing commitment was broken".into()));
    }
    let code = code(&session, &theirs, &mine);
    Ok(Pairing {
        reader,
        writer,
        code,
    })
}

impl<S: AsyncRead + AsyncWrite + Unpin> Pairing<S> {
    /// The code both devices must show, as `123 456`.
    pub fn code(&self) -> String {
        format!("{:03} {:03}", self.code / 1000, self.code % 1000)
    }

    /// Reports whether the codes matched and, if both sides say so, exchanges
    /// what each should remember.
    pub async fn finish(
        mut self,
        accepted: bool,
        name: &str,
        addresses: Vec<String>,
    ) -> Result<PeerDetails, Error> {
        let refused = || Error::Declined("the codes were not confirmed on both devices".into());
        send(&mut self.writer, PairMessage::Confirm { accepted }).await?;
        if !accepted {
            self.writer.close().await?;
            self.reader.drain().await;
            return Err(refused());
        }
        match receive(&mut self.reader, ANSWER_TIMEOUT).await? {
            PairMessage::Confirm { accepted: true } => {}
            PairMessage::Confirm { accepted: false } => return Err(refused()),
            _ => return Err(unexpected()),
        }

        // A key of its own for every pairing, so that forgetting one device
        // leaves the others as they were.
        let our_key = random()?;
        let details = PairMessage::Details {
            name: name.to_owned(),
            discovery_key: our_key,
            addresses: told(addresses),
        };
        send(&mut self.writer, details).await?;
        let PairMessage::Details {
            name,
            discovery_key: their_key,
            addresses,
        } = receive(&mut self.reader, STEP_TIMEOUT).await?
        else {
            return Err(unexpected());
        };
        let _ = self.writer.close().await;
        Ok(PeerDetails {
            name: printable(&name),
            their_key,
            our_key,
            addresses: socket_addresses(addresses),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Someone in the middle holds one connection to each device, so the two see
    /// different keys or a different session secret. With the random numbers held
    /// fixed, changing any one input must change the code.
    #[test]
    fn code_covers_keys_session_and_both_numbers() {
        let session = Session {
            initiator: Fingerprint([1; 32]),
            responder: Fingerprint([2; 32]),
            binding: [3; 32],
        };
        let (a, b, other) = ([4; 32], [5; 32], [9; 32]);
        let honest = code(&session, &a, &b);
        assert_eq!(honest, code(&session, &a, &b));
        assert!(honest < 1_000_000);

        let changed = [
            code(
                &Session {
                    initiator: Fingerprint(other),
                    ..session
                },
                &a,
                &b,
            ),
            code(
                &Session {
                    responder: Fingerprint(other),
                    ..session
                },
                &a,
                &b,
            ),
            code(
                &Session {
                    binding: other,
                    ..session
                },
                &a,
                &b,
            ),
            code(&session, &other, &b),
            code(&session, &a, &other),
            code(&session, &b, &a),
        ];
        assert!(changed.iter().all(|&c| c != honest), "{honest} {changed:?}");
    }
}
