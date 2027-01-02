use thiserror::Error;

#[derive(Debug, Error)]
pub enum Error {
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),

    #[error("serialization error: {0}")]
    Json(#[from] serde_json::Error),

    #[error("cryptographic error: {0}")]
    Crypto(String),

    #[error("protocol error: {0}")]
    Protocol(String),

    #[error("invalid pairing link: {0}")]
    PairingUri(String),

    #[error("invalid address: {0}")]
    InvalidAddress(String),

    #[error("could not resolve address: {0}")]
    Resolve(String),

    #[error("invalid clipboard item: {0}")]
    InvalidItem(String),

    #[error("peer rejected the session: {0}")]
    Rejected(String),

    #[error("connection closed by peer")]
    Disconnected,

    #[error("message too large: {0} bytes (limit {1})")]
    TooLarge(usize, usize),
}

impl From<snow::Error> for Error {
    fn from(value: snow::Error) -> Self {
        Error::Crypto(format!("{value:?}"))
    }
}

pub type Result<T> = std::result::Result<T, Error>;
