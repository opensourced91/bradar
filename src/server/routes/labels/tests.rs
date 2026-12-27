use super::*;

#[test]
fn percent_decoding_is_strict_utf8() {
    assert_eq!(
        percent_decode("caf%C3%A9%20%25x").unwrap().as_str(),
        "café %x"
    );
    assert_eq!(percent_decode("plain").unwrap().as_str(), "plain");
    assert!(percent_decode("%zz").is_none());
    assert!(percent_decode("%C3").is_none(), "half a UTF-8 sequence");
    assert!(percent_decode("abc%4").is_none());
    // Exactly two hex digits: no sign, no space (`from_str_radix` alone accepts "+1").
    assert!(percent_decode("%+1").is_none());
    assert!(percent_decode("%-1").is_none());
    assert!(percent_decode("% 1").is_none());
    assert!(percent_decode("%é").is_none(), "a non-ASCII byte after %");
    assert_eq!(percent_decode("%4a%4A").unwrap().as_str(), "JJ");
}

#[test]
fn export_warning_follows_the_import_limits() {
    assert_eq!(
        (MAX_IMPORT_BYTES, MAX_IMPORT_LINES),
        (64 * 1024 * 1024, 500_000)
    );
    assert!(!export_over_import_limits(
        MAX_IMPORT_BYTES,
        MAX_IMPORT_LINES
    ));
    assert!(export_over_import_limits(MAX_IMPORT_BYTES + 1, 1));
    assert!(export_over_import_limits(1, MAX_IMPORT_LINES + 1));
}

#[test]
fn age_round_trip_and_its_refusals() {
    let plain = b"{\"type\":\"tx\",\"ref\":\"x\"}\n";
    let file = encrypt("correct horse battery staple", plain).unwrap();
    assert!(bip329::is_age(&file));
    assert_eq!(
        decrypt("correct horse battery staple", &file)
            .unwrap()
            .as_slice(),
        plain
    );
    assert_eq!(
        decrypt("wrong passphrase", &file).unwrap_err(),
        AgeFail::WrongPassphrase
    );
    // A hostile file asking for 2^30 scrypt work: refused before any work is done.
    let text = String::from_utf8_lossy(&file).into_owned();
    let header_end = text.find("\n---").unwrap();
    let stanza = text[..header_end]
        .lines()
        .find(|l| l.starts_with("-> scrypt "))
        .unwrap();
    let heavy = stanza.replace(&format!(" {EXPORT_WORK_FACTOR}"), " 30");
    let mut hostile = file.clone();
    let at = text.find(stanza).unwrap();
    hostile.splice(at..at + stanza.len(), heavy.bytes());
    let started = Instant::now();
    assert_eq!(
        decrypt("correct horse battery staple", &hostile).unwrap_err(),
        AgeFail::TooMuchWork(30)
    );
    assert!(started.elapsed() < Duration::from_secs(5));
    assert_eq!(
        decrypt("x", b"age-encryption.org/v1\ngarbage").unwrap_err(),
        AgeFail::Invalid
    );
}
