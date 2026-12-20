//! The command line: `bradar [--data-dir <path>] [--port <n>] [--open]`, `--version`.
//!
//! Deliberately tiny and hand-written (no `clap` for these flags — YAGNI, D22). The address is
//! fixed to loopback (D14): only the *port* can be chosen, never the IP.

use std::ffi::OsString;
use std::path::PathBuf;

/// The port the dashboard listens on when `--port` isn't given.
pub const DEFAULT_PORT: u16 = 3000;

/// The version `--version` prints, from `Cargo.toml` at compile time.
pub const VERSION: &str = env!("CARGO_PKG_VERSION");

/// Printed for `--help` and for any argument we don't understand.
pub const USAGE: &str = "usage: bradar [--data-dir <path>] [--port <n>] [--open]\n\n  \
     --data-dir <path>  keep vault.age and history.db in <path> instead of the default\n                     \
     per-user data directory\n  \
     --port <n>         serve the dashboard on http://127.0.0.1:<n> (1-65535, default 3000);\n                     \
     the address is always 127.0.0.1 (this machine only)\n  \
     --open             open the dashboard in the browser once it is ready (with B-Radar\n                     \
     already running on this data folder, open that one)\n  \
     -V, --version      show the version\n  \
     -h, --help         show this help";

/// What the command line asks for.
#[derive(Debug, PartialEq)]
pub enum Cli {
    /// Run the server with these options.
    Run(Options),
    /// Print [`USAGE`] and exit successfully.
    Help,
    /// Print `bradar <version>` (see [`VERSION`]) and exit successfully.
    Version,
}

/// The server's options, defaults filled in.
#[derive(Debug, PartialEq)]
pub struct Options {
    /// The data directory override (`--data-dir`); `None` = the per-user default (D22).
    pub data_dir: Option<PathBuf>,
    /// The loopback port to listen on (`--port`, default [`DEFAULT_PORT`]); never 0.
    pub port: u16,
    /// Open the dashboard in the browser once the port is bound (`--open`); off by default.
    pub open: bool,
}

/// Parse the command-line arguments (without the program name): `--data-dir <path>`,
/// `--port <n>`, `--open`, `-h`/`--help`, `-V`/`--version`, each option at most once. Anything
/// else is an error carrying the reason; the caller prints it with [`USAGE`] and exits non-zero.
/// `OsString`, so non-UTF-8 paths work. `--help` and `--version` answer at once, before any later
/// argument is read.
pub fn parse_args<I: IntoIterator<Item = OsString>>(args: I) -> Result<Cli, String> {
    let mut data_dir = None;
    let mut port = None;
    let mut open = false;
    let mut args = args.into_iter();
    while let Some(arg) = args.next() {
        if arg == "-h" || arg == "--help" {
            return Ok(Cli::Help);
        } else if arg == "-V" || arg == "--version" {
            return Ok(Cli::Version);
        } else if arg == "--data-dir" {
            let value = args.next().filter(|v| !v.is_empty());
            let value = value.ok_or("--data-dir needs a path")?;
            if data_dir.replace(PathBuf::from(value)).is_some() {
                return Err("--data-dir given more than once".into());
            }
        } else if arg == "--port" {
            let value = parse_port(args.next())?;
            if port.replace(value).is_some() {
                return Err("--port given more than once".into());
            }
        } else if arg == "--open" {
            if open {
                return Err("--open given more than once".into());
            }
            open = true;
        } else {
            return Err(format!("unknown argument: {}", arg.to_string_lossy()));
        }
    }
    Ok(Cli::Run(Options {
        data_dir,
        port: port.unwrap_or(DEFAULT_PORT),
        open,
    }))
}

/// `--port`'s value: decimal digits only (no sign, no spaces), in `1..=65535`. Port 0 would mean
/// "any free port" — a dashboard address nobody could guess — so it is refused.
fn parse_port(value: Option<OsString>) -> Result<u16, String> {
    const BAD: &str = "--port needs a number from 1 to 65535";
    let value = value.ok_or(BAD)?;
    let text = value.to_str().ok_or(BAD)?;
    crate::util::parse_port_text(text).ok_or_else(|| BAD.into())
}

#[cfg(test)]
mod tests;
