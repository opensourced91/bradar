use super::*;
use std::io::Read;
use std::net::TcpStream;

#[test]
fn parse_balance_reads_both_buckets() {
    let reply = json!({"confirmed": 12345u64, "unconfirmed":
  -678i64 });
    let bal = parse_balance(&reply).unwrap();
    assert_eq!(bal.confirmed, 12345);
    assert_eq!(bal.unconfirmed, -678);
}

#[test]
fn parse_balance_errors_on_missing_field() {
    let reply = json!({"confirmed": 12345u64});
    assert!(parse_balance(&reply).is_err());
}

#[test]
fn parse_listunspent_reads_outpoint_value_and_height() {
    let (aa, bb) = ("a".repeat(64), "b".repeat(64));
    let reply = json!([
        {"tx_hash": aa, "tx_pos": 0, "value": 5000u64, "height": 812345},
        {"tx_hash": bb, "tx_pos": 1, "value": 70u64, "height": 0}
    ]);
    assert_eq!(
        parse_listunspent(reply).unwrap(),
        vec![
            Unspent {
                txid: aa,
                vout: 0,
                value: 5000,
                height: 812345
            },
            Unspent {
                txid: bb,
                vout: 1,
                value: 70,
                height: 0
            }
        ]
    );
    assert!(parse_listunspent(json!([])).unwrap().is_empty());
}

// Server-supplied numbers: no wrap, no panic — an error.
#[test]
fn parse_listunspent_rejects_malformed_entries() {
    let ok = |extra: Value| {
        let mut item = json!({"tx_hash": "c".repeat(64), "tx_pos": 0, "value": 5, "height": 1});
        for (k, v) in extra.as_object().unwrap() {
            item[k] = v.clone();
        }
        json!([item])
    };
    assert!(parse_listunspent(ok(json!({}))).is_ok()); // the base item is valid
    for bad in [
        json!({"value": 1}),                                            // not an array
        json!([{"tx_pos": 0, "value": 5, "height": 1}]),                // no tx_hash
        ok(json!({"tx_hash": "<b>x</b>"})),                             // not a txid
        ok(json!({"tx_hash": "C".repeat(64)})),                         // not canonical (uppercase)
        ok(json!({"tx_pos": -1})),                                      // negative index
        ok(json!({"tx_pos": 4294967296u64})),                           // index past u32
        json!([{"tx_hash": "c".repeat(64), "tx_pos": 0, "height": 1}]), // no value
        ok(json!({"value": -5})),                                       // negative value
        ok(json!({"height": -1})),                                      // negative height
        ok(json!({"height": 4294967296u64})),                           // height past u32
    ] {
        let text = bad.to_string();
        assert!(parse_listunspent(bad).is_err(), "{text}");
    }
}

// One window of the network gap walk is exactly one pipelined chunk (one round-trip).
#[test]
fn walk_window_is_one_batch_chunk() {
    assert_eq!(usize::try_from(WALK_WINDOW).unwrap(), BATCH_CHUNK);
}

#[test]
fn remote_error_text_is_capped_on_a_utf8_boundary() {
    let raw = format!("{}étail", "a".repeat(MAX_REMOTE_ERROR_BYTES - 1));
    let text = truncate_remote_error(&raw);
    assert!(text.ends_with('…'), "{text}");
    assert_eq!(text.len(), MAX_REMOTE_ERROR_BYTES + 2); // the cut backed over `é`, then added `…`

    let Line::Reply { result, .. } = classify(json!({
        "id": 1,
        "error": {"code": 1, "message": "x".repeat(MAX_REMOTE_ERROR_BYTES * 2)}
    })) else {
        panic!("an error reply must remain an error reply");
    };
    let text = result.err().unwrap();
    assert!(text.len() <= MAX_REMOTE_ERROR_BYTES + '…'.len_utf8());
}

// The capped read must refuse an over-limit line instead of hanging/OOMing. We test
// the helper directly against in-memory readers with a tiny cap (no need to allocate 16 MiB).
#[test]
fn read_capped_line_errors_on_oversize_line() {
    use std::io::Cursor;
    // 100 bytes, no newline, cap at 16 → over-limit: must be Err, not a hang or panic.
    let mut reader = Cursor::new("x".repeat(100).into_bytes());
    let mut buf = String::new();
    assert!(read_capped_line(&mut reader, &mut buf, 16).is_err());
}

#[test]
fn read_capped_line_reads_a_normal_line() {
    use std::io::Cursor;
    let mut reader = Cursor::new(b"hello\nworld\n".to_vec());
    let mut buf = String::new();
    assert!(read_capped_line(&mut reader, &mut buf, 1024).unwrap());
    assert_eq!(buf, "hello\n"); // one line only, cap not hit
}

// ---- Hostile-server limits, against a fake Electrum server on loopback ----

// Protocol 1.6 (ElectrumX 1.19 and later): `identify` sends `server.version` — before anything
// else, not pipelined — with an empty client name and protocol 1.4. The server's version text
// is not checked.
#[test]
fn identify_sends_server_version_before_anything_else() {
    use crate::testing::fake_electrum::FAKE_ONION;
    use std::sync::{Arc, Mutex};

    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    let seen: Arc<Mutex<Vec<Value>>> = Arc::new(Mutex::new(Vec::new()));
    let log = Arc::clone(&seen);
    let server = std::thread::spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();
        stream
            .set_read_timeout(Some(Duration::from_secs(2)))
            .unwrap();
        // The SOCKS5 proxy side: no-auth, then CONNECT by domain name.
        let mut greeting = [0u8; 3];
        stream.read_exact(&mut greeting).unwrap();
        assert_eq!(greeting, [5, 1, 0]);
        stream.write_all(&[5, 0]).unwrap();
        let mut head = [0u8; 5];
        stream.read_exact(&mut head).unwrap();
        assert_eq!(&head[..4], &[5, 1, 0, 3]);
        let mut rest = vec![0u8; usize::from(head[4]) + 2];
        stream.read_exact(&mut rest).unwrap();
        stream.write_all(&[5, 0, 0, 1, 127, 0, 0, 1, 0, 0]).unwrap();

        let mut writer = stream.try_clone().unwrap();
        let mut reader = BufReader::new(stream);
        for _ in 0..2 {
            let mut line = String::new();
            reader.read_line(&mut line).unwrap();
            let req: Value = serde_json::from_str(&line).unwrap();
            if log.lock().unwrap().is_empty() {
                // Nothing may be pipelined behind the identification.
                assert!(reader.buffer().is_empty(), "a request was pipelined");
                let socket = reader.get_ref();
                socket.set_nonblocking(true).unwrap();
                let queued = matches!(socket.peek(&mut [0u8; 1]), Ok(n) if n > 0);
                socket.set_nonblocking(false).unwrap();
                assert!(!queued, "a request was pipelined");
            }
            let id = req["id"].clone();
            let result = if req["method"] == "server.version" {
                // An unfamiliar version text must still be accepted.
                json!(["Other Electrum 9.9", "1.4"])
            } else {
                Value::Null
            };
            log.lock().unwrap().push(req);
            let reply = json!({ "jsonrpc": "2.0", "id": id, "result": result });
            writer.write_all(format!("{reply}\n").as_bytes()).unwrap();
        }
    });

    let mut client = ElectrumClient::connect(&addr.to_string(), FAKE_ONION, 50001).unwrap();
    client.identify().unwrap();
    client.ping().unwrap();
    let seen = seen.lock().unwrap().clone();
    assert_eq!(seen[0]["method"], "server.version", "{seen:?}");
    assert_eq!(seen[0]["params"], json!(["", "1.4"]), "{seen:?}");
    assert_eq!(seen[1]["method"], "server.ping", "{seen:?}");
    server.join().unwrap();
}

/// Spawn a one-connection fake server running `serve`, and a client connected to it whose
/// per-call deadline is `deadline`.
fn fake_server(
    deadline: Duration,
    serve: impl FnOnce(TcpStream) + Send + 'static,
) -> ElectrumClient {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    std::thread::spawn(move || serve(listener.accept().unwrap().0));
    let stream = DeadlineStream::new(
        TcpStream::connect(addr).unwrap(),
        Instant::now(),
        READ_TIMEOUT,
        WRITE_TIMEOUT,
        "electrum",
    );
    ElectrumClient::from_stream(stream, deadline)
}

/// Read `n` request lines from the client and return their ids.
fn read_ids(reader: &mut BufReader<TcpStream>, n: usize) -> Vec<u64> {
    (0..n)
        .map(|_| {
            let mut line = String::new();
            reader.read_line(&mut line).unwrap();
            serde_json::from_str::<Value>(&line).unwrap()["id"]
                .as_u64()
                .unwrap()
        })
        .collect()
}

#[test]
fn trickled_reply_hits_the_overall_deadline() {
    let mut client = fake_server(Duration::from_millis(300), |s| {
        let mut w = s.try_clone().unwrap();
        read_ids(&mut BufReader::new(s), 1);
        // One byte every 50 ms: each read is "fast", but the reply never completes in time.
        for b in br#"{"id":0,"result":"#.iter().cycle().take(200) {
            if w.write_all(&[*b]).is_err() {
                return;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
    });
    let started = Instant::now();
    let err = client.call("server.ping", json!([])).unwrap_err();
    assert!(err.to_string().contains("deadline"), "{err}");
    assert!(started.elapsed() < Duration::from_secs(3)); // bounded by the deadline, not 200×50 ms
}

#[test]
fn too_many_unrelated_lines_is_an_error() {
    let mut client = fake_server(Duration::from_secs(10), |s| {
        let mut w = s.try_clone().unwrap();
        read_ids(&mut BufReader::new(s), 1);
        let noise = "{\"method\":\"blockchain.headers.subscribe\",\"params\":[]}\n";
        let _ = w.write_all(noise.repeat(MAX_SKIPPED_LINES as usize + 1).as_bytes());
        let _ = w.write_all(b"{\"id\":0,\"result\":1}\n");
    });
    let err = client.call("server.ping", json!([])).unwrap_err();
    assert!(err.to_string().contains("unrelated"), "{err}");
}

// The pill's "last contact" (D30): unknown before the node said anything, now after.
#[test]
fn last_contact_is_set_by_each_message_from_the_node() {
    let mut client = fake_server(Duration::from_secs(10), |s| {
        let mut w = s.try_clone().unwrap();
        read_ids(&mut BufReader::new(s), 1);
        let _ = w.write_all(b"{\"id\":0,\"result\":7}\n");
    });
    assert_eq!(client.last_contact(), None);
    let before = unix_now();
    client.call("server.ping", json!([])).unwrap();
    let seen = client.last_contact().unwrap();
    assert!(seen >= before && seen <= unix_now(), "{seen}");
}

#[test]
fn a_few_unrelated_lines_are_skipped() {
    let mut client = fake_server(Duration::from_secs(10), |s| {
        let mut w = s.try_clone().unwrap();
        read_ids(&mut BufReader::new(s), 1);
        let _ = w.write_all(b"{\"method\":\"x\"}\n{\"id\":0,\"result\":7}\n");
    });
    assert_eq!(client.call("server.ping", json!([])).unwrap(), json!(7));
}

#[test]
fn large_batch_is_chunked_and_keeps_request_order() {
    let total = 2 * BATCH_CHUNK + 50;
    let mut client = fake_server(Duration::from_secs(10), move |s| {
        let mut w = s.try_clone().unwrap();
        let mut r = BufReader::new(s);
        let mut left = total;
        while left > 0 {
            // The client must stop after one chunk and wait for answers: reading a full chunk
            // then replying in REVERSE order only works if it doesn't send more first.
            let n = left.min(BATCH_CHUNK);
            let ids = read_ids(&mut r, n);
            for id in ids.iter().rev() {
                let _ = w.write_all(format!("{{\"id\":{id},\"result\":{id}}}\n").as_bytes());
            }
            left -= n;
        }
    });
    let reqs: Vec<(&str, Value)> = (0..total).map(|_| ("server.ping", json!([]))).collect();
    let out = client.call_batch(&reqs, &mut ReplyBudget::batch()).unwrap();
    let expected: Vec<Value> = (0..total as u64).map(|i| json!(i)).collect();
    assert_eq!(out, expected);
}

#[test]
fn byte_budget_fires_before_json_allocation() {
    let mut client = fake_server(Duration::from_secs(10), |s| {
        let mut w = s.try_clone().unwrap();
        read_ids(&mut BufReader::new(s), 1);
        // Deliberately malformed after an oversized string: a byte-budget error proves the
        // charge ran before serde_json allocated and parsed the result Value.
        let line = format!(
            "{{\"id\":0,\"result\":\"{}\" trailing}}\n",
            "x".repeat(8192)
        );
        let _ = w.write_all(line.as_bytes());
    });
    let reqs = [("server.ping", json!([]))];
    let err = client
        .call_batch(&reqs, &mut ReplyBudget::new("batch test", 64, 10))
        .unwrap_err();
    assert!(err.to_string().contains("byte budget"), "{err}");
}

#[test]
fn item_budget_counts_array_entries_before_the_next_reply_is_retained() {
    let mut client = fake_server(Duration::from_secs(10), |s| {
        let mut w = s.try_clone().unwrap();
        read_ids(&mut BufReader::new(s), 2);
        let _ = w.write_all(b"{\"id\":0,\"result\":[1,2,3]}\n");
        let _ = w.write_all(b"{\"id\":1,\"result\":[4]}\n");
    });
    let reqs = [("server.ping", json!([])), ("server.ping", json!([]))];
    let mut budget = ReplyBudget::new("batch test", 1024 * 1024, 3);
    let err = client.call_batch(&reqs, &mut budget).unwrap_err();
    assert!(err.to_string().contains("item budget"), "{err}");
    assert_eq!(budget.items, 3, "the second array was not retained");
}

#[test]
fn read_capped_line_reports_clean_eof() {
    use std::io::Cursor;
    let mut reader = Cursor::new(Vec::new());
    let mut buf = String::new();
    assert!(!read_capped_line(&mut reader, &mut buf, 1024).unwrap()); // false = connection closed
}

// ---- status hashes and notification routing (D24c, D27) ----

// Hand-computed with an independent tool (`printf '…' | shasum -a 256`), not with this code:
// the protocol string for a confirmed tx at 100, a mempool tx with confirmed inputs (0) and
// one spending an unconfirmed output (-1), in that (protocol) order.
#[test]
fn status_matches_a_hand_computed_vector() {
    let (a, b, c) = ("a".repeat(64), "b".repeat(64), "c".repeat(64));
    // sha256("aaa…a:100:bbb…b:0:ccc…c:-1:")
    assert_eq!(
        status_of(&[(a.clone(), 100), (b, 0), (c, -1)]).as_deref(),
        Some("2c875d2a8a63358fa24ce061467cc076ae6a33248a395c5854113b68ac5ae3c5")
    );
    // sha256("aaa…a:100:")
    assert_eq!(
        status_of(&[(a, 100)]).as_deref(),
        Some("5ff47635caf08b69b6788522ae9c7b6166d3fc1cdae36ebb3cbcd243d4c50185")
    );
    assert_eq!(status_of(&[]), None); // no history → the node's null
}

// The order is part of the status: the same items listed differently hash differently.
#[test]
fn status_depends_on_the_order() {
    let (a, b) = ("a".repeat(64), "b".repeat(64));
    assert_ne!(
        status_of(&[(a.clone(), 1), (b.clone(), 2)]),
        status_of(&[(b, 2), (a, 1)])
    );
}

#[test]
fn classify_tells_replies_notifications_and_noise_apart() {
    let sh = "d".repeat(64);
    let st = "e".repeat(64);
    assert_eq!(
        classify(json!({"id": 3, "result": 7})),
        Line::Reply {
            id: 3,
            result: Ok(json!(7))
        }
    );
    assert!(matches!(
        classify(json!({"id": 3, "error": {"message": "no"}})),
        Line::Reply {
            id: 3,
            result: Err(_)
        }
    ));
    assert_eq!(
        classify(
            json!({"method": "blockchain.headers.subscribe", "params": [{"height": 9, "hex": "00"}]})
        ),
        Line::Notice(Notification::Header { height: 9 })
    );
    assert_eq!(
        classify(json!({"method": "blockchain.scripthash.subscribe", "params": [sh, st]})),
        Line::Notice(Notification::ScriptHash {
            scripthash: sh.clone(),
            status: Some(st.clone())
        })
    );
    assert_eq!(
        classify(json!({"method": "blockchain.scripthash.subscribe", "params": [sh, null]})),
        Line::Notice(Notification::ScriptHash {
            scripthash: sh.clone(),
            status: None
        })
    );
    for noise in [
        json!({"method": "x"}),
        json!({"method": "blockchain.headers.subscribe", "params": []}),
        json!({"method": "blockchain.headers.subscribe", "params": [{"height": -1}]}),
        json!({"method": "blockchain.scripthash.subscribe", "params": ["<b>", st]}),
        json!({"method": "blockchain.scripthash.subscribe", "params": [sh, "XYZ"]}),
        json!({"method": "blockchain.scripthash.subscribe", "params": [sh]}),
        json!("just a string"),
    ] {
        let text = noise.to_string();
        assert_eq!(classify(noise), Line::Unrelated, "{text}");
    }
}

/// One notification line for `n`.
fn notice(n: usize) -> String {
    format!(
        "{{\"jsonrpc\":\"2.0\",\"method\":\"blockchain.scripthash.subscribe\",\"params\":[\"{}\",\"{n:064x}\"]}}\n",
        "a".repeat(64)
    )
}

// Notifications interleaved with a batch's (out-of-order) replies: the batch still returns
// its results in request order, and every notification is queued, in arrival order.
#[test]
fn notifications_interleaved_with_batch_replies_are_queued() {
    let mut client = fake_server(Duration::from_secs(10), |s| {
        let mut w = s.try_clone().unwrap();
        let ids = read_ids(&mut BufReader::new(s), 2);
        let mut out = notice(1);
        out.push_str(&format!("{{\"id\":{},\"result\":\"second\"}}\n", ids[1]));
        out.push_str("{\"method\":\"blockchain.headers.subscribe\",\"params\":[{\"height\":5,\"hex\":\"00\"}]}\n");
        out.push_str(&format!("{{\"id\":{},\"result\":\"first\"}}\n", ids[0]));
        let _ = w.write_all(out.as_bytes());
    });
    let reqs = [("server.ping", json!([])), ("server.ping", json!([]))];
    assert_eq!(
        client.call_batch(&reqs, &mut ReplyBudget::batch()).unwrap(),
        vec![json!("first"), json!("second")]
    );
    let first = client.wait_notification(Duration::ZERO).unwrap();
    assert!(
        matches!(first, Some(Notification::ScriptHash { .. })),
        "{first:?}"
    );
    assert_eq!(
        client.wait_notification(Duration::ZERO).unwrap(),
        Some(Notification::Header { height: 5 })
    );
    assert!(!client.take_overflow());
}

// More notifications than the queue holds: the queue stays bounded and the overflow flag
// is raised (once), so the engine knows to re-check everything.
#[test]
fn a_full_queue_raises_the_overflow_flag() {
    let mut client = fake_server(Duration::from_secs(10), |s| {
        let mut w = s.try_clone().unwrap();
        read_ids(&mut BufReader::new(s), 1);
        let flood: String = (0..5).map(notice).collect();
        let _ = w.write_all(format!("{flood}{{\"id\":0,\"result\":1}}\n").as_bytes());
    })
    .with_queue_cap(2);
    assert_eq!(client.call("server.ping", json!([])).unwrap(), json!(1));
    assert_eq!(client.queue.len(), 2);
    assert!(client.take_overflow());
    assert!(!client.take_overflow()); // taking clears it
}

// A flood of notifications never trips the skip cap: they aren't "unrelated" any more.
#[test]
fn notifications_do_not_count_toward_the_skip_cap() {
    let mut client = fake_server(Duration::from_secs(10), |s| {
        let mut w = s.try_clone().unwrap();
        read_ids(&mut BufReader::new(s), 1);
        let flood: String = (0..MAX_SKIPPED_LINES as usize + 10).map(notice).collect();
        let _ = w.write_all(format!("{flood}{{\"id\":0,\"result\":1}}\n").as_bytes());
    })
    .with_queue_cap(3);
    assert_eq!(client.call("server.ping", json!([])).unwrap(), json!(1));
    assert!(client.take_overflow());
}

// The idle wait: `None` after its own short timeout (not the 10 s call deadline), then the
// notification once it arrives — even one split across two TCP writes with a pause between.
#[test]
fn wait_notification_times_out_then_delivers() {
    let mut client = fake_server(Duration::from_secs(10), |s| {
        let mut w = s;
        std::thread::sleep(Duration::from_millis(400));
        let line = notice(7);
        let (head, tail) = line.split_at(20);
        let _ = w.write_all(head.as_bytes());
        std::thread::sleep(Duration::from_millis(150)); // longer than the idle timeout
        let _ = w.write_all(tail.as_bytes());
        std::thread::sleep(Duration::from_millis(300));
    });
    let started = Instant::now();
    assert_eq!(
        client
            .wait_notification(Duration::from_millis(100))
            .unwrap(),
        None
    );
    assert!(started.elapsed() < Duration::from_secs(2));
    let mut got = None;
    for _ in 0..20 {
        if let Some(n) = client
            .wait_notification(Duration::from_millis(100))
            .unwrap()
        {
            got = Some(n);
            break;
        }
    }
    assert!(
        matches!(got, Some(Notification::ScriptHash { .. })),
        "{got:?}"
    );
    // The peer hangs up: an error, not an endless stream of `None`.
    std::thread::sleep(Duration::from_millis(400));
    assert!(
        client
            .wait_notification(Duration::from_millis(100))
            .is_err()
    );
}

#[test]
fn parse_history_rejects_malformed_items() {
    let ok = json!([{"tx_hash": "a".repeat(64), "height": -1}]);
    assert_eq!(parse_history(ok).unwrap(), vec![("a".repeat(64), -1)]);
    for bad in [
        json!([{"tx_hash": "A".repeat(64), "height": 1}]),
        json!([{"tx_hash": "a".repeat(64), "height": -2}]),
        json!([{"tx_hash": "a".repeat(64)}]),
        json!({}),
    ] {
        let text = bad.to_string();
        assert!(parse_history(bad).is_err(), "{text}");
    }
}

#[test]
fn history_entry_not_an_object_is_an_error_not_a_panic() {
    let err = parse_history(json!([1])).unwrap_err();
    assert_eq!(err.to_string(), "history: no tx_hash");
}

#[test]
fn listunspent_entry_not_an_object_is_an_error_not_a_panic() {
    let err = parse_listunspent(json!(["x"])).unwrap_err();
    assert_eq!(err.to_string(), "utxo: no tx_hash");
}

#[test]
fn item_ceilings_are_derived_from_the_smallest_history_entry() {
    const MIN_HISTORY_ENTRY_BYTES: usize = 90;
    for (operation, bytes, items) in [
        ("batch", BATCH_REPLY_BYTES, BATCH_REPLY_ITEMS),
        ("catch-up", CATCH_UP_REPLY_BYTES, CATCH_UP_REPLY_ITEMS),
        ("pending", PENDING_REPLY_BYTES, PENDING_REPLY_ITEMS),
    ] {
        assert!(
            items >= bytes.div_ceil(MIN_HISTORY_ENTRY_BYTES),
            "{operation}: {items} items can fire before {bytes} bytes of smallest honest entries"
        );
    }
}

#[test]
fn honest_round_shape_hits_bytes_before_items() {
    // The review's honest round, divided by 1,000: every new received tx contributes one
    // history entry, one transaction and one foreign parent; one block time is shared.
    let scale = 1_000;
    let new_txs = 90_000 / scale;
    let round_items = 3 * new_txs + 1;
    let mut budget = ReplyBudget::new(
        "scaled catch-up test",
        CATCH_UP_REPLY_BYTES / scale,
        CATCH_UP_REPLY_ITEMS / scale,
    );
    budget
        .charge_items(round_items)
        .expect("an honest round admitted by MAX_NEW_TXS must fit the item budget");
    budget.charge_bytes(budget.max_bytes).unwrap();
    let err = budget.charge_bytes(1).unwrap_err();
    assert!(err.to_string().contains("byte budget"), "{err}");
}
