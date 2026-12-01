//! Small shared helpers: digests, path hygiene, atomic writes.

use sha2::{Digest, Sha256};
use std::ffi::OsStr;
use std::fs;
use std::io::Write;
use std::os::unix::ffi::OsStrExt;
use std::path::{Component, Path, PathBuf};

pub fn sha256_hex(bytes: &[u8]) -> String {
    let mut h = Sha256::new();
    h.update(bytes);
    hex(&h.finalize())
}

pub fn sha256_file(path: &Path) -> std::io::Result<String> {
    let mut h = Sha256::new();
    let mut f = fs::File::open(path)?;
    std::io::copy(&mut f, &mut h)?;
    Ok(hex(&h.finalize()))
}

pub fn hex(bytes: &[u8]) -> String {
    const D: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        out.push(D[(b >> 4) as usize] as char);
        out.push(D[(b & 0xf) as usize] as char);
    }
    out
}

/// Lossy but stable rendering of a path for reports. Non-UTF-8 bytes become
/// U+FFFD; the byte length is preserved in `path_bytes` when it matters.
pub fn path_display(p: &Path) -> String {
    p.to_string_lossy().into_owned()
}

pub fn os_bytes(s: &OsStr) -> &[u8] {
    s.as_bytes()
}

/// Lexically normalise a path: resolve `.` and `..` without touching the
/// filesystem and without following symlinks. `base` is used when `path` is
/// relative. The result is always absolute when `base` is absolute.
pub fn normalize(base: &Path, path: &Path) -> PathBuf {
    let joined = if path.is_absolute() {
        path.to_path_buf()
    } else {
        base.join(path)
    };
    let mut out = PathBuf::new();
    for comp in joined.components() {
        match comp {
            Component::Prefix(_) | Component::RootDir => out.push(Component::RootDir.as_os_str()),
            Component::CurDir => {}
            Component::ParentDir => {
                if !out.pop() {
                    out.push("..");
                }
            }
            Component::Normal(part) => out.push(part),
        }
    }
    out
}

/// True when `child` is `parent` or lives underneath it, purely lexically.
pub fn is_within(parent: &Path, child: &Path) -> bool {
    child == parent || child.starts_with(parent)
}

/// Write bytes to `path` atomically (same directory, rename into place).
pub fn write_atomic(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir)?;
    }
    let tmp = path.with_extension(format!(
        "{}.tmp-{}",
        path.extension().and_then(OsStr::to_str).unwrap_or("json"),
        std::process::id()
    ));
    {
        let mut f = fs::File::create(&tmp)?;
        f.write_all(bytes)?;
        f.sync_all().ok();
    }
    fs::rename(&tmp, path)
}

/// Recursively copy `src` into `dst`, skipping `skip` entries by file name.
/// Used by `obverse verify` to build an isolated scratch copy.
pub fn copy_tree(src: &Path, dst: &Path, skip: &[&str]) -> std::io::Result<()> {
    fs::create_dir_all(dst)?;
    for entry in fs::read_dir(src)? {
        let entry = entry?;
        let name = entry.file_name();
        if skip.iter().any(|s| *s == name.to_string_lossy()) {
            continue;
        }
        let ty = entry.file_type()?;
        let from = entry.path();
        let to = dst.join(&name);
        if ty.is_symlink() {
            let target = fs::read_link(&from)?;
            let _ = fs::remove_file(&to);
            std::os::unix::fs::symlink(target, &to)?;
        } else if ty.is_dir() {
            copy_tree(&from, &to, skip)?;
        } else {
            fs::copy(&from, &to)?;
        }
    }
    Ok(())
}

/// True when `path` is one of the well-known system locations a dynamically
/// linked build script always touches. These are deliberately *not* reported
/// as missing rules: recommending `rerun-if-changed=/usr/include/...` is how
/// you turn a cache into a no-op.
pub fn is_system_path(path: &str) -> bool {
    const PREFIXES: &[&str] = &[
        "/usr/",
        "/lib/",
        "/lib32/",
        "/lib64/",
        "/bin/",
        "/sbin/",
        "/etc/ld.so.",
        "/etc/localtime",
        "/etc/nsswitch.conf",
        "/etc/passwd",
        "/etc/group",
        "/etc/resolv.conf",
        "/proc/",
        "/sys/",
        "/dev/",
        "/opt/",
        "/snap/",
        "/nix/store/",
    ];
    PREFIXES.iter().any(|p| path.starts_with(p))
}

pub fn now_unix_ms() -> u128 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalizes_relative_segments() {
        assert_eq!(
            normalize(Path::new("/a/b"), Path::new("../c/./d")),
            PathBuf::from("/a/c/d")
        );
        assert_eq!(
            normalize(Path::new("/a/b"), Path::new("/x/../y")),
            PathBuf::from("/y")
        );
    }

    #[test]
    fn within_is_lexical() {
        assert!(is_within(Path::new("/a"), Path::new("/a/b")));
        assert!(!is_within(Path::new("/a"), Path::new("/ab")));
    }
}
