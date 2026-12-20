//! Start-up tests against the built binary: `--version` touches no data folder.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU32, Ordering};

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
