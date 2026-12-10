//! A minimal SOCKS5 client (RFC 1928) — just enough to reach an onion service through Tor.
//!
//! Why not a crate: the `socks` crate opened its own `TcpStream` and exposed no timeout for the
//! handshake, so a stuck proxy could hang a connect forever. Here [`DeadlineStream`] is the shared
//! absolute-deadline socket wrapper used by `chain::provider` and `lightning::lnd`, and
//! `connect_proxy` gives all loopback candidates one shared connect budget. [`handshake`] stays
//! generic over any `Read + Write`, so it also works with in-memory fakes and other stream wrappers.
//!
//! Scope, deliberately tiny: **no-auth** method negotiation + one `CONNECT` with
//! `ATYP = DOMAINNAME`. Sending the *hostname* (never a resolved IP) keeps DNS inside Tor — the
//! `.onion` name is meaningless to a normal resolver anyway, and resolving anything locally would
//! leak to the LAN's DNS server. Every proxy reply byte is validated; anything unexpected errors.

use std::error::Error;
use std::io::{self, Read, Write};
use std::net::{SocketAddr, TcpStream, ToSocketAddrs};
use std::time::{Duration, Instant};

const VERSION: u8 = 0x05;
const METHOD_NO_AUTH: u8 = 0x00;
const METHOD_NONE_ACCEPTABLE: u8 = 0xFF;
const CMD_CONNECT: u8 = 0x01;
const RESERVED: u8 = 0x00;
const ATYP_IPV4: u8 = 0x01;
const ATYP_DOMAIN: u8 = 0x03;
const ATYP_IPV6: u8 = 0x04;
const REPLY_SUCCEEDED: u8 = 0x00;

/// A `TcpStream` whose every read and write must finish before an absolute `deadline`.
///
/// Before each I/O it shrinks the socket timeout to `min(per-op timeout, time left)`, and errors
/// with `TimedOut` once no time is left. Callers such as `BufReader` and [`handshake`] funnel every
/// underlying read through here, so even a reply trickled byte by byte can't outlive the deadline.
pub(crate) struct DeadlineStream {
    stream: TcpStream,
    deadline: Instant,
    read_timeout: Duration,
    write_timeout: Duration,
    context: &'static str,
}

impl DeadlineStream {
    /// Wrap `stream` with an absolute deadline, separate per-operation limits and a short context
    /// for timeout errors.
    pub(crate) fn new(
        stream: TcpStream,
        deadline: Instant,
        read_timeout: Duration,
        write_timeout: Duration,
        context: &'static str,
    ) -> Self {
        Self {
            stream,
            deadline,
            read_timeout,
            write_timeout,
            context,
        }
    }

    /// Give the next operation a new absolute deadline.
    pub(crate) fn set_deadline(&mut self, deadline: Instant) {
        self.deadline = deadline;
    }

    /// Return the wrapped socket, for example to switch it to non-blocking mode after a handshake.
    pub(crate) fn into_inner(self) -> TcpStream {
        self.stream
    }

    /// Time left before the deadline, or a `TimedOut` error if it has passed.
    fn remaining(&self) -> io::Result<Duration> {
        self.deadline
            .checked_duration_since(Instant::now())
            .filter(|d| !d.is_zero())
            .ok_or_else(|| self.deadline_error())
    }

    /// Socket timeouts surface as `WouldBlock` on some platforms (macOS) and `TimedOut` on others;
    /// say which limit fired instead of "Resource temporarily unavailable".
    fn explain(&self, e: io::Error) -> io::Error {
        match e.kind() {
            io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut => match self.remaining() {
                Err(deadline) => deadline,
                Ok(_) => io::Error::new(
                    io::ErrorKind::TimedOut,
                    format!("{}: socket timed out", self.context),
                ),
            },
            _ => e,
        }
    }

    fn deadline_error(&self) -> io::Error {
        io::Error::new(
            io::ErrorKind::TimedOut,
            format!("{}: overall deadline exceeded", self.context),
        )
    }
}

impl Read for DeadlineStream {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let left = self.remaining()?;
        self.stream
            .set_read_timeout(Some(left.min(self.read_timeout)))?;
        self.stream.read(buf).map_err(|e| self.explain(e))
    }
}

impl Write for DeadlineStream {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        let left = self.remaining()?;
        self.stream
            .set_write_timeout(Some(left.min(self.write_timeout)))?;
        self.stream.write(buf).map_err(|e| self.explain(e))
    }

    fn flush(&mut self) -> io::Result<()> {
        self.stream.flush()
    }
}

/// Open a plain TCP connection to the SOCKS proxy at `proxy` (`host:port`), giving all candidate
/// addresses a combined `timeout`. The proxy is local (Tor), so resolving *its* name is fine.
/// Only resolved loopback addresses are tried; if there are none, the resolved addresses are
/// named in the error and no connection is attempted (D29).
pub fn connect_proxy(proxy: &str, timeout: Duration) -> Result<TcpStream, Box<dyn Error>> {
    let addrs: Vec<SocketAddr> = proxy
        .to_socket_addrs()
        .map_err(|e| format!("tor proxy address {proxy:?}: {e}"))?
        .collect();
    connect_resolved(proxy, addrs, timeout)
}

/// Connect to the loopback answers for `proxy`, keeping DNS out of tests of the D29 boundary.
fn connect_resolved(
    proxy: &str,
    addrs: Vec<SocketAddr>,
    timeout: Duration,
) -> Result<TcpStream, Box<dyn Error>> {
    if addrs.is_empty() {
        return Err(format!("tor proxy address {proxy:?} resolved to nothing").into());
    }
    if !addrs.iter().any(|addr| addr.ip().is_loopback()) {
        return Err(format!(
            "the Tor proxy must be on this machine; {proxy} resolved to {addrs:?}, \
             none of them loopback"
        )
        .into());
    }

    let deadline = Instant::now() + timeout;
    let mut last_err = None;
    for addr in addrs.into_iter().filter(|addr| addr.ip().is_loopback()) {
        let Some(left) = deadline
            .checked_duration_since(Instant::now())
            .filter(|d| !d.is_zero())
        else {
            last_err = Some(io::Error::new(
                io::ErrorKind::TimedOut,
                "tor proxy connect deadline exceeded",
            ));
            break;
        };
        match TcpStream::connect_timeout(&addr, left) {
            Ok(stream) => return Ok(stream),
            Err(e) => last_err = Some(e),
        }
    }
    Err(match last_err {
        Some(e) => format!("could not reach the tor proxy at {proxy}: {e}").into(),
        None => format!("tor proxy address {proxy:?} resolved to no loopback address").into(),
    })
}

/// Run the SOCKS5 handshake over an already-connected `stream`, asking the proxy to `CONNECT`
/// to `host:port` by name. On `Ok`, the stream is a transparent pipe to the target.
///
/// Generic over `Read + Write` so it is unit-tested against an in-memory fake proxy, and so the
/// caller can pass a deadline-enforcing wrapper: the handshake itself sets no timeouts.
pub fn handshake<S: Read + Write>(
    stream: &mut S,
    host: &str,
    port: u16,
) -> Result<(), Box<dyn Error>> {
    // The DOMAINNAME length is one byte; an empty name is meaningless.
    let host_len = u8::try_from(host.len())
        .ok()
        .filter(|&n| n > 0)
        .ok_or("socks5: target hostname must be 1–255 bytes")?;

    // 1. Method negotiation: we offer exactly one method, "no authentication".
    stream.write_all(&[VERSION, 1, METHOD_NO_AUTH])?;
    let mut choice = [0u8; 2];
    stream.read_exact(&mut choice)?;
    if choice[0] != VERSION {
        return Err(format!("socks5: proxy replied with version {}", choice[0]).into());
    }
    match choice[1] {
        METHOD_NO_AUTH => {}
        METHOD_NONE_ACCEPTABLE => return Err("socks5: proxy requires authentication".into()),
        other => return Err(format!("socks5: proxy chose unsupported method {other}").into()),
    }

    // 2. CONNECT request: VER CMD RSV ATYP=DOMAIN LEN NAME PORT(big-endian).
    let mut req = Vec::with_capacity(7 + host.len());
    req.extend_from_slice(&[VERSION, CMD_CONNECT, RESERVED, ATYP_DOMAIN, host_len]);
    req.extend_from_slice(host.as_bytes());
    req.extend_from_slice(&port.to_be_bytes());
    stream.write_all(&req)?;

    // 3. Reply header: VER REP RSV ATYP.
    let mut head = [0u8; 4];
    stream.read_exact(&mut head)?;
    if head[0] != VERSION {
        return Err(format!("socks5: proxy replied with version {}", head[0]).into());
    }
    if head[1] != REPLY_SUCCEEDED {
        return Err(format!("socks5: connect failed: {}", reply_text(head[1])).into());
    }
    if head[2] != RESERVED {
        return Err("socks5: malformed reply (reserved byte not zero)".into());
    }
    // 4. Drain the bound address + port. We don't use them, but they must be consumed so the
    //    first byte the caller reads is the target's, not leftover handshake.
    let addr_len = match head[3] {
        ATYP_IPV4 => 4,
        ATYP_IPV6 => 16,
        ATYP_DOMAIN => {
            let mut len = [0u8; 1];
            stream.read_exact(&mut len)?;
            usize::from(len[0])
        }
        other => return Err(format!("socks5: malformed reply (address type {other})").into()),
    };
    let mut bound = vec![0u8; addr_len + 2]; // address + 2-byte port; at most 257 bytes
    stream.read_exact(&mut bound)?;
    Ok(())
}

/// Human text for a SOCKS5 reply code (RFC 1928 §6). Tor uses these to say *why* an onion
/// connect failed — e.g. "host unreachable" when the hidden service is down.
fn reply_text(code: u8) -> String {
    match code {
        0x01 => "general SOCKS server failure".into(),
        0x02 => "connection not allowed by ruleset".into(),
        0x03 => "network unreachable".into(),
        0x04 => "host unreachable (is the onion address right and the server online?)".into(),
        0x05 => "connection refused".into(),
        0x06 => "TTL expired (Tor gave up building a circuit)".into(),
        0x07 => "command not supported".into(),
        0x08 => "address type not supported".into(),
        other => format!("reply code {other:#04x}"),
    }
}

#[cfg(test)]
mod tests;
