//! The Tor HTTPS transport the Lightning node clients share (D45, D62): TCP to the Tor proxy →
//! SOCKS5 `CONNECT <onion>:<port>` by name → tokio-rustls ([`super::tls`]) → hyper 1 HTTP/1.1,
//! one connection reused within a fetch.
//!
//! ```text
//! spawn_blocking: TCP to the Tor proxy → SOCKS5 CONNECT <onion>:<port>   (crate::chain::socks5, by name)
//!       │ std TcpStream → non-blocking → tokio TcpStream
//!       ▼
//! tokio-rustls (tls.rs: pinned certificate, or any for the .onion; signatures checked)
//!       ▼
//! hyper 1, client::conn::http1 — the caller's method, path, headers and body
//!       ▼
//! the body through http_body_util::Limited (≤ MAX_RESPONSE_BYTES) → the node's JSON answer
//! ```
//!
//! - **One connection, reused within a fetch.** Over Tor every new stream costs seconds; the
//!   requests of one fetch share one keep-alive connection. A connection idle for longer than
//!   [`IDLE_REUSE`] is not reused (the next fetch, a minute later, starts a fresh one).
//! - **Bounded everywhere.** The proxy connect, each whole request ([`REQUEST_TIMEOUT`]) and each
//!   body's size ([`MAX_RESPONSE_BYTES`]). The same request budget is an absolute deadline inside
//!   the blocking SOCKS and async TLS/HTTP setup, not only a timeout around the async caller. No
//!   HTTP is parsed by hand: hyper does it.
//! - **TLS** ([`super::tls`]): the `ring` provider, TLS 1.3 and 1.2, ALPN `http/1.1`; a pinned
//!   certificate must equal the presented one byte for byte (the calling kind's wording), and
//!   without a pin any well-formed certificate is accepted for the configured `.onion` only.
//!   Handshake signatures are always verified.

use super::NodeError;
use super::tls;
use crate::chain::socks5;
use http_body_util::{BodyExt, Either, Empty, Full, Limited};
use hyper::Method;
use hyper::body::Bytes;
use hyper::client::conn::http1::SendRequest;
use hyper::http::{HeaderValue, Request, StatusCode, header};
use hyper_util::rt::TokioIo;
use rustls::pki_types::ServerName;
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio_rustls::TlsConnector;

/// Largest response body accepted: 2 MiB — a personal node's channel lists are far smaller; a
/// page of payments that isn't is asked again with fewer entries ([`super::history`]).
pub const MAX_RESPONSE_BYTES: usize = 2 * 1024 * 1024;

/// Longest one request may take, connect included: over Tor an answer takes 3–9 s, a new
/// circuit can take tens of seconds. Connection setup enforces this as an absolute wall-clock
/// deadline inside its blocking socket operations as well as around the async request.
pub const REQUEST_TIMEOUT: Duration = Duration::from_secs(90);

/// TCP connect to the local Tor proxy.
const PROXY_CONNECT_TIMEOUT: Duration = Duration::from_secs(10);

/// Secondary per-read/write limit for the SOCKS5 handshake (Tor builds the circuit meanwhile).
/// Every operation uses the smaller of this and the time left to the request's absolute deadline.
const SOCKS_IO_TIMEOUT: Duration = Duration::from_secs(60);

/// A connection idle longer than this is not reused.
pub const IDLE_REUSE: Duration = Duration::from_secs(30);

/// Longest node error text passed on to the page.
pub const MAX_NODE_MESSAGE: usize = 200;

/// The body of a request: none for a GET, the JSON object for a POST.
type Body = Either<Empty<Bytes>, Full<Bytes>>;

/// An open HTTP/1.1 connection: the request half, and the task that drives the socket.
struct Conn {
    sender: SendRequest<Body>,
    driver: tokio::task::JoinHandle<()>,
    last_used: Instant,
}

impl Drop for Conn {
    fn drop(&mut self) {
        self.driver.abort(); // closes the socket
    }
}

/// One Lightning node's HTTPS transport over Tor: its onion, port, TLS setup and at most one
/// open connection. Built for a checked config; holds no credential.
pub struct Transport {
    proxy: String,
    onion: String,
    port: u16,
    /// `onion:port`, the `Host` header.
    host: String,
    tls: TlsConnector,
    /// The connection being reused (an async mutex: held across awaits while a request runs).
    conn: tokio::sync::Mutex<Option<Conn>>,
    request_timeout: Duration,
    /// The user-facing text when the pinned certificate doesn't match (each kind's own words).
    pin_mismatch: &'static str,
}

impl Transport {
    /// Set up TLS for `onion` and `port` through `proxy`; `pinned` is the certificate's DER when
    /// the user pin one. The error is shown to the user as the "refused" reason.
    pub fn new(
        onion: &str,
        port: u16,
        proxy: &str,
        pinned: Option<Vec<u8>>,
        pin_mismatch: &'static str,
    ) -> Result<Self, String> {
        let config = tls::client_config(onion, pinned)?;
        Ok(Transport {
            proxy: proxy.to_string(),
            onion: onion.to_string(),
            port,
            host: format!("{onion}:{port}"),
            tls: TlsConnector::from(Arc::new(config)),
            conn: tokio::sync::Mutex::new(None),
            request_timeout: REQUEST_TIMEOUT,
            pin_mismatch,
        })
    }

    /// Tests: a shorter whole-request deadline.
    #[cfg(test)]
    pub fn with_request_timeout(mut self, timeout: Duration) -> Self {
        self.request_timeout = timeout;
        self
    }

    /// `method` to `path` with `headers` and `body`, on the reused connection (or a new one),
    /// within the whole-request deadline; returns the status and the whole body.
    pub async fn send(
        &self,
        method: Method,
        path: &str,
        headers: &[(&str, HeaderValue)],
        body: Bytes,
    ) -> Result<(StatusCode, Bytes), NodeError> {
        let answer = tokio::time::timeout(
            self.request_timeout,
            self.request(method, path, headers, body),
        )
        .await;
        match answer {
            Ok(answer) => answer,
            Err(_) => {
                *self.conn.lock().await = None; // a half-finished exchange: never reuse it
                Err(NodeError::Unreachable(format!(
                    "your Lightning node didn't answer within {} s",
                    self.request_timeout.as_secs()
                )))
            }
        }
    }

    /// One request on the reused connection (or a new one): the status and the whole body.
    ///
    /// Ownership: the connection is *taken out* of the slot for the request and put back only
    /// once the exchange completed. On any error it simply isn't put back — dropped, which
    /// closes it — so a broken connection is never reused.
    async fn request(
        &self,
        method: Method,
        path: &str,
        headers: &[(&str, HeaderValue)],
        body: Bytes,
    ) -> Result<(StatusCode, Bytes), NodeError> {
        let mut slot = self.conn.lock().await;
        let reusable = slot
            .take()
            .filter(|c| c.last_used.elapsed() < IDLE_REUSE && !c.sender.is_closed());
        let mut conn = match reusable {
            Some(conn) => conn,
            None => self.connect().await?,
        };
        let unreachable = |e: hyper::Error| {
            NodeError::Unreachable(format!("lost the connection to your Lightning node: {e}"))
        };
        conn.sender.ready().await.map_err(unreachable)?;
        let is_get = method == Method::GET;
        let mut builder = Request::builder()
            .method(method)
            .uri(path)
            .header(header::HOST, &self.host)
            .header(header::ACCEPT, "application/json");
        for (name, value) in headers {
            builder = builder.header(*name, value.clone());
        }
        let payload: Body = if is_get {
            Either::Left(Empty::new())
        } else {
            Either::Right(Full::new(body))
        };
        let request = builder
            .body(payload)
            .map_err(|e| NodeError::Invalid(format!("lightning: request: {e}")))?;
        let response = conn
            .sender
            .send_request(request)
            .await
            .map_err(unreachable)?;
        let status = response.status();
        let body = Limited::new(response.into_body(), MAX_RESPONSE_BYTES)
            .collect()
            .await
            .map_err(|e| {
                if e.downcast_ref::<http_body_util::LengthLimitError>()
                    .is_some()
                {
                    NodeError::TooLarge(format!(
                        "your node's answer is larger than {} MiB",
                        MAX_RESPONSE_BYTES / (1024 * 1024)
                    ))
                } else {
                    NodeError::Unreachable(format!(
                        "lost the connection to your Lightning node: {e}"
                    ))
                }
            })?
            .to_bytes();
        conn.last_used = Instant::now();
        *slot = Some(conn); // the exchange completed: keep the connection for the next request
        Ok((status, body))
    }

    /// A new connection: SOCKS5 through Tor (blocking, on the blocking pool), then TLS and the
    /// HTTP/1.1 handshake on the tokio side. One absolute deadline covers the whole setup. The
    /// blocking socket enforces it on every read/write, so it ends even if the caller's async
    /// timeout has already detached from the blocking task.
    async fn connect(&self) -> Result<Conn, NodeError> {
        let deadline = Instant::now() + self.request_timeout;
        let (proxy, onion, port) = (self.proxy.clone(), self.onion.clone(), self.port);
        // `Box<dyn Error>` isn't `Send`: the blocking side hands back text.
        let tunnel = tokio::task::spawn_blocking(move || -> Result<std::net::TcpStream, String> {
            let left = deadline
                .checked_duration_since(Instant::now())
                .filter(|d| !d.is_zero())
                .ok_or_else(|| "lightning: connection setup timed out".to_string())?;
            let tcp = socks5::connect_proxy(&proxy, left.min(PROXY_CONNECT_TIMEOUT))
                .map_err(|e| e.to_string())?;
            let mut stream = socks5::DeadlineStream::new(
                tcp,
                deadline,
                SOCKS_IO_TIMEOUT,
                SOCKS_IO_TIMEOUT,
                "lightning",
            );
            socks5::handshake(&mut stream, &onion, port)
                .map_err(|e| format!("tor: could not reach your Lightning node: {e}"))?;
            let tcp = stream.into_inner();
            tcp.set_read_timeout(None)
                .and_then(|()| tcp.set_write_timeout(None))
                .and_then(|()| tcp.set_nonblocking(true))
                .map_err(|e| e.to_string())?;
            Ok(tcp)
        })
        .await
        .map_err(|e| NodeError::Unreachable(format!("lightning: {e}")))?
        .map_err(NodeError::Unreachable)?;
        let io_error = |e: std::io::Error| NodeError::Unreachable(format!("lightning: {e}"));
        let tcp = tokio::net::TcpStream::from_std(tunnel).map_err(io_error)?;
        let name = ServerName::try_from(self.onion.clone()).map_err(|_| {
            NodeError::Unreachable("lightning: the onion isn't a valid name".into())
        })?;
        let deadline = tokio::time::Instant::from_std(deadline);
        let setup_timeout =
            || NodeError::Unreachable("lightning: connection setup timed out".to_string());
        let tls = tokio::time::timeout_at(deadline, self.tls.connect(name, tcp))
            .await
            .map_err(|_| setup_timeout())?
            .map_err(|e| NodeError::Unreachable(tls_error_text(&e, self.pin_mismatch)))?;
        let (sender, connection) = tokio::time::timeout_at(
            deadline,
            hyper::client::conn::http1::handshake(TokioIo::new(tls)),
        )
        .await
        .map_err(|_| setup_timeout())?
        .map_err(|e| NodeError::Unreachable(format!("lightning: HTTP: {e}")))?;
        let driver = tokio::spawn(async move {
            let _ = connection.await; // ends when the server closes, or with an abort
        });
        Ok(Conn {
            sender,
            driver,
            last_used: Instant::now(),
        })
    }
}

/// The text of a failed TLS handshake: the kind's words for a certificate that doesn't match the
/// pinned one, rustls' otherwise.
fn tls_error_text(e: &std::io::Error, pin_mismatch: &str) -> String {
    if tls::is_pin_mismatch(e) {
        pin_mismatch.to_string()
    } else {
        format!("TLS with your Lightning node failed: {e}")
    }
}
