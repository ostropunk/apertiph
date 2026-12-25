//! Helpers for the unit tests.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};

static COUNT: AtomicUsize = AtomicUsize::new(0);

/// A fresh folder under the system's temp folder, removed again when dropped.
pub struct TempDir(PathBuf);

impl TempDir {
    pub fn new(name: &str) -> Self {
        let n = COUNT.fetch_add(1, Ordering::Relaxed);
        let p = std::env::temp_dir().join(format!("snaps-test-{name}-{}-{n}", std::process::id()));
        let _ = std::fs::remove_dir_all(&p);
        std::fs::create_dir_all(&p).unwrap();
        TempDir(p)
    }

    /// One on another disk than the system's temp folder (memory, `/dev/shm`); None where there
    /// is none.
    pub fn on_another_disk(name: &str) -> Option<Self> {
        use std::os::unix::fs::MetadataExt;
        let shm = Path::new("/dev/shm");
        let disk = |p: &Path| std::fs::metadata(p).map(|m| m.dev()).ok();
        if disk(shm).is_none() || disk(shm) == disk(&std::env::temp_dir()) {
            eprintln!("no second disk here: skipped");
            return None;
        }
        let n = COUNT.fetch_add(1, Ordering::Relaxed);
        let p = shm.join(format!("snaps-test-{name}-{}-{n}", std::process::id()));
        std::fs::create_dir_all(&p).ok()?;
        Some(TempDir(p))
    }

    pub fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}
