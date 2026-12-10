use super::*;
use std::io::Cursor;
use std::net::TcpListener;

/// An in-memory fake proxy: reads come from a scripted reply, writes are recorded.
struct FakeProxy {
    reply: Cursor<Vec<u8>>,
    sent: Vec<u8>,
}
impl FakeProxy {
    fn new(reply: &[u8]) -> Self {
        Self {
            reply: Cursor::new(reply.to_vec()),
            sent: Vec::new(),
        }
    }
}
impl Read for FakeProxy {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        self.reply.read(buf)
    }
}
impl Write for FakeProxy {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.sent.write(buf)
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

const OK_METHOD: [u8; 2] = [5, 0];
const OK_REPLY_V4: [u8; 10] = [5, 0, 0, 1, 0, 0, 0, 0, 0, 0];

/// A syntactically valid v3 onion (D29), as every target the app sends is.
const HOST: &str = crate::testing::fake_electrum::FAKE_ONION;

fn script(parts: &[&[u8]]) -> Vec<u8> {
    parts.concat()
}

#[test]
fn sends_hostname_not_ip_and_succeeds() {
    let mut p = FakeProxy::new(&script(&[&OK_METHOD, &OK_REPLY_V4]));
    handshake(&mut p, HOST, 50001).unwrap();
    let mut expected = vec![5, 1, 0, 5, 1, 0, 3, u8::try_from(HOST.len()).unwrap()];
    expected.extend_from_slice(HOST.as_bytes());
    expected.extend_from_slice(&50001u16.to_be_bytes());
    assert_eq!(p.sent, expected);
    assert_eq!(p.reply.position() as usize, p.reply.get_ref().len()); // reply fully drained
}

#[test]
fn drains_a_domain_bound_address() {
    let reply = script(&[&OK_METHOD, &[5, 0, 0, 3, 3], b"xyz", &[0, 80]]);
    let mut p = FakeProxy::new(&reply);
    handshake(&mut p, HOST, 1).unwrap();
    assert_eq!(p.reply.position() as usize, reply.len());
}

#[test]
fn rejects_auth_required() {
    let mut p = FakeProxy::new(&[5, 0xFF]);
    let e = handshake(&mut p, HOST, 1).unwrap_err();
    assert!(e.to_string().contains("authentication"));
}

#[test]
fn rejects_wrong_version() {
    let mut p = FakeProxy::new(&[4, 0]);
    assert!(handshake(&mut p, HOST, 1).is_err());
}

#[test]
fn reports_connect_failure_code() {
    let mut p = FakeProxy::new(&script(&[&OK_METHOD, &[5, 4, 0, 1, 0, 0, 0, 0, 0, 0]]));
    let e = handshake(&mut p, HOST, 1).unwrap_err();
    assert!(e.to_string().contains("host unreachable"));
}

#[test]
fn rejects_nonzero_reserved_and_unknown_atyp() {
    let mut p = FakeProxy::new(&script(&[&OK_METHOD, &[5, 0, 1, 1, 0, 0, 0, 0, 0, 0]]));
    assert!(handshake(&mut p, HOST, 1).is_err());
    let mut p = FakeProxy::new(&script(&[&OK_METHOD, &[5, 0, 0, 9]]));
    assert!(handshake(&mut p, HOST, 1).is_err());
}

#[test]
fn errors_on_truncated_reply() {
    // Proxy closes mid-reply: read_exact must error, not hand back a half-open stream.
    let mut p = FakeProxy::new(&script(&[&OK_METHOD, &[5, 0, 0, 1, 127]]));
    assert!(handshake(&mut p, HOST, 1).is_err());
}

#[test]
fn a_trickled_handshake_hits_the_absolute_deadline() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    let proxy = std::thread::spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();
        let mut greeting = [0; 3];
        stream.read_exact(&mut greeting).unwrap();
        stream.write_all(&[5]).unwrap();
        std::thread::sleep(Duration::from_millis(150));
        let _ = stream.write_all(&[0]);
    });
    let tcp = TcpStream::connect(addr).unwrap();
    let mut stream = DeadlineStream::new(
        tcp,
        Instant::now() + Duration::from_millis(50),
        Duration::from_secs(1),
        Duration::from_secs(1),
        "test",
    );
    let err = handshake(&mut stream, HOST, 1).unwrap_err();
    assert!(err.to_string().contains("overall deadline"), "{err}");
    proxy.join().unwrap();
}

#[test]
fn rejects_empty_or_oversized_hostname_before_sending() {
    let mut p = FakeProxy::new(&OK_METHOD);
    assert!(handshake(&mut p, "", 1).is_err());
    assert!(handshake(&mut p, &"a".repeat(256), 1).is_err());
    assert!(p.sent.is_empty()); // nothing went on the wire
}

#[test]
fn refuses_a_proxy_that_resolves_off_loopback() {
    // TEST-NET-1 is an address literal, so this test never asks a DNS server.
    let err = connect_proxy("192.0.2.1:9050", Duration::from_millis(1)).unwrap_err();
    let text = err.to_string();
    assert!(
        text.contains("the Tor proxy must be on this machine")
            && text.contains("192.0.2.1:9050 resolved to"),
        "{text}"
    );
}

#[test]
fn localhost_connects_with_a_loopback_answer_among_remote_ones() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let local = listener.local_addr().unwrap();
    let proxy = format!("localhost:{}", local.port());
    let remote = "192.0.2.1:9050".parse().unwrap();
    let stream = connect_resolved(&proxy, vec![remote, local], Duration::from_secs(1)).unwrap();
    assert_eq!(stream.peer_addr().unwrap(), local);
}
