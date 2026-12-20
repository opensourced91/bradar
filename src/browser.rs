//! Opening the dashboard in the browser (`--open`, D22): the system's opener — `open` on
//! macOS, `xdg-open` on Linux — started directly with the loopback URL as its only argument,
//! never through a shell, in its own process group (a terminal Ctrl-C stops B-Radar, not the
//! browser) with stdin, stdout and stderr on `/dev/null`. The server never waits for it; a
//! background thread reaps it when it ends. An opener that cannot be started is returned as an
//! error (the first start keeps serving and prints the address); an opener that starts and then
//! exits with an error is not reported.

use std::io;
use std::process::{Child, Command, Stdio};

/// The opener program for `target_os`: macOS `open`, Linux `xdg-open`; `None` on a system this
/// app does not support (Windows is out of scope).
fn opener_program(target_os: &str) -> Option<&'static str> {
    match target_os {
        "macos" => Some("open"),
        "linux" => Some("xdg-open"),
        _ => None,
    }
}

/// The command that opens `url` on `target_os`: the opener program and `url` as its only
/// argument, never a shell; its own process group, so the child is not signalled by a terminal
/// Ctrl-C aimed at B-Radar, and `null` stdio. `None` where there is no opener for the system.
/// Pure, so tests can inspect the command without spawning anything.
pub(crate) fn opener_command(target_os: &str, url: &str) -> Option<Command> {
    let mut command = Command::new(opener_program(target_os)?);
    command.arg(url);
    command
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        command.process_group(0);
    }
    Some(command)
}

/// Open `url` in the browser on this system, without waiting for the opener: the child runs
/// in its own process group and is reaped by a background thread, so the server's path never
/// blocks on it and a finished opener leaves no zombie. Returns the OS's error when it cannot
/// be started (for example a missing opener), so the caller keeps serving and prints the
/// address.
pub(crate) fn open(url: &str) -> io::Result<()> {
    open_with(std::env::consts::OS, url)
}

/// [`open`] for an explicit system; split out so a test can cover an unsupported system
/// without spawning anything.
fn open_with(target_os: &str, url: &str) -> io::Result<()> {
    let mut command = opener_command(target_os, url).ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::Unsupported,
            format!("no browser opener on {target_os}"),
        )
    })?;
    let child = command.spawn()?;
    reap(child);
    Ok(())
}

/// Wait for the opener off the server's path. If the thread cannot start, the child still
/// runs (we never wait on the server); the OS reaps it when the process ends.
fn reap(mut child: Child) {
    let _ = std::thread::Builder::new()
        .name("browser-reaper".into())
        .spawn(move || {
            let _ = child.wait();
        });
}

#[cfg(test)]
mod tests;
