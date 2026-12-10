//! Support for the opt-in `measure_large` example: DB-lock instrumentation, nearest-rank
//! percentiles, sampled process RSS and scratch directories. Nothing here is linked into the app.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::{Mutex, MutexGuard};
use std::time::{Duration, Instant};

/// Aggregate wait and hold times for every guard of a `Mutex<rusqlite::Connection>`.
///
/// Durations are kept as integer microseconds so a 95,000-transaction catch-up cannot grow an
/// unbounded vector of samples. The total, maximum and number of critical sections are exact;
/// `util::locked` in the example is the only instrumentation point.
#[derive(Clone, Copy, Debug, Default)]
pub struct DbMetrics {
    pub sections: u64,
    pub wait_total: Duration,
    pub wait_max: Duration,
    pub hold_total: Duration,
    pub hold_max: Duration,
}

static DB_METRICS: Mutex<DbMetrics> = Mutex::new(DbMetrics {
    sections: 0,
    wait_total: Duration::ZERO,
    wait_max: Duration::ZERO,
    hold_total: Duration::ZERO,
    hold_max: Duration::ZERO,
});

fn metrics() -> MutexGuard<'static, DbMetrics> {
    DB_METRICS.lock().unwrap_or_else(|e| e.into_inner())
}

/// Forget earlier DB measurements. Call only between workloads, never while one is running.
pub fn reset_db_metrics() {
    *metrics() = DbMetrics::default();
}

/// A consistent copy of the aggregate counters.
pub fn db_metrics() -> DbMetrics {
    *metrics()
}

fn is_connection<T>() -> bool {
    std::any::type_name::<T>() == std::any::type_name::<rusqlite::Connection>()
}

/// A poison-tolerant mutex guard with RAII hold timing for DB connections.
///
/// The example's `util::locked` returns this instead of a bare `MutexGuard`. Dereferencing has the
/// same meaning as in the app's `util::locked`; non-DB locks have no timing or global-counter work.
pub struct MeasuredGuard<'a, T> {
    guard: Option<MutexGuard<'a, T>>,
    acquired: Option<Instant>,
}

impl<T> MeasuredGuard<'_, T> {
    /// Lock `mutex`, recording the wait and, on drop, the hold only when `T` is a DB connection.
    pub fn lock(mutex: &Mutex<T>) -> MeasuredGuard<'_, T> {
        if !is_connection::<T>() {
            return MeasuredGuard {
                guard: Some(mutex.lock().unwrap_or_else(|e| e.into_inner())),
                acquired: None,
            };
        }
        let started = Instant::now();
        let guard = mutex.lock().unwrap_or_else(|e| e.into_inner());
        let wait = started.elapsed();
        let acquired = Instant::now();
        {
            let mut all = metrics();
            all.sections += 1;
            all.wait_total += wait;
            all.wait_max = all.wait_max.max(wait);
        }
        MeasuredGuard {
            guard: Some(guard),
            acquired: Some(acquired),
        }
    }
}

impl<T> std::ops::Deref for MeasuredGuard<'_, T> {
    type Target = T;

    fn deref(&self) -> &T {
        // `guard` is present until Drop, and Deref cannot be called after Drop.
        self.guard.as_deref().expect("live measured guard")
    }
}

impl<T> std::ops::DerefMut for MeasuredGuard<'_, T> {
    fn deref_mut(&mut self) -> &mut T {
        // `guard` is present until Drop, and DerefMut cannot be called after Drop.
        self.guard.as_deref_mut().expect("live measured guard")
    }
}

impl<T> Drop for MeasuredGuard<'_, T> {
    fn drop(&mut self) {
        let Some(acquired) = self.acquired else {
            return;
        };
        // Release SQLite before taking the metrics mutex: no DB → metrics lock order is created.
        drop(self.guard.take());
        let held = acquired.elapsed();
        let mut all = metrics();
        all.hold_total += held;
        all.hold_max = all.hold_max.max(held);
    }
}

/// Nearest-rank percentile of already-f64 millisecond samples (p50 and p95 use the same rule).
pub fn percentile(samples: &mut [f64], percentile: f64) -> f64 {
    if samples.is_empty() {
        return f64::NAN;
    }
    samples.sort_by(f64::total_cmp);
    let rank = (percentile * samples.len() as f64).ceil() as usize;
    samples[rank.clamp(1, samples.len()) - 1]
}

/// Sample whole-process RSS for a workload: [`RssSampler::reset`] returns its start level and
/// [`RssSampler::peak_mib`] its sampled high, so the runner can print peak minus start growth.
pub struct RssSampler {
    stop: std::sync::Arc<AtomicBool>,
    peak_kib: std::sync::Arc<AtomicU64>,
    thread: Option<std::thread::JoinHandle<()>>,
}

/// Read this process's current RSS through the platform's `ps`, avoiding a new FFI dependency.
pub fn rss_kib() -> std::io::Result<u64> {
    let output = std::process::Command::new("ps")
        .args(["-o", "rss=", "-p", &std::process::id().to_string()])
        .output()?;
    if !output.status.success() {
        return Err(std::io::Error::other(
            "ps could not read this process's RSS",
        ));
    }
    let text = String::from_utf8_lossy(&output.stdout);
    text.trim()
        .parse::<u64>()
        .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))
}

impl RssSampler {
    /// Sample every 50 ms. This is deliberately reported as *sampled peak* RSS, not an OS
    /// high-water mark; long whole-history allocations are covered without a platform FFI hook.
    pub fn start() -> std::io::Result<Self> {
        let peak_kib = std::sync::Arc::new(AtomicU64::new(rss_kib()?));
        let stop = std::sync::Arc::new(AtomicBool::new(false));
        let thread = {
            let stop = std::sync::Arc::clone(&stop);
            let peak = std::sync::Arc::clone(&peak_kib);
            std::thread::Builder::new()
                .name("rss-sampler".into())
                .spawn(move || {
                    while !stop.load(Ordering::Relaxed) {
                        if let Ok(rss) = rss_kib() {
                            peak.fetch_max(rss, Ordering::Relaxed);
                        }
                        std::thread::sleep(Duration::from_millis(50));
                    }
                })?
        };
        Ok(RssSampler {
            stop,
            peak_kib,
            thread: Some(thread),
        })
    }

    /// Start a workload's high sample at its current RSS and return that start level in MiB.
    /// The level includes retained fixture data, so callers can report growth beside the peak.
    pub fn reset(&self) -> f64 {
        let start = rss_kib().unwrap_or(0);
        self.peak_kib.store(start, Ordering::Relaxed);
        start as f64 / 1024.0
    }

    /// Take an immediate sample and return the sampled peak in MiB.
    pub fn peak_mib(&self) -> f64 {
        if let Ok(rss) = rss_kib() {
            self.peak_kib.fetch_max(rss, Ordering::Relaxed);
        }
        self.peak_kib.load(Ordering::Relaxed) as f64 / 1024.0
    }
}

impl Drop for RssSampler {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

/// A uniquely named directory under `TMPDIR`, removed when this guard drops. The parent is shared
/// with the test suite and is never removed.
pub struct ScratchDir(PathBuf);

impl ScratchDir {
    pub fn new(tag: &str) -> std::io::Result<Self> {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let n = NEXT.fetch_add(1, Ordering::Relaxed);
        let path =
            std::env::temp_dir().join(format!("bradar_measure_{tag}_{}_{n}", std::process::id()));
        if path.exists() {
            std::fs::remove_dir_all(&path)?;
        }
        std::fs::create_dir(&path)?;
        Ok(ScratchDir(path))
    }

    pub fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for ScratchDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn percentiles_use_nearest_rank_and_empty_is_not_a_number() {
        let mut values = [4.0, 1.0, 3.0, 2.0];
        assert_eq!(percentile(&mut values, 0.50), 2.0);
        assert_eq!(percentile(&mut values, 0.95), 4.0);
        assert!(percentile(&mut [], 0.95).is_nan());
    }

    #[test]
    fn db_lock_metrics_cover_wait_and_hold() {
        reset_db_metrics();
        let db = rusqlite::Connection::open_in_memory().expect("memory DB");
        let mutex = Mutex::new(db);
        {
            let _guard = MeasuredGuard::lock(&mutex);
        }
        let measured = db_metrics();
        assert_eq!(measured.sections, 1);
        assert!(measured.hold_total >= measured.hold_max);
        assert!(measured.wait_total >= measured.wait_max);
        reset_db_metrics();
    }
}
