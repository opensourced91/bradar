use super::*;
use crate::testing::fake_electrum::FAKE_ONION;
use crate::testing::fake_lnd::TestCert;

fn name(s: &str) -> ServerName<'static> {
    ServerName::try_from(s.to_string()).unwrap()
}

#[test]
fn reads_one_pem_certificate_and_refuses_anything_else() {
    let cert = TestCert::new();
    assert_eq!(cert_from_pem(&cert.pem).unwrap(), cert.der);
    let two = format!("{}\n{}", cert.pem, TestCert::new().pem);
    assert!(cert_from_pem(&two).is_err(), "two certificates");
    assert!(cert_from_pem("").is_err());
    assert!(
        cert_from_pem("-----BEGIN CERTIFICATE-----\nAAAA\n-----END CERTIFICATE-----\n").is_err()
    );
    assert!(cert_from_pem(&"x".repeat(MAX_CERT_PEM + 1)).is_err());
    assert!(
        check_cert(&[0x30, 0x03, 0x02, 0x01, 0x00]).is_err(),
        "DER that isn't a certificate"
    );
}

#[test]
fn any_certificate_only_for_the_configured_onion() {
    let cert = TestCert::new();
    let der = CertificateDer::from(cert.der.clone());
    let v = NodeVerifier::new(FAKE_ONION, None);
    assert!(
        v.verify_server_cert(&der, &[], &name(FAKE_ONION), &[], UnixTime::now())
            .is_ok()
    );
    let other = "otheronionotheronionotheronionotheronionotheronionother.onion";
    assert!(
        v.verify_server_cert(&der, &[], &name(other), &[], UnixTime::now())
            .is_err()
    );
    // A clearnet name is refused even when it is the configured one.
    let clear = NodeVerifier::new("node.example.com", None);
    assert!(
        clear
            .verify_server_cert(&der, &[], &name("node.example.com"), &[], UnixTime::now())
            .is_err()
    );
    let ip = ServerName::IpAddress(std::net::Ipv4Addr::LOCALHOST.into());
    assert!(
        v.verify_server_cert(&der, &[], &ip, &[], UnixTime::now())
            .is_err()
    );
}

#[test]
fn a_pinned_certificate_must_match_byte_for_byte() {
    let cert = TestCert::new();
    let v = NodeVerifier::new(FAKE_ONION, Some(cert.der.clone()));
    let same = CertificateDer::from(cert.der.clone());
    assert!(
        v.verify_server_cert(&same, &[], &name(FAKE_ONION), &[], UnixTime::now())
            .is_ok()
    );
    let other = CertificateDer::from(TestCert::new().der);
    let e = v
        .verify_server_cert(&other, &[], &name(FAKE_ONION), &[], UnixTime::now())
        .unwrap_err();
    let pin = matches!(&e, Error::InvalidCertificate(CertificateError::Other(o))
        if o.0.downcast_ref::<PinMismatch>().is_some());
    assert!(pin, "{e}");
}

// That the handshake signatures are still verified is proven end to end, where it can be
// provoked: a node presenting a certificate whose key it doesn't hold
// (`lnd::tests::a_certificate_without_its_key_fails_the_handshake`).
