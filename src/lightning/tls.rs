//! TLS to your Lightning node (D45, D62): rustls with the `ring` provider, TLS 1.2 and 1.3 — and
//! a certificate check that fits a self-signed node reached over Tor.
//!
//! A node makes its own self-signed certificate. It names `localhost` and the machine's
//! addresses, never the onion, so the usual check (a CA chain + the host name) can't work.
//! Instead:
//!
//! - **A pinned certificate** (from an `lndconnect` link or the `tls.cert` file): the node must
//!   present exactly these bytes (DER, byte for byte). That proves it holds the key you pinned.
//! - **No certificate given:** any certificate is accepted — but only for a `.onion` host.
//!   The onion address is itself the hash of the service's key: Tor only connects to the holder
//!   of that key, so the address authenticates the node and TLS adds encryption on top.
//!
//! **Either way the handshake signatures are verified** ([`rustls::crypto::verify_tls12_signature`]
//! / `verify_tls13_signature` with the provider's algorithms): the server must prove it holds
//! the private key of the certificate it sent, so a pinned certificate can't be replayed by
//! someone without the key. Only the *chain* check is replaced, nothing else.
//!
//! No X.509 parsing of our own: certificates are compared as bytes, checked for shape with
//! rustls' own parser ([`rustls::server::ParsedCertificate`]), and read from PEM with
//! `rustls-pki-types`.

use rustls::DigitallySignedStruct;
use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use rustls::crypto::{CryptoProvider, WebPkiSupportedAlgorithms};
use rustls::pki_types::pem::PemObject;
use rustls::pki_types::{CertificateDer, ServerName, UnixTime};
use rustls::{CertificateError, Error, SignatureScheme};
use std::sync::Arc;

/// Largest certificate accepted, in bytes (DER). LND's is about 700 bytes.
pub const MAX_CERT_BYTES: usize = 8_192;

/// Largest PEM text accepted for a certificate.
pub const MAX_CERT_PEM: usize = 16_384;

/// The `ring` provider, which every TLS connection of the app uses.
fn provider() -> Arc<CryptoProvider> {
    Arc::new(rustls::crypto::ring::default_provider())
}

/// Read a certificate from PEM text (the `tls.cert` file, or what the page made of an
/// `lndconnect` link): exactly one `CERTIFICATE` block, at most [`MAX_CERT_BYTES`], one that
/// rustls can parse as an end-entity certificate. Returns its DER bytes; the error is shown to
/// the user.
pub fn cert_from_pem(pem: &str) -> Result<Vec<u8>, String> {
    let bad = || {
        "the TLS certificate isn't one this app can read: paste the whole tls.cert file \
         (-----BEGIN CERTIFICATE----- … -----END CERTIFICATE-----)"
            .to_string()
    };
    if pem.len() > MAX_CERT_PEM {
        return Err(bad());
    }
    let mut certs = CertificateDer::pem_slice_iter(pem.as_bytes());
    let cert = match (certs.next(), certs.next()) {
        (Some(Ok(cert)), None) => cert,
        _ => return Err(bad()),
    };
    check_cert(cert.as_ref())?;
    Ok(cert.as_ref().to_vec())
}

/// Is `der` a certificate of an acceptable size that rustls can parse?
pub fn check_cert(der: &[u8]) -> Result<(), String> {
    let cert = CertificateDer::from(der);
    if der.len() > MAX_CERT_BYTES || rustls::server::ParsedCertificate::try_from(&cert).is_err() {
        return Err("the TLS certificate isn't one this app can read".into());
    }
    Ok(())
}

/// The certificate check for one node: its onion name, and the pinned DER if any.
#[derive(Debug)]
pub struct NodeVerifier {
    onion: String,
    pinned: Option<Vec<u8>>,
    algorithms: WebPkiSupportedAlgorithms,
}

impl NodeVerifier {
    pub fn new(onion: &str, pinned: Option<Vec<u8>>) -> Self {
        NodeVerifier {
            onion: onion.to_ascii_lowercase(),
            pinned,
            algorithms: provider().signature_verification_algorithms,
        }
    }
}

/// The error the user reads when the node presents another certificate than the pinned one.
pub const PIN_MISMATCH: &str = "the node's TLS certificate isn't the one you entered (the node \
     may have made a new one: enter its current certificate in Settings → Node)";

impl ServerCertVerifier for NodeVerifier {
    fn verify_server_cert(
        &self,
        end_entity: &CertificateDer<'_>,
        _intermediates: &[CertificateDer<'_>],
        server_name: &ServerName<'_>,
        _ocsp_response: &[u8],
        _now: UnixTime,
    ) -> Result<ServerCertVerified, Error> {
        // Only ever the configured onion — the one name for which "any certificate" is sound.
        let ours = match server_name {
            ServerName::DnsName(name) => {
                let name = name.as_ref().to_ascii_lowercase();
                name == self.onion && name.ends_with(".onion")
            }
            _ => false,
        };
        if !ours {
            return Err(Error::General(
                "lightning: TLS only to the configured .onion".into(),
            ));
        }
        match &self.pinned {
            Some(pin) if end_entity.as_ref() != pin.as_slice() => Err(Error::InvalidCertificate(
                CertificateError::Other(rustls::OtherError(Arc::new(PinMismatch))),
            )),
            Some(_) => Ok(ServerCertVerified::assertion()),
            None => match rustls::server::ParsedCertificate::try_from(end_entity) {
                Ok(_) => Ok(ServerCertVerified::assertion()),
                Err(_) => Err(Error::InvalidCertificate(CertificateError::BadEncoding)),
            },
        }
    }

    fn verify_tls12_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, Error> {
        rustls::crypto::verify_tls12_signature(message, cert, dss, &self.algorithms)
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, Error> {
        rustls::crypto::verify_tls13_signature(message, cert, dss, &self.algorithms)
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.algorithms.supported_schemes()
    }
}

/// The pinned certificate didn't match (carried inside a rustls error).
#[derive(Debug)]
struct PinMismatch;

impl std::fmt::Display for PinMismatch {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(PIN_MISMATCH)
    }
}

impl std::error::Error for PinMismatch {}

/// Did a TLS connect fail because the node's certificate isn't the pinned one? (tokio-rustls
/// hands back an `io::Error` wrapping the rustls error that carries [`PinMismatch`].)
pub fn is_pin_mismatch(e: &std::io::Error) -> bool {
    let Some(Error::InvalidCertificate(CertificateError::Other(other))) =
        e.get_ref().and_then(|inner| inner.downcast_ref::<Error>())
    else {
        return false;
    };
    other.0.downcast_ref::<PinMismatch>().is_some()
}

/// The client config for one node: the `ring` provider, TLS 1.2 + 1.3, [`NodeVerifier`], no
/// client certificate, ALPN `http/1.1` (the only protocol the client speaks).
pub fn client_config(onion: &str, pinned: Option<Vec<u8>>) -> Result<rustls::ClientConfig, String> {
    let mut config = rustls::ClientConfig::builder_with_provider(provider())
        .with_protocol_versions(&[&rustls::version::TLS13, &rustls::version::TLS12])
        .map_err(|e| format!("lightning: TLS setup: {e}"))?
        .dangerous()
        .with_custom_certificate_verifier(Arc::new(NodeVerifier::new(onion, pinned)))
        .with_no_client_auth();
    config.alpn_protocols = vec![b"http/1.1".to_vec()];
    Ok(config)
}

#[cfg(test)]
mod tests;
