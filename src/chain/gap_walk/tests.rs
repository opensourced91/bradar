use super::*;
use std::collections::HashSet;

/// Walk fake addresses `a0, a1, …` where exactly the indices in `used` are used; returns the
/// found indices and the size of every window the probe was asked about.
fn run(used: &[u32], gap_limit: u32, batch: u32) -> Result<(Vec<u32>, Vec<usize>), String> {
    let used: HashSet<String> = used.iter().map(|i| format!("a{i}")).collect();
    let mut windows = Vec::new();
    let found = walk(
        |i| Ok(format!("a{i}")),
        |addrs: &[String]| {
            windows.push(addrs.len());
            Ok(addrs
                .iter()
                .map(|a| {
                    if used.contains(a) {
                        AddressUse::Used(a.len())
                    } else {
                        AddressUse::Unused
                    }
                })
                .collect())
        },
        gap_limit,
        batch,
    )
    .map_err(|e| e.to_string())?;
    for f in &found {
        assert_eq!(f.address, format!("a{}", f.index)); // address and payload stay paired
        assert_eq!(f.payload, f.address.len());
    }
    Ok((found.into_iter().map(|f| f.index).collect(), windows))
}

#[test]
fn empty_chain_stops_after_one_gap() {
    assert_eq!(run(&[], 20, 1).unwrap(), (vec![], vec![1; 20]));
    assert_eq!(run(&[], 20, 50).unwrap(), (vec![], vec![50])); // one window covers the gap
}

// A used address resets the gap; `gap_limit` unused in a row end the walk.
#[test]
fn walk_follows_used_addresses_and_stops_at_the_gap() {
    // 5 resets the gap; 24 is 19 unused later → found; 45 is 20 unused after 24 → not reached.
    assert_eq!(run(&[5, 24, 45], 20, 50).unwrap().0, vec![5, 24]);
    assert_eq!(run(&[0, 1, 2], 1, 2).unwrap().0, vec![0, 1, 2]);
    assert_eq!(run(&[1], 1, 10).unwrap().0, Vec::<u32>::new()); // index 0 unused ends it
}

// The gap counter carries across window boundaries: with windows of 3, the run of unused
// addresses 3..=5 spans two windows and still counts as one gap.
#[test]
fn gap_carries_over_batch_boundaries() {
    // 2 used; 3,4,5 unused (gap 3 < 4); 6 used → found; then 7..=10 unused → stop.
    assert_eq!(run(&[2, 6], 4, 3).unwrap().0, vec![2, 6]);
    // 2 used; 3..=6 unused = gap 4 → stop before 7, although 7 is in a probed window.
    assert_eq!(run(&[2, 7], 4, 3).unwrap().0, vec![2]);
}

#[test]
fn used_at_the_last_index_of_a_batch_resets_the_gap() {
    // Windows [0,5) [5,10) …: index 4 closes the first window, 9 the second.
    let (found, windows) = run(&[4, 9], 5, 5).unwrap();
    assert_eq!(found, vec![4, 9]);
    assert_eq!(windows, vec![5, 5, 5]); // 10..=14 is the closing gap
}

#[test]
fn batch_size_never_changes_the_result() {
    let used = [0, 1, 5, 24, 30, 49, 69, 70, 120];
    let one_by_one = run(&used, 20, 1).unwrap().0;
    assert_eq!(one_by_one, vec![0, 1, 5, 24, 30, 49, 69, 70]); // 120 is past a gap of 49
    for batch in [2, 3, 7, 20, 50, 100, 1000] {
        assert_eq!(
            run(&used, 20, batch).unwrap().0,
            one_by_one,
            "batch {batch}"
        );
    }
}

// Everything "used" (a hostile server or corrupt store) must not walk forever: it errors at
// the cap, having probed exactly the indices 0..MAX_ADDRESS_INDEX.
#[test]
fn walk_errors_at_the_index_cap() {
    let mut probed = 0usize;
    let err = walk(
        Ok,
        |addrs: &[u32]| {
            probed += addrs.len();
            Ok(addrs.iter().map(|_| AddressUse::Used(())).collect())
        },
        20,
        30_000, // not a divisor of the cap: the last window is shortened to end at it
    )
    .unwrap_err();
    assert!(
        err.to_string().contains(&MAX_ADDRESS_INDEX.to_string()),
        "{err}"
    );
    assert_eq!(probed, MAX_ADDRESS_INDEX as usize);
}

#[test]
fn a_probe_answering_the_wrong_count_is_an_error() {
    let err = walk(
        Ok,
        |addrs: &[u32]| {
            Ok(addrs[1..]
                .iter()
                .map(|_| AddressUse::<()>::Unused)
                .collect())
        },
        20,
        10,
    )
    .unwrap_err();
    assert!(err.to_string().contains("9 of 10"), "{err}");
}

#[test]
fn zero_gap_or_batch_is_an_error() {
    assert!(run(&[], 0, 10).is_err());
    assert!(run(&[], 20, 0).is_err());
}
