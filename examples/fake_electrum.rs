//! Dev-only: serve the test suite's fake Electrum server (+ its SOCKS5 proxy) on a loopback port,
//! so the REAL binary can be exercised end to end without Tor or a node.
//!
//! ```sh
//! cargo run --example fake_electrum -- 39050     # port optional; 0 or none = any free port
//! ```
//!
//! Then run the app from a scratch folder with a scratch data dir and a non-default port, and in
//! setup use `tor_proxy = 127.0.0.1:<that port>`, the printed v3 `….onion` name (the app accepts
//! only v3 onions, D29; the fake answers to any name), any port, and the printed descriptors. Everything served is public test data (the BIP84 test-vector xpub); the listener
//! binds 127.0.0.1 only. An example is never part of the release binary (`cargo build --release`
//! builds `src/main.rs` only), and the fake module itself is `cfg(test)` there.
//!
//! **Driving the chain (stdin, one command per line)** — every change is pushed to subscribed
//! clients, so the app's live engine (D27) can be watched reacting:
//!
//! | command | effect |
//! |---|---|
//! | `pay <address> <sats>` | a new **mempool** tx paying `<address>` |
//! | `spend <address>` | a new **mempool** tx spending the first unspent coin at `<address>` (to a foreign payee) |
//! | `tx <inputs> <outputs>` | a new **mempool** tx from parts, both comma-separated: an input is an `<address>` (its first coin this tx doesn't spend yet) or `ext:<sats>` (a fresh coin of someone else); an output is `<address>:<sats>` or `ext:<sats>` (a new foreign payee). The rest is the fee |
//! | `replace <txid>` | replace-by-fee: the mempool tx `<txid>` is replaced by one paying a higher fee (a new txid; the old one and its descendants leave the mempool) |
//! | `block` | mine a block: the tip +1, every mempool tx confirms in it |
//! | `reorg` | the last block is replaced one height higher: its txs move (heights change) |
//! | `orphan` | the last block's txs (and their descendants) vanish |
//! | `drop` | cut every client connection |
//! | `clients` | print how many clients are connected |
//! | `tip` | print the tip height |
//! | `address <chain> <index>` | print the segwit demo wallet's address (0 = receive, 1 = change) |
//! | `count <method>` | print how many `<method>` requests were answered (e.g. `blockchain.scripthash.get_history`) |
//! | `forward <port> <host:port>` | pipe every SOCKS connect to `<port>` to a local server instead — e.g. `forward 8080 127.0.0.1:<port>` of `examples/fake_lnd.rs`, so the app reaches a fake Lightning node through the same `tor_proxy` |

// The fake and the derivation helpers it needs, compiled straight from `src/` (the crate is a
// binary, so there is no library to import them from). Items only the tests use are unused here.
// `derivation` sits in a `wallet` module whose directory is `src/wallet`, so it has the path it
// has in the app (`crate::wallet::derivation`) and its `mod tests;` is its own `derivation/tests.rs`.
#[path = "../src/wallet"]
mod wallet {
    #[allow(dead_code)]
    pub mod derivation;
}
#[allow(dead_code)]
#[path = "../src/testing/fake_electrum.rs"]
mod fake_electrum;

fn main() {
    let port = match std::env::args().nth(1).map(|p| p.parse::<u16>()) {
        None => 0,
        Some(Ok(port)) => port,
        Some(Err(e)) => {
            eprintln!("usage: fake_electrum [port] ({e})");
            std::process::exit(2);
        }
    };
    let fake = match fake_electrum::FakeElectrum::start_on(fake_electrum::demo_chain(), port) {
        Ok(fake) => fake,
        Err(e) => {
            eprintln!("fake_electrum: could not listen on 127.0.0.1:{port}: {e}");
            std::process::exit(1);
        }
    };
    println!(
        "fake Electrum + SOCKS5 proxy on {}  (Ctrl-C to stop)",
        fake.proxy()
    );
    println!("  tor_proxy      = {}", fake.proxy());
    println!(
        "  electrum_onion = {} (any v3 name works); any port, e.g. 50001",
        fake_electrum::FAKE_ONION
    );
    println!("  wallet 1       = {}", fake_electrum::segwit_descriptor());
    println!("  wallet 2       = {}", fake_electrum::taproot_descriptor());
    println!(
        "commands: pay <address> <sats> | spend <address> | tx <inputs> <outputs> | \
         replace <txid> | block | reorg | orphan | drop | clients | tip | \
         address <chain> <index> | count <method> | forward <port> <host:port>"
    );
    for line in std::io::stdin().lines() {
        let Ok(line) = line else { break };
        match run(&fake, &line) {
            Ok(Some(reply)) => println!("{reply}"),
            Ok(None) => {}
            Err(e) => println!("error: {e}"),
        }
    }
    loop {
        std::thread::park(); // stdin closed: serve until killed (the listener has its own thread)
    }
}

/// Run one stdin command against the fake; the line to print, if any.
fn run(
    fake: &fake_electrum::FakeElectrum,
    line: &str,
) -> Result<Option<String>, Box<dyn std::error::Error>> {
    let words: Vec<&str> = line.split_whitespace().collect();
    Ok(Some(match words.as_slice() {
        [] => return Ok(None),
        ["pay", address, sats] => {
            let to = address
                .parse::<bitcoin::Address<_>>()?
                .require_network(bitcoin::Network::Bitcoin)?;
            format!("paid (mempool): {}", fake.pay(&to, sats.parse()?))
        }
        ["spend", address] => {
            let from = address
                .parse::<bitcoin::Address<_>>()?
                .require_network(bitcoin::Network::Bitcoin)?;
            match fake.spend_coin(&from) {
                Some(txid) => format!("spent (mempool): {txid}"),
                None => "no unspent coin at that address".into(),
            }
        }
        ["tx", inputs, outputs] => {
            let parse_address =
                |text: &str| -> Result<bitcoin::Address, Box<dyn std::error::Error>> {
                    Ok(text
                        .parse::<bitcoin::Address<_>>()?
                        .require_network(bitcoin::Network::Bitcoin)?)
                };
            let mut sources = Vec::new();
            for token in inputs.split(',') {
                sources.push(match token.strip_prefix("ext:") {
                    Some(sats) => fake_electrum::Source::Foreign(sats.parse()?),
                    None => fake_electrum::Source::Coin(parse_address(token)?),
                });
            }
            let mut payees = Vec::new();
            for token in outputs.split(',') {
                let (to, sats) = token
                    .rsplit_once(':')
                    .ok_or("an output is <address>:<sats> or ext:<sats>")?;
                let payee = if to == "ext" {
                    fake_electrum::Payee::Foreign
                } else {
                    fake_electrum::Payee::To(parse_address(to)?)
                };
                payees.push((payee, sats.parse()?));
            }
            match fake.send_from(&sources, &payees) {
                Some(txid) => format!("sent (mempool): {txid}"),
                None => "a coin is missing, or the outputs exceed the inputs".into(),
            }
        }
        ["replace", txid] => match fake.replace(txid.parse()?) {
            Some(new) => format!("replaced (mempool): {txid} → {new}"),
            None => "no such mempool tx (or it can't pay a higher fee)".into(),
        },
        ["block"] => format!("mined: tip {}", fake.mine()),
        ["reorg"] => format!(
            "reorg: {} tx(s) moved; tip {}",
            fake.reorg_last_block(),
            fake.tip()
        ),
        ["orphan"] => format!("orphaned: {} tx(s) gone", fake.orphan_last_block()),
        ["drop"] => {
            fake.drop_clients();
            "dropped every client".into()
        }
        ["clients"] => format!("clients: {}", fake.clients()),
        ["tip"] => format!("tip: {}", fake.tip()),
        ["address", chain, index] => {
            let descriptor = fake_electrum::segwit_descriptor();
            let address = fake_electrum::address(&descriptor, chain.parse()?, index.parse()?);
            format!("address {chain}/{index}: {address}")
        }
        ["count", method] => format!("count {method}: {}", fake.requests_of(method)),
        ["forward", port, to] => {
            let to: std::net::SocketAddr = to.parse()?;
            if !to.ip().is_loopback() {
                return Err("forward only to this machine (127.0.0.1)".into());
            }
            fake.forward(port.parse()?, to);
            format!("forwarding port {port} to {to}")
        }
        _ => return Err(format!("unknown command: {line}").into()),
    }))
}
