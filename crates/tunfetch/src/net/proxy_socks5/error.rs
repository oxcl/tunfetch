/// Errors that can occur during SOCKS5 tunnel operations.
#[derive(Debug, thiserror::Error)]
pub enum Socks5Error {
    /// Server returned an unsupported or invalid SOCKS version.
    #[error("invalid SOCKS version: {0}")]
    InvalidVersion(u8),

    /// No acceptable authentication methods were offered by the server.
    #[error("no acceptable auth methods")]
    NoAcceptableMethods,

    /// Authentication with the server failed.
    #[error("SOCKS5 authentication failed")]
    AuthFailed,

    /// The CONNECT request was rejected by the server.
    #[error("SOCKS5 connect failed: code {0}")]
    ConnectFailed(u8),

    /// The target domain name is longer than SOCKS5 allows (255 bytes).
    #[error("SOCKS5 target host too long: {0} bytes")]
    HostTooLong(usize),

    /// An I/O error occurred.
    #[error("IO error: {0}")]
    Io(#[from] std::io::Error),
}
