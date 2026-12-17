//! Keep-alive: idle HTTP/1.1 connections kept for reuse.
//!
//! Workers forbid using an I/O object (a socket) on behalf of a request other
//! than the one that created it. Every pooled connection therefore carries
//! the [`Scope`] it was opened in, and is only handed out while that scope is
//! current, i.e. to later or concurrent `tunfetch()` calls made while
//! handling the same incoming request. Connections of other (or finished)
//! requests are never used (a finished request's sockets are dead, and using
//! one from another request fails mid-flight and makes workerd warn about a
//! promise resolved from a different request context); they are only
//! dropped, without being closed, when evicted or expired.
//!
//! wasm-independent: the binding layer supplies a scope backed by a
//! request-bound JS object; unit tests use [`tests::TestScope`].

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::task::Poll;

use futures_channel::oneshot;
use hyper::client::conn::http1::SendRequest;

use super::request_body::OutgoingBody;
use super::rt::{now_ms, spawn_local};
use super::transport::{ConnectionKey, RequestForm};

/// The request context a connection belongs to.
pub trait Scope {
    /// Whether code is currently running on behalf of this scope's request.
    /// Must be false for finished requests too, and must not have side
    /// effects on the other request.
    fn is_current(&self) -> bool;
}

/// Pool limits.
#[derive(Debug, Clone, Copy)]
pub struct PoolConfig {
    pub max_idle_per_key: usize,
    pub max_idle: usize,
    pub idle_timeout_ms: f64,
}

impl Default for PoolConfig {
    fn default() -> Self {
        PoolConfig { max_idle_per_key: 6, max_idle: 24, idle_timeout_ms: 30_000.0 }
    }
}

/// Stops a connection's background task (which closes its socket).
#[derive(Clone, Default)]
pub struct KillSwitch(Rc<RefCell<Option<oneshot::Sender<()>>>>);

impl KillSwitch {
    /// A switch and the future the connection task stops on.
    pub fn new() -> (KillSwitch, oneshot::Receiver<()>) {
        let (tx, rx) = oneshot::channel();
        (KillSwitch(Rc::new(RefCell::new(Some(tx)))), rx)
    }

    pub fn kill(&self) {
        self.0.borrow_mut().take();
    }
}

/// An open HTTP/1.1 client connection. Dropping it closes the connection.
pub struct PooledConn {
    pub sender: SendRequest<OutgoingBody>,
    pub key: ConnectionKey,
    pub scope: Rc<dyn Scope>,
    pub request_form: RequestForm,
    pub proxy_authorization: Option<String>,
    /// Bytes the HTTP layer has written to the connection so far.
    pub written: Rc<Cell<u64>>,
    pub kill: KillSwitch,
    /// Whether the connection has carried a request before (a reused
    /// connection may have been closed by the server in the meantime).
    pub reused: bool,
}

impl Drop for PooledConn {
    fn drop(&mut self) {
        self.kill.kill();
    }
}

/// How the fetch core may reuse connections for one target.
pub struct Reuse {
    pub pool: Rc<Pool>,
    pub key: ConnectionKey,
    pub scope: Rc<dyn Scope>,
}

struct Idle {
    conn: PooledConn,
    since: f64,
}

pub struct Pool {
    idle: RefCell<Vec<Idle>>,
    config: PoolConfig,
    clock: Box<dyn Fn() -> f64>,
}

impl Pool {
    pub fn new(config: PoolConfig) -> Self {
        Self::with_clock(config, now_ms)
    }

    pub fn with_clock(config: PoolConfig, clock: impl Fn() -> f64 + 'static) -> Self {
        Pool { idle: RefCell::new(Vec::new()), config, clock: Box::new(clock) }
    }

    /// Number of idle connections (of any scope).
    pub fn idle_count(&self) -> usize {
        self.idle.borrow().len()
    }

    /// Take the most recently used idle connection for `key` that belongs to
    /// the current scope and can take a request.
    pub fn checkout(&self, key: &ConnectionKey) -> Option<PooledConn> {
        let removed = self.purge();
        let mut idle = self.idle.borrow_mut();
        let found = idle
            .iter()
            .rposition(|e| &e.conn.key == key && e.conn.sender.is_ready() && e.conn.scope.is_current());
        let conn = found.map(|i| idle.remove(i).conn);
        drop(idle);
        drop(removed); // closed outside the borrow
        conn.map(|mut c| {
            c.reused = true;
            c
        })
    }

    /// Keep `conn` for reuse once it can take another request. Dropped
    /// (closed) instead when it is closing or not of the current scope.
    pub fn put(self: &Rc<Self>, mut conn: PooledConn) {
        if conn.sender.is_closed() || !conn.scope.is_current() {
            return;
        }
        if conn.sender.is_ready() {
            self.insert(conn);
            return;
        }
        // The connection task has not yet seen the end of the exchange.
        let pool = self.clone();
        spawn_local(async move {
            let ready = std::future::poll_fn(|cx| match conn.sender.poll_ready(cx) {
                Poll::Ready(result) => Poll::Ready(result.is_ok()),
                Poll::Pending => Poll::Pending,
            })
            .await;
            if ready {
                pool.insert(conn);
            }
        });
    }

    fn insert(&self, conn: PooledConn) {
        let now = (self.clock)();
        let mut idle = self.idle.borrow_mut();
        idle.push(Idle { conn, since: now });
        let mut evicted = Vec::new();
        let same_key = idle.iter().filter(|e| e.conn.key == idle.last().unwrap().conn.key).count();
        if same_key > self.config.max_idle_per_key {
            let key = idle.last().unwrap().conn.key.clone();
            let oldest = idle.iter().position(|e| e.conn.key == key).unwrap();
            evicted.push(idle.remove(oldest));
        }
        while idle.len() > self.config.max_idle {
            evicted.push(idle.remove(0));
        }
        drop(idle);
        drop(evicted);
    }

    /// Remove closed and expired connections; returned to be dropped once
    /// the pool is no longer borrowed.
    fn purge(&self) -> Vec<Idle> {
        let now = (self.clock)();
        let timeout = self.config.idle_timeout_ms;
        let mut idle = self.idle.borrow_mut();
        let mut removed = Vec::new();
        let mut i = 0;
        while i < idle.len() {
            let e = &idle[i];
            if e.conn.sender.is_closed() || now - e.since >= timeout {
                removed.push(idle.remove(i));
            } else {
                i += 1;
            }
        }
        removed
    }
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use crate::net::transport::{Scheme, Target, TransportOptions};
    use hyper_util::rt::TokioIo;
    use tokio::io::DuplexStream;

    /// A scope that is current while its flag is set.
    #[derive(Default)]
    pub struct TestScope(pub Cell<bool>);

    impl TestScope {
        pub fn current() -> Rc<TestScope> {
            Rc::new(TestScope(Cell::new(true)))
        }
    }

    impl Scope for TestScope {
        fn is_current(&self) -> bool {
            self.0.get()
        }
    }

    fn key(host: &str) -> ConnectionKey {
        TransportOptions::default().connection_key(&Target::new(Scheme::Http, host, 80))
    }

    /// An idle connection to a server that never answers; the server end is
    /// returned so tests can close it.
    async fn conn(key: ConnectionKey, scope: Rc<dyn Scope>) -> (PooledConn, DuplexStream) {
        let (client, server) = tokio::io::duplex(1024);
        let (sender, connection) = hyper::client::conn::http1::handshake::<_, OutgoingBody>(TokioIo::new(client))
            .await
            .unwrap();
        let (kill, killed) = KillSwitch::new();
        tokio::task::spawn_local(async move {
            let _ = futures_util::future::select(killed, connection).await;
        });
        let conn = PooledConn {
            sender,
            key,
            scope,
            request_form: RequestForm::Origin,
            proxy_authorization: None,
            written: Rc::default(),
            kill,
            reused: false,
        };
        settle().await;
        (conn, server)
    }

    async fn settle() {
        for _ in 0..20 {
            tokio::task::yield_now().await;
        }
    }

    fn local<F: std::future::Future>(f: F) -> F::Output {
        let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
        tokio::task::LocalSet::new().block_on(&rt, f)
    }

    #[test]
    fn put_then_checkout_returns_the_connection() {
        local(async {
            let pool = Rc::new(Pool::new(PoolConfig::default()));
            let (c, _server) = conn(key("a.test"), TestScope::current()).await;
            pool.put(c);
            assert_eq!(pool.idle_count(), 1);
            let c = pool.checkout(&key("a.test")).expect("reused");
            assert!(c.reused);
            assert_eq!(pool.idle_count(), 0);
            assert!(pool.checkout(&key("a.test")).is_none());
        });
    }

    #[test]
    fn checkout_matches_the_key() {
        local(async {
            let pool = Rc::new(Pool::new(PoolConfig::default()));
            let (c, _server) = conn(key("a.test"), TestScope::current()).await;
            pool.put(c);
            assert!(pool.checkout(&key("b.test")).is_none());
            assert!(pool.checkout(&key("a.test")).is_some());
        });
    }

    #[test]
    fn connections_of_another_scope_are_not_handed_out() {
        local(async {
            let pool = Rc::new(Pool::new(PoolConfig::default()));
            let scope = TestScope::current();
            let (c, _server) = conn(key("a.test"), scope.clone()).await;
            pool.put(c);
            scope.0.set(false); // another request is running now
            assert!(pool.checkout(&key("a.test")).is_none());
            assert_eq!(pool.idle_count(), 1, "left alone, not closed");
            scope.0.set(true);
            assert!(pool.checkout(&key("a.test")).is_some());
        });
    }

    #[test]
    fn put_from_another_scope_closes_the_connection() {
        local(async {
            let pool = Rc::new(Pool::new(PoolConfig::default()));
            let scope = TestScope::current();
            let (c, _server) = conn(key("a.test"), scope.clone()).await;
            let sender_closed = c.kill.clone();
            scope.0.set(false);
            pool.put(c);
            assert_eq!(pool.idle_count(), 0);
            drop(sender_closed);
        });
    }

    #[test]
    fn closed_connections_are_dropped() {
        local(async {
            let pool = Rc::new(Pool::new(PoolConfig::default()));
            let (c, server) = conn(key("a.test"), TestScope::current()).await;
            pool.put(c);
            drop(server); // the server closes the idle connection
            settle().await;
            assert!(pool.checkout(&key("a.test")).is_none());
            assert_eq!(pool.idle_count(), 0);
        });
    }

    #[test]
    fn idle_connections_expire() {
        local(async {
            let now = Rc::new(Cell::new(0.0));
            let clock = now.clone();
            let pool = Rc::new(Pool::with_clock(PoolConfig::default(), move || clock.get()));
            let (c, _server) = conn(key("a.test"), TestScope::current()).await;
            pool.put(c);
            now.set(29_000.0);
            let c = pool.checkout(&key("a.test")).expect("still fresh");
            pool.put(c);
            now.set(29_000.0 + 30_000.0);
            assert!(pool.checkout(&key("a.test")).is_none());
            assert_eq!(pool.idle_count(), 0);
        });
    }

    #[test]
    fn idle_connections_are_limited_per_key_and_overall() {
        local(async {
            let config = PoolConfig { max_idle_per_key: 2, max_idle: 3, ..PoolConfig::default() };
            let pool = Rc::new(Pool::new(config));
            let scope: Rc<dyn Scope> = TestScope::current();
            let mut servers = Vec::new();
            for host in ["a.test", "a.test", "a.test", "b.test", "c.test"] {
                let (c, server) = conn(key(host), scope.clone()).await;
                servers.push(server);
                pool.put(c);
            }
            assert_eq!(pool.idle_count(), 3);
            assert!(pool.checkout(&key("c.test")).is_some());
            assert!(pool.checkout(&key("b.test")).is_some());
            assert!(pool.checkout(&key("a.test")).is_some());
            assert!(pool.checkout(&key("a.test")).is_none());
        });
    }

    #[test]
    fn checkout_prefers_the_most_recently_used() {
        local(async {
            let pool = Rc::new(Pool::new(PoolConfig::default()));
            let scope: Rc<dyn Scope> = TestScope::current();
            let (first, _s1) = conn(key("a.test"), scope.clone()).await;
            let (second, _s2) = conn(key("a.test"), scope.clone()).await;
            let marker = second.written.clone();
            marker.set(42);
            pool.put(first);
            pool.put(second);
            assert_eq!(pool.checkout(&key("a.test")).unwrap().written.get(), 42);
        });
    }

    #[test]
    fn dropping_a_connection_stops_its_task() {
        local(async {
            let (c, mut server) = conn(key("a.test"), TestScope::current()).await;
            drop(c);
            settle().await;
            let mut buf = [0u8; 1];
            let n = tokio::io::AsyncReadExt::read(&mut server, &mut buf).await.unwrap();
            assert_eq!(n, 0, "client side closed");
        });
    }
}
