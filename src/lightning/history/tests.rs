use super::*;

#[test]
fn values_from_the_node_are_checked() {
    assert_eq!(check_index(1), Ok(1));
    assert!(check_index(0).is_err() && check_index(MAX_INDEX + 1).is_err());
    let hash = "AB".repeat(32);
    assert_eq!(check_hash(&hash), Ok("ab".repeat(32)));
    for bad in [
        "ab".repeat(31),
        "zz".repeat(32),
        format!("{hash}00"),
        String::new(),
    ] {
        assert!(check_hash(&bad).is_err(), "{bad}");
    }
    assert!(check_pubkey(&format!("02{}", "a".repeat(64))).is_ok());
    assert!(check_pubkey(&format!("04{}", "a".repeat(64))).is_err());
    assert!(check_pubkey(&"a".repeat(66)).is_err());
    assert_eq!(check_msat(MAX_MSAT), Ok(MAX_MSAT));
    assert!(check_msat(MAX_MSAT + 1).is_err());
    let now = 1_800_000_000;
    assert_eq!(check_time(1_700_000_000, now), Ok(1_700_000_000));
    for bad in [0, 1_000, (now + CLOCK_SLACK + 1) as u64, u64::MAX] {
        assert!(check_time(bad, now).is_err(), "{bad}");
    }
}

#[test]
fn a_memo_is_cleaned_and_cut_on_a_character_boundary() {
    assert_eq!(
        clean_memo("  Coffee\nbeans\u{0}\u{202E}x "),
        "Coffee beans  x"
    );
    // 1,023 ASCII bytes and then a 4-byte emoji: the emoji doesn't fit, nothing is split.
    let long = format!("{}🍕🍕", "a".repeat(MAX_MEMO_BYTES - 1));
    let cut = clean_memo(&long);
    assert_eq!(cut, "a".repeat(MAX_MEMO_BYTES - 1));
    let emoji = "🍕".repeat(400); // 1,600 bytes
    let cut = clean_memo(&emoji);
    assert!(cut.len() <= MAX_MEMO_BYTES && cut.chars().all(|c| c == '🍕'));
    assert_eq!(cut.len(), 1_024);
}

fn payments(indexes: &[u64]) -> Batch {
    Batch::Payments(
        indexes
            .iter()
            .map(|&index| Payment {
                index,
                hash: "00".repeat(32),
                amount_msat: 1,
                fee_msat: 0,
                status: PaymentStatus::Succeeded,
                created: MIN_TIME,
                settled: None,
                destination: None,
                groupid: None,
            })
            .collect(),
    )
}

/// The paging contract: exclusive offsets, the asked direction, no repeats, ≤ max.
#[test]
fn a_page_must_page_as_documented() {
    let fwd = |offset, max| PageRequest {
        offset,
        max,
        reversed: false,
    };
    let back = |offset, max| PageRequest {
        offset,
        max,
        reversed: true,
    };
    assert!(check_page(fwd(10, 3), &payments(&[11, 12, 15])).is_ok());
    assert!(check_page(fwd(10, 3), &payments(&[])).is_ok());
    assert!(check_page(back(0, 3), &payments(&[7, 8, 9])).is_ok());
    assert!(check_page(back(10, 3), &payments(&[7, 8, 9])).is_ok());
    for (request, page) in [
        (fwd(10, 3), payments(&[10, 11])), // the offset itself: not exclusive
        (fwd(10, 3), payments(&[9])),      // behind the offset
        (back(10, 3), payments(&[10])),    // reversed, not exclusive
        (back(10, 3), payments(&[11])),    // reversed, the wrong way
        (fwd(0, 2), payments(&[1, 2, 3])), // more than asked
        (fwd(0, 3), payments(&[1, 1])),    // a repeat
    ] {
        assert!(check_page(request, &page).is_err(), "{request:?} {page:?}");
    }
}
