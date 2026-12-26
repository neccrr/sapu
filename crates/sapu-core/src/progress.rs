use serde::Serialize;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::Relaxed};
use std::sync::{Arc, Mutex};
use std::time::Duration;

/// Reading time of one area of the disk (`Library/Caches`, `Documents/code`…).
/// Updated lock-free by the scanner threads.
#[derive(Debug, Default)]
pub(crate) struct Area {
    pub path: PathBuf,
    pub ns: AtomicU64,
    pub slowest_ns: AtomicU64,
    pub dirs: AtomicU64,
    pub files: AtomicU64,
}

impl Area {
    /// One folder listed.
    pub fn record(&self, took: Duration, files: u64) {
        let ns = took.as_nanos() as u64;
        self.ns.fetch_add(ns, Relaxed);
        self.slowest_ns.fetch_max(ns, Relaxed);
        self.dirs.fetch_add(1, Relaxed);
        self.files.fetch_add(files, Relaxed);
    }
}

/// How long one area took to read.
#[derive(Debug, Clone, Default, Serialize)]
pub struct AreaTime {
    pub path: PathBuf,
    /// Time spent listing folders, added up over all scanner threads.
    pub time: Duration,
    /// The slowest single folder. Seconds here mean the disk wasn't the
    /// limit: macOS was fetching something (iCloud, another cloud drive).
    pub slowest: Duration,
    pub dirs: u64,
    pub files: u64,
}

/// Live counters shared between the scanner threads and a UI thread.
/// Lock-free except `current`, which is only updated with `try_lock`.
#[derive(Debug, Default)]
pub struct Progress {
    pub(crate) files: AtomicU64,
    pub(crate) dirs: AtomicU64,
    pub(crate) bytes: AtomicU64,
    pub(crate) errors: AtomicU64,
    pub(crate) current: Mutex<PathBuf>,
    cancel: AtomicBool,
    areas: Mutex<Vec<Arc<Area>>>,
}

#[derive(Debug, Clone, Copy, Default)]
pub struct Snapshot {
    pub files: u64,
    pub dirs: u64,
    pub bytes: u64,
    pub errors: u64,
}

impl Progress {
    pub fn snapshot(&self) -> Snapshot {
        Snapshot {
            files: self.files.load(Relaxed),
            dirs: self.dirs.load(Relaxed),
            bytes: self.bytes.load(Relaxed),
            errors: self.errors.load(Relaxed),
        }
    }

    /// The folder a scanner thread is in right now (approximate).
    pub fn current_path(&self) -> PathBuf {
        self.current.lock().map(|p| p.clone()).unwrap_or_default()
    }

    pub(crate) fn add_area(&self, path: PathBuf) -> Arc<Area> {
        let area = Arc::new(Area { path, ..Default::default() });
        self.areas.lock().unwrap_or_else(|e| e.into_inner()).push(area.clone());
        area
    }

    /// Reading time per area, slowest first.
    pub fn area_times(&self) -> Vec<AreaTime> {
        let areas = self.areas.lock().unwrap_or_else(|e| e.into_inner());
        let mut out: Vec<AreaTime> = areas
            .iter()
            .map(|a| AreaTime {
                path: a.path.clone(),
                time: Duration::from_nanos(a.ns.load(Relaxed)),
                slowest: Duration::from_nanos(a.slowest_ns.load(Relaxed)),
                dirs: a.dirs.load(Relaxed),
                files: a.files.load(Relaxed),
            })
            .collect();
        out.sort_by_key(|a| std::cmp::Reverse(a.time));
        out
    }

    /// Ask the scan to stop early; it returns a partial tree.
    pub fn cancel(&self) {
        self.cancel.store(true, Relaxed);
    }

    pub fn is_cancelled(&self) -> bool {
        self.cancel.load(Relaxed)
    }
}
