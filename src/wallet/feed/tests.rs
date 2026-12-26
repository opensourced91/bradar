use super::*;
use crate::wallet::classify::TxType;

/// An on-chain row at `height` (its block time 600 s a block from 1,700,000,000) — `time`
/// overrides it.
fn tx(height: u32, time: Option<i64>) -> TxSummary {
    TxSummary {
        txid: format!("{:064x}", height),
        height,
        time,
        tx_type: TxType::Received,
        net: 1,
        fee: None,
        fee_shared: false,
        vsize: None,
        wallets: vec![],
        label: None,
        channel: None,
    }
}

/// A Lightning row at `time`, index `index` (a payment when `payment`).
fn ln(time: i64, payment: bool, index: u64) -> Movement {
    Movement {
        kind: if payment { "sent" } else { "received" },
        status: if payment { "succeeded" } else { "settled" },
        amount_msat: Some(1_000),
        fee_msat: None,
        time,
        memo: None,
        keysend: false,
        destination: None,
        cursor: LnCursor {
            time,
            payment,
            index,
        }
        .to_string(),
    }
}

/// A short name per item, for comparing pages: `o<height>` or `l<index>`.
fn names(items: &[FeedItem]) -> Vec<String> {
    items
        .iter()
        .map(|i| match i {
            FeedItem::Onchain(t) => format!("o{}", t.height),
            FeedItem::Lightning(m) => format!("l{}", m.cursor.rsplit(':').next().unwrap()),
        })
        .collect()
}

// ---- the cursor ----

#[test]
fn the_cursor_round_trips_every_shape() {
    let txid = "ab".repeat(32);
    for text in [
        format!("o:812345:{txid}|l:1700000000:p:42"),
        format!("o:812345:{txid}"),
        "l:1700000000:i:7".to_string(),
        "o:|l:".to_string(),
        "o:".to_string(),
        "l:".to_string(),
        "o:|l:5:p:1".to_string(),
        format!("o:9:{txid}|l:"),
    ] {
        let c = FeedCursor::parse(&text).unwrap();
        assert_eq!(c.to_string(), text);
    }
    let c = FeedCursor::parse(&format!("o:812345:{txid}")).unwrap();
    assert_eq!(
        c.lightning, None,
        "a part left out: that source is finished"
    );
    assert_eq!(
        FeedCursor::parse("o:|l:").unwrap(),
        FeedCursor::start(Source::All)
    );
}

#[test]
fn the_cursor_is_parsed_strictly() {
    let txid = "ab".repeat(32);
    let long = format!("o:1:{txid}|l:1:p:1{}", "0".repeat(100));
    for bad in [
        "",
        "|",
        "x:",
        "o",
        "l:|o:",
        "o:|o:",
        "l:|l:",
        "o:|l:|o:",
        "o: |l:",
        "o:1:abc",
        "o:-1:x",
        &format!("o:1:{}", txid.to_uppercase()),
        "l:1:x:1",
        "l:1:p:0",
        "l:1:p",
        &format!("o:812345:{txid}|"),
        &format!("|o:812345:{txid}"),
        &format!("812345:{txid}"),
        &long,
    ] {
        assert!(FeedCursor::parse(bad).is_err(), "{bad:?}");
    }
    assert!(long.len() > MAX_CURSOR_LEN);
}

#[test]
fn sources_and_failed_are_parsed_strictly() {
    let list = transactions::parse_list_query(None, None, None, None, &[]).unwrap();
    let q = parse_query(list.clone(), None, None, None).unwrap();
    assert_eq!((q.source, q.failed, q.first()), (Source::All, false, true));
    let q = parse_query(list.clone(), Some("lightning"), Some("1"), None).unwrap();
    assert_eq!((q.source, q.failed), (Source::Lightning, true));
    assert_eq!(q.cursor, FeedCursor::start(Source::Lightning));
    assert!(
        parse_query(list.clone(), Some("onchain"), Some("0"), Some("o:"))
            .unwrap()
            .first()
    );
    for (source, failed) in [
        (Some("All"), None),
        (Some(""), None),
        (Some("onchain,lightning"), None),
        (None, Some("yes")),
        (None, Some("")),
    ] {
        assert!(
            parse_query(list.clone(), source, failed, None).is_err(),
            "{source:?} {failed:?}"
        );
    }
}

#[test]
fn lightning_is_left_out_under_a_wallet_filter_and_a_search() {
    let known = vec!["A".to_string()];
    let all = parse_query(
        transactions::parse_list_query(None, None, None, None, &known).unwrap(),
        None,
        None,
        None,
    )
    .unwrap();
    assert!(all.lightning_listed(Some("node"), false));
    assert!(!all.lightning_listed(None, false), "no node");
    assert!(!all.lightning_listed(Some("node"), true), "a label search");
    let one = parse_query(
        transactions::parse_list_query(Some("A"), None, None, None, &known).unwrap(),
        None,
        None,
        None,
    )
    .unwrap();
    assert!(
        !one.lightning_listed(Some("node"), false),
        "a wallet filter"
    );
    assert_eq!(
        ln_filter(Some(TypeFilter::Internal)),
        ln::Filter::ToYourself
    );
    assert_eq!(ln_filter(Some(TypeFilter::Received)), ln::Filter::Received);
    assert_eq!(ln_filter(Some(TypeFilter::Sent)), ln::Filter::Sent);
    assert_eq!(ln_filter(None), ln::Filter::All);
}

// ---- the merge ----

#[test]
fn the_merge_is_by_time_and_takes_prefixes() {
    let t = 1_700_000_000;
    let o = vec![
        tx(30, Some(t + 300)),
        tx(20, Some(t + 200)),
        tx(10, Some(t + 100)),
    ];
    let l = vec![
        ln(t + 250, true, 3),
        ln(t + 200, false, 2),
        ln(t + 50, true, 1),
    ];
    let (items, a, b) = merge(o.clone(), l.clone(), 10);
    assert_eq!(
        names(&items),
        ["o30", "l3", "o20", "l2", "o10", "l1"],
        "at the same second, on-chain first"
    );
    assert_eq!((a, b), (3, 3));
    let (items, a, b) = merge(o, l, 3);
    assert_eq!(names(&items), ["o30", "l3", "o20"]);
    assert_eq!((a, b), (2, 1));
    // No block time: taken as soon as it heads its list, so it keeps its place there.
    let (items, ..) = merge(
        vec![tx(9, None), tx(8, Some(t))],
        vec![ln(t + 10, true, 1)],
        5,
    );
    assert_eq!(names(&items), ["o9", "l1", "o8"]);
    assert!(merge(Vec::new(), Vec::new(), 5).0.is_empty());
}

// ---- paging: every item once, in order, at every page size ----

/// A source as the stores read it: the items that pass `after` (the SQL bound), in their
/// newest-first order, at most `limit`, and whether more follow.
fn read<T: Clone>(all: &[T], after: impl Fn(&T) -> bool, limit: usize) -> SourcePage<T> {
    let rest: Vec<T> = all.iter().filter(|t| after(t)).cloned().collect();
    SourcePage {
        more: rest.len() > limit,
        items: rest.into_iter().take(limit).collect(),
    }
}

/// On-chain: strictly after `c` in (height DESC, txid DESC) — `PAGE_SQL`'s bound.
fn after_tx(t: &TxSummary, c: Option<&Cursor>) -> bool {
    c.is_none_or(|c| (t.height, t.txid.as_str()) < (c.height, c.txid.as_str()))
}

/// Lightning: `payment_candidates` / `invoice_candidates`' bounds after `c`.
fn after_ln(m: &Movement, c: Option<&LnCursor>) -> bool {
    let Some(c) = c else { return true };
    let me = LnCursor::parse(&m.cursor).unwrap();
    let bound = match (me.payment, c.payment) {
        (true, true) => (c.time, c.index),
        (true, false) => (c.time, 0),
        (false, true) => (c.time, u64::MAX),
        (false, false) => (c.time, c.index),
    };
    (me.time, me.index) < bound
}

/// Load every page of the feed over the two lists; `between` runs before each page after the
/// first (the live engine storing something new). Returns the names, in order.
fn walk(
    onchain: &mut Vec<TxSummary>,
    lightning: &mut Vec<Movement>,
    limit: usize,
    mut between: impl FnMut(&mut Vec<TxSummary>, &mut Vec<Movement>),
) -> Vec<String> {
    let mut seen = Vec::new();
    let mut cursor = FeedCursor::start(Source::All);
    for page in 0.. {
        assert!(page < 1_000, "the walk never ends");
        if page > 0 {
            between(onchain, lightning);
        }
        let o = cursor
            .onchain
            .as_ref()
            .map(|p| read(onchain, |t| after_tx(t, p.after()), limit));
        let l = cursor
            .lightning
            .as_ref()
            .map(|p| read(lightning, |m| after_ln(m, p.after()), limit));
        let (items, next) = assemble(cursor, o, l, limit);
        assert!(items.len() <= limit);
        seen.extend(names(&items));
        match next {
            // Through its text, as the page sends it back.
            Some(text) => cursor = FeedCursor::parse(&text).unwrap(),
            None => break,
        }
    }
    seen
}

fn history() -> (Vec<TxSummary>, Vec<Movement>) {
    let t = 1_700_000_000;
    let o: Vec<_> = [90, 80, 70, 60, 50, 40, 30]
        .into_iter()
        .map(|h| tx(h, Some(t + i64::from(h) * 10)))
        .collect();
    // Lightning: a run newer than every block, some between, a run older than every block.
    let l: Vec<_> = [
        (1_000, 9),
        (950, 8),
        (850, 7),
        (650, 6),
        (645, 5),
        (100, 4),
        (90, 3),
        (80, 2),
    ]
    .into_iter()
    .map(|(dt, i)| ln(t + dt, i % 2 == 0, i))
    .collect();
    (o, l)
}

#[test]
fn paging_is_exact_at_every_page_size() {
    let (o, l) = history();
    let (whole, ..) = merge(o.clone(), l.clone(), usize::MAX);
    let whole = names(&whole);
    assert_eq!(whole.len(), 15);
    for limit in 1..=16 {
        let seen = walk(&mut o.clone(), &mut l.clone(), limit, |_, _| {});
        assert_eq!(seen, whole, "limit {limit}");
    }
    // One source empty, or both.
    assert_eq!(
        walk(&mut o.clone(), &mut Vec::new(), 2, |_, _| {}),
        names(&merge(o.clone(), Vec::new(), 99).0)
    );
    assert_eq!(
        walk(&mut Vec::new(), &mut l.clone(), 3, |_, _| {}),
        names(&merge(Vec::new(), l.clone(), 99).0)
    );
    assert!(walk(&mut Vec::new(), &mut Vec::new(), 3, |_, _| {}).is_empty());
}

/// New items stored between two loads are newer than both cursors: *Load more* never shows
/// one twice nor skips one it would have shown.
#[test]
fn items_stored_between_loads_cause_no_duplicate_and_no_gap() {
    let (o, l) = history();
    // And the other way round: on-chain newest, Lightning all payments.
    let o2: Vec<_> = o
        .iter()
        .map(|t| tx(t.height, t.time.map(|x| x + 10_000)))
        .collect();
    let l2: Vec<_> = l
        .iter()
        .map(|m| ln(m.time, true, LnCursor::parse(&m.cursor).unwrap().index))
        .collect();
    for (o, l) in [(o, l), (o2, l2)] {
        stored_between(o, l);
    }
}

fn stored_between(o: Vec<TxSummary>, l: Vec<Movement>) {
    let whole = names(&merge(o.clone(), l.clone(), usize::MAX).0);
    for limit in 1..=5 {
        let mut n = 0u32;
        let seen = walk(&mut o.clone(), &mut l.clone(), limit, |o, l| {
            n += 1;
            // A new block and a new payment, both newest.
            o.insert(0, tx(1_000 + n, Some(1_800_000_000 + i64::from(n))));
            l.insert(
                0,
                ln(1_800_000_000 + i64::from(n), true, 100 + u64::from(n)),
            );
        });
        assert_eq!(seen, whole, "limit {limit}");
    }
}

/// Two blocks whose times are out of order (allowed by consensus): on-chain keeps its height
/// order, a Lightning item may sit slightly out of time — never lost, never twice.
#[test]
fn blocks_out_of_time_order_lose_nothing() {
    let t = 1_700_000_000;
    let o = vec![tx(11, Some(t + 100)), tx(10, Some(t + 300))]; // 10 is "later" than 11
    let l = vec![ln(t + 200, true, 1)];
    for limit in 1..=3 {
        let seen = walk(&mut o.clone(), &mut l.clone(), limit, |_, _| {});
        let mut sorted = seen.clone();
        sorted.sort();
        assert_eq!(sorted, ["l1", "o10", "o11"], "limit {limit}");
        assert_eq!(
            seen.iter()
                .filter(|n| n.starts_with('o'))
                .collect::<Vec<_>>(),
            ["o11", "o10"],
            "height order kept"
        );
    }
}
