use std::io;

/// Why a transfer did not complete.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    /// Reading, writing or the connection failed.
    #[error(transparent)]
    Io(#[from] io::Error),
    /// The peer broke the protocol.
    #[error("protocol violation: {0}")]
    Protocol(String),
    /// The receiver refused the offer.
    #[error("declined: {0}")]
    Declined(String),
    /// The receiver abandoned the transfer.
    #[error("the receiver reported: {0}")]
    Remote(String),
    /// The peer stayed silent for too long.
    #[error("the other side stopped responding")]
    Timeout,
    /// The destination cannot hold the offered files.
    #[error("not enough free space: {needed} bytes needed, {free} available")]
    NoSpace {
        /// Size of the offer.
        needed: u64,
        /// Space left at the destination.
        free: u64,
    },
    /// A file does not match its hash.
    #[error("{0}: contents were corrupted in transfer")]
    Corrupted(String),
    /// What was asked to be sent cannot be sent.
    #[error("{0}")]
    Source(String),
}

impl Error {
    /// What to tell the peer, without revealing anything about local paths.
    pub(crate) fn public_reason(&self) -> String {
        match self {
            Self::Io(_) => "could not store the files".to_owned(),
            other => other.to_string(),
        }
    }
}

impl From<allay_proto::FrameError> for Error {
    fn from(error: allay_proto::FrameError) -> Self {
        Self::Protocol(error.to_string())
    }
}

impl From<allay_proto::DecodeError> for Error {
    fn from(error: allay_proto::DecodeError) -> Self {
        Self::Protocol(error.to_string())
    }
}

impl From<allay_proto::PathError> for Error {
    fn from(error: allay_proto::PathError) -> Self {
        Self::Protocol(error.to_string())
    }
}
