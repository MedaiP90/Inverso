//! The decodes of each file, for the tests of the caches. A log by file also
//! counts the decodes on other threads, and tests that run at the same time
//! do not change each other's counts.

use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError};

static DECODED: Mutex<Vec<PathBuf>> = Mutex::new(Vec::new());

pub(crate) fn record(path: &Path) {
    DECODED
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .push(path.to_owned());
}

/// The number of decodes of the file at `path` until now.
pub(crate) fn count(path: &Path) -> usize {
    let decoded = DECODED.lock().unwrap_or_else(PoisonError::into_inner);
    decoded.iter().filter(|known| *known == path).count()
}
