//! Windows shell integration (open / reveal / properties / delete).
//!
//! The raw shell APIs live in [`crate::bindings`]; this module only builds the
//! arguments and reports failures through `anyhow`.

use crate::bindings;
use anyhow::{bail, Context, Result};
use std::path::{Path, PathBuf};

/// Open a file or folder with its default handler.
pub fn open(path: &Path) {
    if let Err(err) = bindings::shell_execute(
        "open",
        &path.to_string_lossy(),
        None,
    ) {
        eprintln!("shell open failed: {err:#}");
    }
}

/// Reveal a file or folder in Explorer.
pub fn reveal(path: &Path) {
    let params = format!("/select,\"{}\"", path.display());
    if let Err(err) = bindings::shell_execute(
        "open",
        "explorer.exe",
        Some(&params),
    ) {
        eprintln!("shell reveal failed: {err:#}");
    }
}

/// Open the Windows "Properties" dialog for a path.
pub fn properties(path: &Path) {
    if let Err(err) = bindings::shell_execute(
        "properties",
        &path.to_string_lossy(),
        None,
    ) {
        eprintln!("shell properties failed: {err:#}");
    }
}

/// Permanently delete a file or directory tree.
pub fn delete_permanent(path: &Path) -> Result<()> {
    let meta =
        std::fs::symlink_metadata(path).with_context(|| {
            format!("cannot access {}", path.display())
        })?;
    if meta.is_dir() {
        std::fs::remove_dir_all(path).with_context(|| {
            format!("cannot delete {}", path.display())
        })
    } else {
        std::fs::remove_file(path).with_context(|| {
            format!("cannot delete {}", path.display())
        })
    }
}

/// Move a file or folder to the Recycle Bin.
pub fn recycle(path: &Path) -> Result<()> {
    // `SHFileOperationW` needs a plain absolute path (no `\\?\` prefix) and
    // cannot recycle from network shares.
    let absolute = std::path::absolute(path).with_context(|| {
        format!("cannot resolve {}", path.display())
    })?;
    let target = strip_verbatim(&absolute);
    if is_network_path(&target) {
        bail!("The Recycle Bin is not available on network drives.");
    }
    bindings::recycle_to_bin(&target)
}

/// Remove a `\\?\` or `\\?\UNC\` prefix, which shell APIs reject.
fn strip_verbatim(path: &Path) -> PathBuf {
    let text = path.to_string_lossy();
    if let Some(rest) = text.strip_prefix(r"\\?\UNC\") {
        PathBuf::from(format!(r"\\{}", rest))
    } else if let Some(rest) = text.strip_prefix(r"\\?\") {
        PathBuf::from(rest)
    } else {
        path.to_path_buf()
    }
}

fn is_network_path(path: &Path) -> bool {
    let text = path.to_string_lossy();
    if text.starts_with(r"\\") {
        return true;
    }
    let bytes = text.as_bytes();
    if bytes.len() < 2 || bytes[1] != b':' {
        return false;
    }
    let root = PathBuf::from(format!("{}\\", &text[..2]));
    bindings::drive_type(&root) == bindings::DRIVE_REMOTE
}
