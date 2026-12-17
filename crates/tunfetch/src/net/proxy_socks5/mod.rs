mod error;

pub use error::Socks5Error;

use tokio::io::{AsyncReadExt, AsyncWriteExt};

use std::net::IpAddr;

use super::connect::ConnectError;
use super::host::parse_ip;
use super::proxy::Proxy;
use super::tunnel::Tunnel;

const METHOD_NO_AUTH: u8 = 0x00;
const METHOD_USER_PASS: u8 = 0x02;

/// A SOCKS5 tunnel that performs the SOCKS5 handshake over an existing stream.
pub struct Socks5Tunnel<'a, S> {
    stream: S,
    proxy: &'a Proxy,
    target_host: String,
    target_port: u16,
}

impl<'a, S> Socks5Tunnel<'a, S> {
    pub fn new(stream: S, proxy: &'a Proxy, target_host: String, target_port: u16) -> Self {
        Self {
            stream,
            proxy,
            target_host,
            target_port,
        }
    }
}

impl<'a, S: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin> Tunnel for Socks5Tunnel<'a, S> {
    type Stream = S;

    async fn connect(&mut self) -> Result<(), ConnectError> {
        self.do_connect().await?;
        Ok(())
    }

    fn into_inner(self) -> S {
        self.stream
    }
}

impl<'a, S: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin> Socks5Tunnel<'a, S> {
    /// Perform the SOCKS5 handshake and CONNECT to the target.
    async fn do_connect(&mut self) -> Result<(), Socks5Error> {
        let credentials = self.credentials()?;
        let method = self.greeting().await?;
        match (method, credentials) {
            (METHOD_NO_AUTH, _) => {}
            (METHOD_USER_PASS, Some((username, password))) => {
                self.authenticate(username, password).await?
            }
            (other, _) => return Err(Socks5Error::UnexpectedMethod(other)),
        }
        self.connect_request().await?;
        Ok(())
    }

    /// The username/password to offer (RFC 1929), validated before anything
    /// is sent: each must fit in a one-byte length.
    fn credentials(&self) -> Result<Option<(&'a str, &'a str)>, Socks5Error> {
        let proxy: &'a Proxy = self.proxy;
        let Some(username) = proxy.username.as_deref() else {
            return Ok(None);
        };
        let password = proxy.password.as_deref().unwrap_or("");
        for (field, value) in [("username", username), ("password", password)] {
            if value.len() > 255 {
                return Err(Socks5Error::CredentialsTooLong { field, len: value.len() });
            }
        }
        Ok(Some((username, password)))
    }

    /// Send the SOCKS5 greeting and receive the server's chosen method.
    async fn greeting(&mut self) -> Result<u8, Socks5Error> {
        // Build greeting: [0x05, nmethods, methods...]
        let mut greeting = vec![0x05];
        if self.proxy.username.is_some() {
            greeting.extend_from_slice(&[0x02, METHOD_NO_AUTH, METHOD_USER_PASS]);
        } else {
            greeting.extend_from_slice(&[0x01, METHOD_NO_AUTH]);
        }
        self.stream.write_all(&greeting).await?;
        self.stream.flush().await?;

        // Read response: [0x05, method]
        let mut resp = [0u8; 2];
        self.stream.read_exact(&mut resp).await?;

        if resp[0] != 0x05 {
            return Err(Socks5Error::InvalidVersion(resp[0]));
        }
        if resp[1] == 0xFF {
            return Err(Socks5Error::NoAcceptableMethods);
        }

        Ok(resp[1])
    }

    /// Perform username/password authentication (RFC 1929).
    async fn authenticate(&mut self, username: &str, password: &str) -> Result<(), Socks5Error> {
        // Lengths were checked by `credentials()`.
        let mut auth = vec![0x01]; // auth version
        auth.push(username.len() as u8);
        auth.extend_from_slice(username.as_bytes());
        auth.push(password.len() as u8);
        auth.extend_from_slice(password.as_bytes());
        self.stream.write_all(&auth).await?;
        self.stream.flush().await?;

        // Read response: [0x01, status]
        let mut resp = [0u8; 2];
        self.stream.read_exact(&mut resp).await?;

        if resp[0] != 0x01 {
            return Err(Socks5Error::InvalidAuthVersion(resp[0]));
        }
        if resp[1] != 0x00 {
            return Err(Socks5Error::AuthFailed);
        }

        Ok(())
    }

    /// Send the CONNECT request to the proxy.
    async fn connect_request(&mut self) -> Result<(), Socks5Error> {
        let mut req = vec![0x05, 0x01, 0x00]; // version, cmd=connect, reserved

        // Encode the target address: IPv4 (0x01), IPv6 (0x04) or domain name (0x03)
        match parse_ip(&self.target_host) {
            Some(IpAddr::V4(ip)) => {
                req.push(0x01);
                req.extend_from_slice(&ip.octets());
            }
            Some(IpAddr::V6(ip)) => {
                req.push(0x04);
                req.extend_from_slice(&ip.octets());
            }
            None => {
                let host = self.target_host.as_bytes();
                let len = u8::try_from(host.len())
                    .map_err(|_| Socks5Error::HostTooLong(host.len()))?;
                req.push(0x03);
                req.push(len);
                req.extend_from_slice(host);
            }
        }
        req.extend_from_slice(&self.target_port.to_be_bytes());

        self.stream.write_all(&req).await?;
        self.stream.flush().await?;

        // Read response header: [0x05, rep, rsv, atyp]
        let mut header = [0u8; 4];
        self.stream.read_exact(&mut header).await?;

        if header[0] != 0x05 {
            return Err(Socks5Error::InvalidVersion(header[0]));
        }
        if header[1] != 0x00 {
            return Err(Socks5Error::ConnectFailed(header[1]));
        }

        // Read the rest based on address type
        let atyp = header[3];
        match atyp {
            0x01 => {
                // IPv4: 4 bytes + 2 bytes port
                let mut addr = [0u8; 6];
                self.stream.read_exact(&mut addr).await?;
            }
            0x03 => {
                // Domain: 1 byte len + domain + 2 bytes port
                let mut len = [0u8; 1];
                self.stream.read_exact(&mut len).await?;
                let mut addr = vec![0u8; len[0] as usize + 2];
                self.stream.read_exact(&mut addr).await?;
            }
            0x04 => {
                // IPv6: 16 bytes + 2 bytes port
                let mut addr = [0u8; 18];
                self.stream.read_exact(&mut addr).await?;
            }
            other => return Err(Socks5Error::InvalidAddressType(other)),
        }

        Ok(())
    }
}

#[cfg(test)]
mod tests;
