//! Dev-only: serve the test suite's fake Core Lightning node (clnrest: TLS + POST, made-up node,
//! channels, payments, invoices and chain moves) on a loopback port, so a Core Lightning client
//! can be exercised (and screenshotted) without Tor or a node (D62).
//!
//! ```sh
//! cargo run --example fake_cln -- 39053 tmp/fake-cln.cert   # TLS port; where to write its cert
//! cargo run --example fake_cln -- 39053 tmp/fake-cln.cert tmp/answers.json
//! ```
//!
//! The optional third file maps clnrest routes to the answers given instead of the demo node's,
//! e.g. `{"/v1/getinfo": {"id": "…"}}` (made-up test data, like everything here).
//!
//! It serves the demo ledger anchored at `DEMO_NOW` (fixed payment, invoice and chain-move
//! dates, as the fake LND does), prints its own SOCKS5 stub's address (use it as `tor_proxy` to
//! reach this fake alone), the seven-method rune it accepts and writes its certificate (PEM,
//! made at start-up — no key is ever stored). To reach it together with the fake Electrum server
//! through one `tor_proxy`, send that fake `forward 3010 127.0.0.1:<this port>`. Binds 127.0.0.1
//! only; never part of the release binary.

#[allow(dead_code)]
#[path = "../src/testing/fake_cln.rs"]
mod fake_cln;
#[allow(dead_code)]
#[path = "../src/testing/fake_lnd.rs"]
mod fake_lnd;

#[tokio::main]
async fn main() {
    let mut args = std::env::args().skip(1);
    let port = match args.next().map(|p| p.parse::<u16>()) {
        None => 0,
        Some(Ok(port)) => port,
        Some(Err(e)) => {
            eprintln!("usage: fake_cln [tls-port] [cert-file] [answers.json] ({e})");
            std::process::exit(2);
        }
    };
    let cert_file = args.next();
    let answers_file = args.next();
    let fake = match fake_cln::FakeCln::start_on(fake_cln::Mode::Normal, 0, port).await {
        Ok(fake) => fake,
        Err(e) => {
            eprintln!("fake_cln: could not listen on 127.0.0.1:{port}: {e}");
            std::process::exit(1);
        }
    };
    *fake.ledger() = fake_cln::Ledger::demo_at(fake_cln::DEMO_NOW);
    if let Some(path) = &answers_file {
        let answers: serde_json::Map<String, serde_json::Value> =
            match std::fs::read_to_string(path)
                .map_err(|e| e.to_string())
                .and_then(|t| serde_json::from_str(&t).map_err(|e| e.to_string()))
            {
                Ok(answers) => answers,
                Err(e) => {
                    eprintln!("fake_cln: could not read the answers in {path}: {e}");
                    std::process::exit(1);
                }
            };
        for (route, body) in answers {
            fake.set_answer(&route, body);
        }
    }
    if let Some(path) = &cert_file
        && let Err(e) = std::fs::write(path, &fake.cert().pem)
    {
        eprintln!("fake_cln: could not write the certificate to {path}: {e}");
        std::process::exit(1);
    }
    println!(
        "fake CLN (clnrest: TLS + POST) on {}  (Ctrl-C to stop)",
        fake.server()
    );
    println!(
        "  socks proxy = {} (reaches this fake on port {})",
        fake.proxy(),
        fake_cln::CLN_PORT
    );
    println!("  rune        = {}", fake.rune());
    if let Some(path) = cert_file {
        println!("  certificate = {path}");
    }
    println!("ready");
    let _ = tokio::signal::ctrl_c().await;
}
