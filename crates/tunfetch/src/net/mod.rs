// Connection establishment (sockets, proxy tunnels).
pub mod proxy;
pub mod proxy_socks5;
pub mod proxy_http;
pub mod tunnel;
pub mod connect;

// Fetch semantics (wasm-independent, natively unit tested).
pub mod body;
pub mod connection;
pub mod decode;
pub mod fetch;
pub mod http_url;
pub mod pool;
pub mod redirect;
pub mod request;
pub mod request_body;
pub mod rt;
pub mod host;
pub mod tls;
pub mod transport;
pub mod write_buffer;

#[cfg(test)]
pub mod test_utils;

pub use proxy::{Proxy, ProxyScheme};
