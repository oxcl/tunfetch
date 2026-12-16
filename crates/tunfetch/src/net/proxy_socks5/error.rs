/// Errors that can occur during SOCKS5 tunnel operations.
#[derive(Debug, thiserror::Error)]
pub enum Socks5Error {
    /// Server returned an unsupported or invalid SOCKS version.
    #[error("invalid SOCKS version: {0}")]
    InvalidVersion(u8),

    /// No acceptable authentication methods were offered by the server.
    #[error("no acceptable auth methods")]
    NoAcceptableMethods,

    /// The server selected an authentication method the client did not offer.
    #[error("SOCKS5 server selected an authentication method that was not offered: {0:#04x}")]
    UnexpectedMethod(u8),

    /// The username/password sub-negotiation reply has the wrong version.
    #[error("invalid SOCKS5 authentication reply version: {0}")]
    InvalidAuthVersion(u8),

    /// RFC 1929 limits the username and the password to 255 bytes each.
    #[error("SOCKS5 proxy {field} too long: {len} bytes (max 255)")]
    CredentialsTooLong { field: &'static str, len: usize },

    /// The CONNECT reply carries an unknown address type.
    #[error("invalid SOCKS5 reply address type: {0:#04x}")]
    InvalidAddressType(u8),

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
