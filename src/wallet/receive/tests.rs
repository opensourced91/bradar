use super::*;

const XPUB: &str = "xpub6CatWdiZiodmUeTDp8LT5or8nmbKNcuyvz7WyksVFkKB4RHwCD3XyuvPEbvqAQY3rAPshWcMLoP2fMFMKHPJ4ZeZXYVUhLv1VMrjPC7PW6V";
/// BIP84 test vectors: receive 0, 1 of the test xpub.
const R0: &str = "bc1qcr8te4kr609gcawutmrza0j4xv80jy8z306fyu";
const R1: &str = "bc1qnjg0jd8228aq7egyzacy8cys3knf9xvrerkf9g";

fn chain() -> Descriptor<DescriptorPublicKey> {
    crate::wallet::config::Wallet::new("w", format!("wpkh({XPUB}/<0;1>/*)"))
        .receive_chain()
        .unwrap()
        .unwrap()
}

fn used(indices: &[u32], addresses: &[&str]) -> Used {
    Used {
        indices: indices.iter().copied().collect(),
        addresses: addresses.iter().map(|a| a.to_string()).collect(),
    }
}

fn found(p: Pick) -> (u32, String) {
    match p {
        Pick::Found(i, a) => (i, a.to_string()),
        Pick::AtLimit(l) => panic!("at the limit {l}"),
    }
}

#[test]
fn index_is_strict_digits_up_to_the_cap() {
    assert_eq!(parse_index(None), Ok(None));
    assert_eq!(parse_index(Some("0")), Ok(Some(0)));
    assert_eq!(parse_index(Some("42")), Ok(Some(42)));
    assert_eq!(
        parse_index(Some(&MAX_ADDRESS_INDEX.to_string())),
        Ok(Some(MAX_ADDRESS_INDEX))
    );
    for bad in [
        "",
        "-1",
        "+1",
        " 1",
        "1 ",
        "1.0",
        "0x10",
        "abc",
        "100001",
        "4294967296",
    ] {
        assert!(parse_index(Some(bad)).is_err(), "{bad:?}");
    }
}

#[test]
fn the_limit_is_the_engines_watch_window() {
    assert_eq!(max_index(None, 20), 19); // nothing used: 0..20
    assert_eq!(max_index(Some(0), 20), 20);
    assert_eq!(max_index(Some(7), 20), 27);
    assert_eq!(max_index(Some(u32::MAX - 1), 20), MAX_ADDRESS_INDEX - 1);
}

// Lowest unused first — a hole below the last used one is handed out before anything above.
#[test]
fn the_lowest_unused_address_is_picked() {
    let c = chain();
    assert_eq!(
        found(pick(&c, &used(&[], &[]), 20, 0).unwrap()),
        (0, R0.into())
    );
    assert_eq!(found(pick(&c, &used(&[0], &[]), 20, 0).unwrap()).0, 1);
    assert_eq!(found(pick(&c, &used(&[0, 1, 3], &[]), 20, 0).unwrap()).0, 2);
    // A pending payment known only by address (no index): skipped all the same.
    assert_eq!(found(pick(&c, &used(&[], &[R0, R1]), 20, 0).unwrap()).0, 2);
}

// `from` steps forward to the next unused one, and never past the gap limit.
#[test]
fn next_steps_forward_and_stops_at_the_gap_limit() {
    let c = chain();
    let u = used(&[0, 1, 3, 4], &[]);
    assert_eq!(found(pick(&c, &u, 5, 2).unwrap()).0, 2);
    assert_eq!(found(pick(&c, &u, 5, 3).unwrap()).0, 5); // 3 and 4 are used
    assert_eq!(found(pick(&c, &u, 5, 9).unwrap()).0, 9); // last used 4 + gap 5
    assert_eq!(pick(&c, &u, 5, 10).unwrap(), Pick::AtLimit(9));
    assert_eq!(pick(&c, &used(&[], &[]), 3, 3).unwrap(), Pick::AtLimit(2));
    // Every address up to the limit used (by address): at the limit too.
    let all_used = used(&[0], &[R1]);
    assert_eq!(pick(&c, &all_used, 1, 0).unwrap(), Pick::AtLimit(1));
}

#[test]
fn the_qr_uri_is_uppercase_only_for_segwit() {
    let segwit: Address = R0.parse::<Address<_>>().unwrap().assume_checked();
    assert_eq!(qr_uri(&segwit), format!("BITCOIN:{}", R0.to_uppercase()));
    assert_eq!(copy_uri(&segwit), format!("bitcoin:{R0}"));
    // BIP44 vector for the "abandon … about" seed: base58 is case-sensitive, kept as is.
    let legacy = "1LqBGSKuX5yYUonjxT5qGfpUsXKYYWeabA";
    let legacy: Address = legacy.parse::<Address<_>>().unwrap().assume_checked();
    assert_eq!(
        qr_uri(&legacy),
        "bitcoin:1LqBGSKuX5yYUonjxT5qGfpUsXKYYWeabA"
    );
}

/// Rasterize the crate's SVG back into pixels: its dark modules are `M{x} {y}h{w}v{h}H{x}V{y}`
/// path segments over a white background rect.
fn rasterize(svg_text: &str) -> (usize, Vec<bool>) {
    let size: usize = svg_text
        .split("width=\"")
        .nth(1)
        .and_then(|s| s.split('"').next())
        .unwrap()
        .parse()
        .unwrap();
    let d = svg_text
        .split(" d=\"")
        .nth(1)
        .unwrap()
        .split('"')
        .next()
        .unwrap();
    let mut dark = vec![false; size * size];
    for seg in d.split('M').filter(|s| !s.is_empty()) {
        let nums: Vec<usize> = seg
            .split(|c: char| !c.is_ascii_digit())
            .filter(|s| !s.is_empty())
            .map(|s| s.parse().unwrap())
            .collect();
        let (x, y, w, h) = (nums[0], nums[1], nums[2], nums[3]);
        for yy in y..y + h {
            for xx in x..x + w {
                dark[yy * size + xx] = true;
            }
        }
    }
    (size, dark)
}

/// Decode an SVG from [`qr_svg`] with an independent QR reader (`rqrr`); its one payload.
pub(crate) fn decode_svg(svg_text: &str) -> String {
    let (size, dark) = rasterize(svg_text);
    let mut img = rqrr::PreparedImage::prepare_from_greyscale(size, size, |x, y| {
        if dark[y * size + x] { 0 } else { 255 }
    });
    let grids = img.detect_grids();
    assert_eq!(grids.len(), 1);
    grids[0].decode().unwrap().1
}

// The SVG decodes — with an independent QR reader — to exactly the uppercase BIP21 URI.
#[test]
fn the_qr_svg_decodes_to_the_uri() {
    let address: Address = R0.parse::<Address<_>>().unwrap().assume_checked();
    let uri = qr_uri(&address);
    let svg_text = qr_svg(&uri).unwrap();
    assert!(svg_text.starts_with("<?xml") && svg_text.contains("<svg xmlns="));
    assert!(svg_text.ends_with("</svg>"));
    assert!(!svg_text.contains("<script") && !svg_text.contains("href"));
    assert_eq!(
        decode_svg(&svg_text),
        format!("BITCOIN:{}", R0.to_uppercase())
    );
}
