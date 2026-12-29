//! Durable atomic file-write helpers shared by federation and carriage state.

use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};

use serde::Serialize;

/// Sibling temp path derived from the full target file name, so same-stem files with different
/// extensions never share a temp path.
fn sibling_temp_path(path: &Path) -> io::Result<PathBuf> {
    let file_name = path
        .file_name()
        .and_then(|name| name.to_str())
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "missing target file name"))?;
    Ok(path.with_file_name(format!("{file_name}.tmp")))
}

/// Write `bytes` to `path` via a sibling temp file, `sync_all`, atomic rename, and parent dir sync.
/// The temp file is removed if any step fails. Callers must still serialize concurrent writers to
/// the same target path.
pub(crate) fn write_atomic(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let tmp = sibling_temp_path(path)?;
    let write_res = (|| -> io::Result<()> {
        let mut f = fs::File::create(&tmp)?;
        f.write_all(bytes)?;
        f.sync_all()?;
        drop(f);
        fs::rename(&tmp, path)?;
        if let Some(parent) = path.parent() {
            let parent = if parent.as_os_str().is_empty() { Path::new(".") } else { parent };
            fs::File::open(parent)?.sync_all()?;
        }
        Ok(())
    })();
    if write_res.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    write_res
}

/// Atomic-rename replacement without fsync, for high-frequency observability counters where
/// durability across power loss is unnecessary but readers must never observe a truncated file.
pub(crate) fn write_atomic_relaxed(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let tmp = sibling_temp_path(path)?;
    let write_res = (|| -> io::Result<()> {
        let mut f = fs::File::create(&tmp)?;
        f.write_all(bytes)?;
        drop(f);
        fs::rename(&tmp, path)
    })();
    if write_res.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    write_res
}

/// Serialize `value` as pretty JSON and write it atomically to `path`.
pub(crate) fn write_json_atomic<T: Serialize>(path: &Path, value: &T) -> io::Result<()> {
    let bytes = serde_json::to_vec_pretty(value).map_err(io::Error::other)?;
    write_atomic(path, &bytes)
}
