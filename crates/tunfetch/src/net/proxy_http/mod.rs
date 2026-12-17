mod error;

pub use error::HttpTunnelError;

use tokio::io::{AsyncReadExt, AsyncWriteExt};

use super::connect::ConnectError;
use super::host::authority;
use super::proxy::Proxy;
use super::tunnel::Tunnel;

/// An HTTP CONNECT tunnel that performs the CONNECT handshake over an existing stream.
pub struct HttpTunnel<'a, S> {
    stream: S,
    proxy: &'a Proxy,
    target_host: String,
    target_port: u16,
}

impl<'a, S> HttpTunnel<'a, S> {
    pub fn new(stream: S, proxy: &'a Proxy, target_host: String, target_port: u16) -> Self {
        Self {
            stream,
            proxy,
            target_host,
            target_port,
        }
    }
}

impl<'a, S: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin> Tunnel for HttpTunnel<'a, S> {
    type Stream = S;

    async fn connect(&mut self) -> Result<(), ConnectError> {
        self.do_connect().await?;
        Ok(())
    }

    fn into_inner(self) -> S {
        self.stream
    }
}

impl<'a, S: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin> HttpTunnel<'a, S> {
    /// Perform the HTTP CONNECT handshake.
    async fn do_connect(&mut self) -> Result<(), HttpTunnelError> {
        let authority = authority(&self.target_host, self.target_port);
        let mut request = format!("CONNECT {authority} HTTP/1.1\r\nHost: {authority}\r\n");

        // Add Proxy-Authorization header if credentials are present
        if let Some(credentials) = self.proxy.basic_authorization() {
            request.push_str(&format!("Proxy-Authorization: {credentials}\r\n"));
        }

        request.push_str("\r\n");

        self.stream.write_all(request.as_bytes()).await?;
        self.stream.flush().await?;

        // Status line, e.g. "HTTP/1.1 200 Connection established".
        let status_line = read_line(&mut self.stream).await?;
        let status_line = String::from_utf8_lossy(&status_line);
        let status_str = status_line.trim();
        let mut parts = status_str.split_whitespace();
        let status_code = parts
            .next()
            .filter(|version| version.starts_with("HTTP/"))
            .and(parts.next())
            .filter(|code| code.len() == 3)
            .and_then(|code| code.parse::<u16>().ok())
            .ok_or_else(|| HttpTunnelError::InvalidResponse(status_str.to_string()))?;

        if !(200..300).contains(&status_code) {
            // The tunnel is discarded, so the rest of the response is not read.
            return Err(HttpTunnelError::ConnectFailed(status_code));
        }

        // Skip the headers up to the blank line. The response is read byte by
        // byte so no tunnelled data is consumed.
        let mut headers = 0;
        loop {
            let line = read_line(&mut self.stream).await?;
            if line.trim_ascii().is_empty() {
                break;
            }
            headers += 1;
            if headers > MAX_HEADERS {
                return Err(HttpTunnelError::ResponseTooLarge);
            }
        }

        Ok(())
    }
}

/// Longest accepted CONNECT response line (status line or header).
const MAX_LINE: usize = 8 * 1024;
/// Most headers accepted in a CONNECT response.
const MAX_HEADERS: usize = 100;

/// Read a single line (terminated by `\n`) of at most [`MAX_LINE`] bytes.
/// End of stream before the line terminator is an error.
async fn read_line<S: tokio::io::AsyncRead + Unpin>(stream: &mut S) -> Result<Vec<u8>, HttpTunnelError> {
    let mut buf = Vec::new();
    let mut byte = [0u8; 1];
    loop {
        if stream.read(&mut byte).await? == 0 {
            return Err(std::io::Error::new(
                std::io::ErrorKind::UnexpectedEof,
                "proxy closed the connection during the CONNECT response",
            )
            .into());
        }
        if byte[0] == b'\n' {
            break;
        }
        if buf.len() == MAX_LINE {
            return Err(HttpTunnelError::ResponseTooLarge);
        }
        buf.push(byte[0]);
    }
    Ok(buf)
}

#[cfg(test)]
mod tests;
