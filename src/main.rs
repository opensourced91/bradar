//! **B-Radar** — a private, watch-only Bitcoin dashboard.
//!
//! *North star: a private, self-sovereign viewer for your Bitcoin — trust your own node, leak
//! nothing.*
//!
//! This file is startup only: it reads the command line, prepares the data directory, builds
//! the router ([`server`]) and binds it to `127.0.0.1:<port>` (loopback only, D14; port 3000
//! unless `--port` says otherwise). With `--open` it opens the dashboard in the browser once
//! the port is bound, or the already-running instance on the same data folder (D22). The
//! session state and every route live in `server/`. See
//! `docs/code-map.md` for where each thing is, `docs/architecture.md` and its parts for the
//! routes and the data flow, and `docs/user-guide.md` and its parts for how to use the app.

mod browser;
mod chain;
mod cli;
mod labels;
mod lightning;
mod privacy;
mod server;
mod storage;
// Test-only: the fake Electrum server, the fake LND (D45), the fake Core Lightning (D62) and the
// multisig vectors (D35) — never compiled into the release binary.
#[cfg(test)]
mod testing;
mod util;
mod wallet;

use crate::cli::{Cli, Options};
use crate::server::blocking::MAX_HISTORY_WORK;
use crate::server::events::SSE_TIMING;
use crate::server::gate::{Loopback, cookie_name};
use crate::server::session::auto_lock_task;
use crate::server::{AppState, router, serve};
use crate::storage::paths::{DirMove, LockError, Paths};
use crate::wallet::config::Config;
use std::net::Ipv4Addr;
use std::path::PathBuf;
use std::sync::atomic::AtomicUsize;
use std::sync::{Arc, Mutex};
use std::time::Instant;
use tokio::sync::Semaphore;

/// Where the dashboard listens: loopback only (D14). Only the port is configurable (`--port`).
const BIND_IP: Ipv4Addr = Ipv4Addr::LOCALHOST;

#[tokio::main]
async fn main() {
    let Options {
        data_dir,
        port,
        open,
    } = match cli::parse_args(std::env::args_os().skip(1)) {
        Ok(Cli::Run(options)) => options,
        Ok(Cli::Help) => {
            println!("{}", cli::USAGE);
            return;
        }
        Ok(Cli::Version) => {
            println!("bradar {}", cli::VERSION);
            return;
        }
        Err(e) => {
            eprintln!("bradar: {e}\n\n{}", cli::USAGE);
            std::process::exit(2);
        }
    };
    let paths = match prepare_data_dir(data_dir) {
        Ok(p) => p,
        Err(e) => {
            eprintln!("bradar: data directory: {e}");
            std::process::exit(1);
        }
    };
    // D44: one instance per data folder — taken before the vault or the DB is touched, and
    // held (the guard is never dropped) until the process exits. With --open, a second start
    // opens the running instance's dashboard (its port is in the lock file, D22) and exits 0.
    let mut instance_lock = match storage::paths::lock_data_dir(&paths.dir) {
        Ok(lock) => lock,
        Err(LockError::Held) if open => match storage::paths::read_lock_port(&paths.dir) {
            Ok(Some(running_port)) => {
                let running = Loopback::new(running_port);
                // Print the running instance's address whatever the opener does: it may start
                // and then fail (for example `xdg-open` without a browser), and the person
                // still needs the address.
                println!("Dashboard: {}", running.url());
                if !open_dashboard(running.url()) {
                    std::process::exit(1);
                }
                return;
            }
            Ok(None) => {
                eprintln!("bradar: {} ({})", LockError::Held, paths.dir.display());
                std::process::exit(1);
            }
            Err(e) => {
                eprintln!(
                    "bradar: could not read the running instance's port: {e} ({})",
                    paths.dir.display()
                );
                std::process::exit(1);
            }
        },
        Err(e) => {
            eprintln!("bradar: {e} ({})", paths.dir.display());
            std::process::exit(1);
        }
    };
    let loopback = Arc::new(Loopback::new(port));
    let state = Arc::new(AppState {
        unlocked: Mutex::new(None),
        kdf: Arc::new(Semaphore::new(1)),
        history_work: Arc::new(Semaphore::new(MAX_HISTORY_WORK)),
        paths,
        last_activity: Mutex::new(Instant::now()),
        streams: Arc::new(AtomicUsize::new(0)),
        sse: SSE_TIMING,
        cookie_name: cookie_name(port),
        ln_accounts: Arc::new(Semaphore::new(1)),
        #[cfg(test)]
        save_pause: Mutex::new(None),
        #[cfg(test)]
        save_validation_pause: Mutex::new(None),
        #[cfg(test)]
        setup_validation_pause: Mutex::new(None),
    });
    tokio::spawn(auto_lock_task(Arc::clone(&state)));
    let app = router(state, Arc::clone(&loopback));

    // D14: loopback ONLY.
    let addr = loopback.bind_addr();
    let listener = match tokio::net::TcpListener::bind(addr).await {
        Ok(l) => l,
        Err(e) => {
            eprintln!(
                "could not bind {addr}: {e} (another B-Radar may already be using port {port} — \
                 open {} instead; if it is another program, try --port)",
                loopback.url()
            );
            std::process::exit(1);
        }
    };
    if let Err(e) = storage::paths::write_lock_port(&mut instance_lock, port) {
        eprintln!("warning: could not record the port in the lock file: {e}");
    }
    println!("Dashboard: {}  (Ctrl-C to stop)", loopback.url());
    if open {
        let _ = open_dashboard(loopback.url());
    }
    if let Err(e) = serve(listener, app).await {
        eprintln!("server error: {e}");
        std::process::exit(1);
    }
}

/// Open `url` in the browser (`--open`, D22); on failure print the address to open by hand.
/// Returns whether the opener started: the first start keeps serving either way, while a
/// second start has no other job and exits non-zero.
fn open_dashboard(url: &str) -> bool {
    match browser::open(url) {
        Ok(()) => true,
        Err(e) => {
            eprintln!("could not open the browser: {e}; open {url} yourself");
            false
        }
    }
}

/// Resolve the data directory (D22): `--data-dir` if given (made absolute), else the per-user
/// default — first moving a folder from the app's old name into place (D60). Make it owner-only
/// and print where the data lives — paths only, nothing sensitive.
fn prepare_data_dir(arg: Option<PathBuf>) -> Result<Paths, Box<dyn std::error::Error>> {
    let dir = match arg {
        Some(dir) => std::path::absolute(dir)?,
        None => {
            let base = storage::paths::default_base()?;
            match storage::paths::move_legacy_dir(&base)? {
                DirMove::None => {}
                DirMove::Moved { from } => println!(
                    "Moved the data directory: {} -> {}",
                    from.display(),
                    storage::paths::data_dir_under(&base).display()
                ),
                DirMove::BothExist { old } => eprintln!(
                    "warning: both {} and {} exist; using the new one and leaving the old one \
                     untouched",
                    old.display(),
                    storage::paths::data_dir_under(&base).display()
                ),
            }
            storage::paths::data_dir_under(&base)
        }
    };
    let tightened =
        storage::paths::ensure_private_dir(&dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    if tightened {
        eprintln!(
            "warning: {} was accessible to other users; tightened it to owner-only (0700)",
            dir.display()
        );
    }
    let paths = Paths::in_dir(dir);
    println!("Data directory: {}", paths.dir.display());
    Ok(paths)
}
