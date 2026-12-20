//! Start-up tests against the built binary: `--version` touches no data folder, `--open`
//! starts the system's browser opener only when asked (or opens the running instance's port
//! from the lock file), and a missing opener leaves the app running.

use std::ffi::OsString;
use std::fs;
use std::io::{BufRead, BufReader, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::mpsc::{self, Receiver};
use std::thread;
use std::time::{Duration, Instant};

/// A scratch directory under the test temp folder, removed when dropped (even on a panic).
struct Scratch(PathBuf);

impl Scratch {
    fn new(tag: &str) -> Self {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let n = NEXT.fetch_add(1, Ordering::Relaxed);
        let path =
            std::env::temp_dir().join(format!("bradar_cli_{tag}_{}_{n}", std::process::id()));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(&path).expect("create scratch dir");
        Scratch(path)
    }

    fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[test]
fn version_prints_the_crate_version_and_touches_no_data_folder() {
    let scratch = Scratch::new("version");
    let data = scratch.path().join("never-created");
    for flag in ["--version", "-V"] {
        let out = Command::new(env!("CARGO_BIN_EXE_bradar"))
            .arg("--data-dir")
            .arg(&data)
            .arg(flag)
            .output()
            .expect("run bradar");
        assert!(out.status.success(), "{flag}: {:?}", out.status);
        assert_eq!(
            String::from_utf8(out.stdout).expect("utf-8 stdout"),
            format!("bradar {}\n", env!("CARGO_PKG_VERSION")),
            "{flag}"
        );
        assert!(!data.exists(), "{flag} must not prepare the data folder");
    }
}

/// A running `bradar` child, killed and waited for on drop (even on a panic), with its two
/// output streams read on background threads so a test can wait for a line without blocking.
struct App {
    child: Child,
    stdout: Receiver<String>,
    stderr: Receiver<String>,
}

impl App {
    fn start(data_dir: &Path, port: u16, open: bool, path_env: OsString) -> Self {
        let mut command = Command::new(env!("CARGO_BIN_EXE_bradar"));
        command
            .arg("--data-dir")
            .arg(data_dir)
            .arg("--port")
            .arg(port.to_string())
            .env("PATH", path_env)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        if open {
            command.arg("--open");
        }
        let mut child = command.spawn().expect("spawn bradar");
        let stdout = lines(child.stdout.take().expect("piped stdout"));
        let stderr = lines(child.stderr.take().expect("piped stderr"));
        App {
            child,
            stdout,
            stderr,
        }
    }

    fn wait_stderr(&self, needle: &str) -> String {
        wait_for_line(&self.stderr, needle, "stderr")
    }

    fn is_running(&mut self) -> bool {
        self.child.try_wait().expect("try_wait").is_none()
    }
}

impl Drop for App {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn lines(pipe: impl std::io::Read + Send + 'static) -> Receiver<String> {
    let (tx, rx) = mpsc::channel();
    thread::spawn(move || {
        for line in BufReader::new(pipe).lines() {
            let Ok(line) = line else { break };
            if tx.send(line).is_err() {
                break;
            }
        }
    });
    rx
}

fn wait_for_line(lines: &Receiver<String>, needle: &str, stream: &str) -> String {
    let deadline = Instant::now() + Duration::from_secs(20);
    let mut seen = Vec::new();
    loop {
        let left = deadline.saturating_duration_since(Instant::now());
        match lines.recv_timeout(left) {
            Ok(line) => {
                let found = line.contains(needle);
                seen.push(line.clone());
                if found {
                    return line;
                }
            }
            Err(mpsc::RecvTimeoutError::Timeout) => {
                panic!("timed out waiting for {stream} to contain {needle:?}; saw {seen:?}");
            }
            Err(mpsc::RecvTimeoutError::Disconnected) => {
                panic!("{stream} ended before containing {needle:?}; saw {seen:?}");
            }
        }
    }
}

/// All lines on a stream once it ends, bounded by the same 20-second limit as `wait_for_line`.
fn lines_until_end(lines: &Receiver<String>) -> Vec<String> {
    let deadline = Instant::now() + Duration::from_secs(20);
    let mut seen = Vec::new();
    loop {
        let left = deadline.saturating_duration_since(Instant::now());
        match lines.recv_timeout(left) {
            Ok(line) => seen.push(line),
            Err(mpsc::RecvTimeoutError::Disconnected) => return seen,
            Err(mpsc::RecvTimeoutError::Timeout) => {
                panic!("timed out waiting for a stream to end; saw {seen:?}");
            }
        }
    }
}

/// A free loopback port for a test server, never 3000.
fn free_port() -> u16 {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind an ephemeral port");
    let port = listener.local_addr().expect("local address").port();
    assert_ne!(port, 3000);
    port
}

/// Start a `bradar` server on a free port. Another socket can take the port between `free_port`
/// closing its listener and the app binding it; when the app ends with "could not bind", try
/// again on another free port, a bounded number of times, and fail at once on any other error.
/// Returns the app, the port it bound and its `Dashboard:` line.
fn start_on_free_port(data_dir: &Path, open: bool, path_env: OsString) -> (App, u16, String) {
    const ATTEMPTS: u32 = 10;
    let mut last_stderr = Vec::new();
    for _ in 0..ATTEMPTS {
        let port = free_port();
        let app = App::start(data_dir, port, open, path_env.clone());
        let deadline = Instant::now() + Duration::from_secs(20);
        let mut stdout = Vec::new();
        let mut dashboard = None;
        loop {
            let left = deadline.saturating_duration_since(Instant::now());
            match app.stdout.recv_timeout(left) {
                Ok(line) => {
                    let found = line.contains("Dashboard: ");
                    stdout.push(line.clone());
                    if found {
                        dashboard = Some(line);
                        break;
                    }
                }
                Err(mpsc::RecvTimeoutError::Timeout) => {
                    panic!(
                        "timed out waiting for stdout to contain \"Dashboard: \"; saw {stdout:?}"
                    );
                }
                Err(mpsc::RecvTimeoutError::Disconnected) => break,
            }
        }
        if let Some(line) = dashboard {
            return (app, port, line);
        }
        // The app ended before serving; stderr says why.
        last_stderr = lines_until_end(&app.stderr);
        if !last_stderr
            .iter()
            .any(|line| line.contains("could not bind"))
        {
            panic!(
                "bradar exited before serving on port {port}: stderr {last_stderr:?}, stdout \
                 {stdout:?}"
            );
        }
    }
    panic!("no free port after {ATTEMPTS} tries; last stderr: {last_stderr:?}");
}

#[cfg(unix)]
fn fake_opener(dir: &Path) {
    fake_opener_exiting(dir, 0);
}

#[cfg(unix)]
fn fake_opener_exiting(dir: &Path, status: u8) {
    use std::os::unix::fs::PermissionsExt;
    let program = if cfg!(target_os = "macos") {
        "open"
    } else {
        "xdg-open"
    };
    let path = dir.join(program);
    let script =
        format!("#!/bin/sh\nprintf '%s' \"$1\" > \"$BRADAR_TEST_OPENED\"\nexit {status}\n");
    fs::write(&path, script).expect("write fake opener");
    fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).expect("chmod fake opener");
}

/// Wait for the fake opener's capture file; it runs after a second start has already exited.
fn wait_for_capture(path: &Path) -> String {
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        if let Ok(text) = fs::read_to_string(path)
            && !text.is_empty()
        {
            return text;
        }
        assert!(
            Instant::now() < deadline,
            "timed out waiting for {}",
            path.display()
        );
        thread::sleep(Duration::from_millis(10));
    }
}

/// Empty the lock file and write `content` through the test's own held handle.
fn rewrite_lock(lock: &mut fs::File, content: &[u8]) {
    lock.set_len(0).expect("empty lock file");
    lock.seek(SeekFrom::Start(0)).expect("seek lock file");
    lock.write_all(content).expect("write lock file");
}

/// Hold the data folder's lock as a running instance would, with `content` in the lock file.
fn hold_lock(data_dir: &Path, content: &[u8]) -> fs::File {
    fs::create_dir_all(data_dir).expect("create data dir");
    let mut lock = fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(data_dir.join(".lock"))
        .expect("open lock file");
    lock.try_lock().expect("take the lock");
    rewrite_lock(&mut lock, content);
    lock
}

#[cfg(unix)]
#[test]
fn without_a_browser_opener_the_app_keeps_running_and_prints_the_address() {
    let scratch = Scratch::new("no_opener");
    let data = scratch.path().join("data");
    let empty_bin = scratch.path().join("bin");
    fs::create_dir(&empty_bin).expect("create empty bin dir");
    let (mut app, port, dashboard) = start_on_free_port(&data, true, empty_bin.into_os_string());
    let url = format!("http://127.0.0.1:{port}");
    assert!(
        dashboard.contains(&format!("Dashboard: {url}")),
        "{dashboard}"
    );
    assert!(dashboard.contains("(Ctrl-C to stop)"), "{dashboard}");
    let error = app.wait_stderr("could not open the browser");
    assert!(error.contains(&url), "{error}");
    assert_eq!(
        fs::read_to_string(data.join(".lock")).expect("read lock file"),
        port.to_string(),
        "the running instance records its bound port in the lock file"
    );
    assert!(
        app.is_running(),
        "the server must keep running when no browser can be opened"
    );
}

#[cfg(unix)]
#[test]
fn open_while_running_opens_the_running_port_and_exits_successfully() {
    let scratch = Scratch::new("second_open");
    let data = scratch.path().join("data");
    let bin = scratch.path().join("bin");
    fs::create_dir(&bin).expect("create bin dir");
    fake_opener(&bin);
    let capture = scratch.path().join("opened");
    let _lock = hold_lock(&data, b"39123");
    let out = Command::new(env!("CARGO_BIN_EXE_bradar"))
        .arg("--data-dir")
        .arg(&data)
        .arg("--open")
        .env("PATH", &bin)
        .env("BRADAR_TEST_OPENED", &capture)
        .output()
        .expect("run bradar --open");
    assert!(
        out.status.success(),
        "status {:?}, stderr {}",
        out.status,
        String::from_utf8_lossy(&out.stderr)
    );
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(
        stdout.contains("Dashboard: http://127.0.0.1:39123"),
        "the second start prints the running instance's address: {stdout}"
    );
    assert_eq!(
        wait_for_capture(&capture),
        "http://127.0.0.1:39123",
        "the second start opens the running instance's port, not 3000 or --port"
    );
}

#[cfg(unix)]
#[test]
fn open_while_running_prints_the_address_even_when_the_opener_exits_with_an_error() {
    let scratch = Scratch::new("second_open_failing_opener");
    let data = scratch.path().join("data");
    let bin = scratch.path().join("bin");
    fs::create_dir(&bin).expect("create bin dir");
    fake_opener_exiting(&bin, 3);
    let capture = scratch.path().join("opened");
    let _lock = hold_lock(&data, b"39123");
    let out = Command::new(env!("CARGO_BIN_EXE_bradar"))
        .arg("--data-dir")
        .arg(&data)
        .arg("--open")
        .env("PATH", &bin)
        .env("BRADAR_TEST_OPENED", &capture)
        .output()
        .expect("run bradar --open");
    assert!(
        out.status.success(),
        "status {:?}, stderr {}",
        out.status,
        String::from_utf8_lossy(&out.stderr)
    );
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(
        stdout.contains("Dashboard: http://127.0.0.1:39123"),
        "the address is printed whatever the opener does: {stdout}"
    );
    assert_eq!(
        wait_for_capture(&capture),
        "http://127.0.0.1:39123",
        "the failing opener still received the running URL"
    );
}

#[cfg(unix)]
#[test]
fn open_while_running_with_an_empty_or_malformed_port_keeps_the_already_running_error() {
    let scratch = Scratch::new("second_open_bad_port");
    let data = scratch.path().join("data");
    let bin = scratch.path().join("bin");
    fs::create_dir(&bin).expect("create bin dir");
    fake_opener(&bin);
    let capture = scratch.path().join("opened");
    let mut lock = hold_lock(&data, b"");
    for (iteration, content) in [b"".as_slice(), b"not-a-port", b"0", b"65536", b"80\n"]
        .into_iter()
        .enumerate()
    {
        rewrite_lock(&mut lock, content);
        let out = Command::new(env!("CARGO_BIN_EXE_bradar"))
            .arg("--data-dir")
            .arg(&data)
            .arg("--open")
            .env("PATH", &bin)
            .env("BRADAR_TEST_OPENED", &capture)
            .output()
            .expect("run bradar --open");
        assert_eq!(
            out.status.code(),
            Some(1),
            "{content:?} iteration {iteration}"
        );
        let stdout = String::from_utf8_lossy(&out.stdout);
        assert!(
            !stdout.contains("Dashboard:"),
            "{content:?} iteration {iteration}: {stdout}"
        );
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert!(
            stderr.contains("bradar is already running with this data folder"),
            "{content:?} iteration {iteration}: {stderr}"
        );
    }
}

#[cfg(unix)]
#[test]
fn without_open_a_second_start_keeps_the_already_running_error() {
    let scratch = Scratch::new("second_no_open");
    let data = scratch.path().join("data");
    let bin = scratch.path().join("bin");
    fs::create_dir(&bin).expect("create bin dir");
    fake_opener(&bin);
    let capture = scratch.path().join("opened");
    let _lock = hold_lock(&data, b"39123");
    let out = Command::new(env!("CARGO_BIN_EXE_bradar"))
        .arg("--data-dir")
        .arg(&data)
        .env("PATH", &bin)
        .env("BRADAR_TEST_OPENED", &capture)
        .output()
        .expect("run bradar");
    assert_eq!(out.status.code(), Some(1));
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(!stdout.contains("Dashboard:"), "{stdout}");
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        stderr.contains("bradar is already running with this data folder"),
        "{stderr}"
    );
}

#[cfg(unix)]
#[test]
fn without_open_the_first_start_never_tries_a_browser() {
    use std::io::Read;
    let scratch = Scratch::new("no_open");
    let data = scratch.path().join("data");
    // No opener on PATH: an attempt would print "could not open the browser" before serving.
    let empty_bin = scratch.path().join("bin");
    fs::create_dir(&empty_bin).expect("create empty bin dir");
    let (mut app, port, _) = start_on_free_port(&data, false, empty_bin.into_os_string());
    // An answered request means start-up is past the point where --open acts.
    let mut stream = std::net::TcpStream::connect(("127.0.0.1", port)).expect("connect");
    stream
        .set_read_timeout(Some(Duration::from_secs(20)))
        .expect("set timeout");
    write!(stream, "GET / HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\n\r\n").expect("send request");
    stream.read_exact(&mut [0u8; 12]).expect("an answer");
    app.child.kill().expect("stop bradar");
    let stderr: Vec<String> = app.stderr.iter().collect();
    assert!(
        !stderr.iter().any(|line| line.contains("browser")),
        "{stderr:?}"
    );
}
