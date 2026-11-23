//! Durable file publication, shared by the carrier ownership store (the
//! client's world save) and the server's region WAL.
//!
//! A file's contents are made durable by writing a temporary sibling,
//! `sync_all`ing it, and moving it over the destination with
//! `MoveFileExW(MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH)` on
//! Windows — which returns only once the rename metadata is flushed — or
//! `rename` plus an `fsync` of the directory on Unix. Every API failure is
//! an error; nothing silently falls back to a weaker write.
//!
//! The pattern is the server's write-ahead transaction
//! (`horizon-server/src/prune/transaction.rs`); this crate carries it
//! because it is the one place both the client and the server depend on
//! that does not forbid `unsafe`, which the direct Windows call needs.

use std::{
    fs, io,
    path::{Path, PathBuf},
};

/// The directory of `path` synced, so a rename into it is on the disk
/// (POSIX; Windows has no directory handle to sync, and its write-through
/// move is journaled by NTFS).
fn sync_dir(path: &Path) -> io::Result<()> {
    #[cfg(unix)]
    fs::File::open(path)?.sync_all()?;
    #[cfg(not(unix))]
    let _ = path;
    Ok(())
}

/// Moves `from` onto `to` durably. Both must live in the same directory;
/// `to` may not exist yet.
pub fn replace(from: &Path, to: &Path) -> io::Result<()> {
    #[cfg(windows)]
    {
        use std::os::windows::ffi::OsStrExt;
        // The launcher's Windows suite compiles this file under edition 2021, which sorts
        // these names differently from the 2024 crates: keep one order for both.
        #[rustfmt::skip]
        use windows_sys::Win32::Storage::FileSystem::{
            MOVEFILE_REPLACE_EXISTING, MOVEFILE_WRITE_THROUGH, MoveFileExW,
        };
        // std adds the extended-length prefix for long paths; retain that
        // behavior when calling Win32 directly, including a destination
        // that does not exist yet.
        let from = fs::canonicalize(from)?;
        let to = fs::canonicalize(parent_dir(to))?.join(to.file_name().unwrap());
        let from: Vec<_> = from.as_os_str().encode_wide().chain(Some(0)).collect();
        let to: Vec<_> = to.as_os_str().encode_wide().chain(Some(0)).collect();
        // Both paths are owned, nul-terminated buffers valid for this
        // synchronous call.
        if unsafe {
            MoveFileExW(
                from.as_ptr(),
                to.as_ptr(),
                MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH,
            )
        } == 0
        {
            return Err(io::Error::last_os_error());
        }
    }
    #[cfg(not(windows))]
    fs::rename(from, to)?;
    sync_dir(parent_dir(to))
}

/// The directory `path` is in: `.` for a bare file name, whose `parent` is empty (and an empty path
/// opens and canonicalizes nowhere).
fn parent_dir(path: &Path) -> &Path {
    match path.parent() {
        Some(parent) if !parent.as_os_str().is_empty() => parent,
        _ => Path::new("."),
    }
}

/// Writes `bytes` to `path` so that, once this returns, the file on disk
/// holds exactly these bytes: a temporary sibling made for this call alone,
/// `sync_all`, then a durable [`replace`]. A path that is a link is written
/// through (the link stays, its target is replaced). A file that is replaced
/// keeps its permissions and, on Unix, its owner and group; a file that
/// cannot keep them is not replaced, and the error says so. A failed
/// publication removes the temporary.
pub fn write(path: &Path, bytes: &[u8]) -> io::Result<()> {
    use std::io::Write;
    // Through a link to the file it names, so the link is not replaced by a plain file. A link to
    // nothing is replaced itself.
    let resolved;
    let path = match fs::symlink_metadata(path) {
        Ok(meta) if meta.file_type().is_symlink() => match fs::canonicalize(path) {
            Ok(target) => {
                resolved = target;
                resolved.as_path()
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => path,
            Err(error) => return Err(error),
        },
        _ => path,
    };
    // A missing file is a new one; failing to look at one is an error, not a new file.
    let old = match fs::metadata(path) {
        Ok(meta) => Some(meta),
        Err(error) if error.kind() == io::ErrorKind::NotFound => None,
        Err(error) => return Err(error),
    };
    // With a file to keep the permissions of, the temporary one is owner-only until it has them, so it
    // is never more readable than what it replaces. A new file gets the default mode.
    let (temporary, mut file) = create_sibling(path, NEW, old.is_some())?;
    let written = (|| {
        file.write_all(bytes)?;
        if let Some(old) = &old {
            keep_owner(&file, old, path)?;
            // The file keeps the permissions it had, as an in-place write would.
            file.set_permissions(old.permissions())?;
        }
        file.sync_all()
    })();
    drop(file);
    match written.and_then(|()| replace(&temporary, path)) {
        Ok(()) => Ok(()),
        Err(error) => {
            let _ = fs::remove_file(&temporary);
            Err(error)
        }
    }
}

/// The suffixes of [`write`]'s temporary file and of [`write_in_place`]'s complete copy.
const NEW: &str = "durable-new";
const KEPT: &str = "durable-kept";

/// A sibling of `path` with a name of its own (`.NAME.PID.COUNTER.KIND`), made exclusively: another
/// save of this file, or something left at a name, is never written to, published or removed by
/// this one. `private` makes it owner-only on Unix.
fn create_sibling(path: &Path, kind: &str, private: bool) -> io::Result<(PathBuf, fs::File)> {
    use std::sync::atomic::{AtomicU64, Ordering};
    static ATTEMPTS: AtomicU64 = AtomicU64::new(0);
    let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("data");
    let mut options = fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    if private {
        std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    }
    #[cfg(not(unix))]
    let _ = private;
    let mut tries = 0;
    loop {
        let sibling = path.with_file_name(format!(
            ".{name}.{}.{}.{kind}",
            std::process::id(),
            ATTEMPTS.fetch_add(1, Ordering::Relaxed)
        ));
        match options.open(&sibling) {
            Ok(file) => return Ok((sibling, file)),
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists && tries < 16 => tries += 1,
            Err(error) => return Err(error),
        }
    }
}

/// [`write`] for a file whose access controls must stay as they are (the server's lists and caches):
/// an existing file is written in place, the same file, so its owner, its Windows or Unix access
/// list and any link to it are untouched, as `fs::write` would leave them; only a file that does not
/// exist yet is created whole through [`write`].
///
/// Before the file is touched, `bytes` are written to a sibling of its own (owner-only on Unix) and
/// made durable; it is removed once the file holds them. A save cut off while the file is rewritten
/// leaves that complete copy, which [`kept_copies`] finds. A copy that cannot be written leaves the
/// file as it was, except in a folder where no file may be created, where the file is rewritten
/// without one.
pub fn write_in_place(path: &Path, bytes: &[u8]) -> io::Result<()> {
    use std::io::Write;
    let mut file = match fs::OpenOptions::new().write(true).open(path) {
        Ok(file) => file,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return write(path, bytes),
        Err(error) => return Err(error),
    };
    // A folder the server may write the file in but not create files in (its own access list) gets
    // the rewrite without a copy, as `fs::write` did; any other failure to make the copy (a full
    // disk) leaves the file as it was.
    let copy = match create_sibling(path, KEPT, true) {
        Ok((copy, mut kept)) => {
            let staged = kept
                .write_all(bytes)
                .and_then(|()| kept.sync_all())
                .and_then(|()| sync_dir(parent_dir(path)));
            drop(kept);
            if let Err(error) = staged {
                let _ = fs::remove_file(&copy);
                return Err(error);
            }
            Some(copy)
        }
        Err(error) if error.kind() == io::ErrorKind::PermissionDenied => None,
        Err(error) => return Err(error),
    };
    // From here a failure keeps the copy: the file may be cut short.
    file.set_len(0)?;
    file.write_all(bytes)?;
    file.sync_all()?;
    drop(file);
    // The file is whole; a copy that stays is only read if it is broken again.
    if let Some(copy) = copy {
        let _ = remove(&copy);
    }
    Ok(())
}

/// What a crash in the middle of [`write_in_place`] leaves: the complete copy of `bytes`, and `path`
/// holding only their first half.
#[cfg(test)]
pub(crate) fn cut_off_write_in_place(path: &Path, bytes: &[u8]) -> PathBuf {
    use std::io::Write;
    let (copy, mut kept) = create_sibling(path, KEPT, true).unwrap();
    kept.write_all(bytes).unwrap();
    fs::write(path, &bytes[..bytes.len() / 2]).unwrap();
    copy
}

/// The complete copies [`write_in_place`] left beside `path` when a save of it was cut off, newest
/// first.
pub fn kept_copies(path: &Path) -> Vec<PathBuf> {
    let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
        return Vec::new();
    };
    let (prefix, suffix) = (format!(".{name}."), format!(".{KEPT}"));
    let Ok(entries) = fs::read_dir(parent_dir(path)) else {
        return Vec::new();
    };
    let mut copies: Vec<_> = entries
        .flatten()
        .filter(|entry| {
            let name = entry.file_name();
            let name = name.to_string_lossy();
            // `.NAME.PID.COUNTER.durable-kept`: the middle is two numbers, so `NAME.bak`'s copies are not
            // taken for `NAME`'s.
            let Some(middle) = name
                .strip_prefix(prefix.as_str())
                .and_then(|rest| rest.strip_suffix(suffix.as_str()))
            else {
                return false;
            };
            let mut parts = middle.split('.');
            let number = |part: Option<&str>| {
                part.is_some_and(|p| !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit()))
            };
            number(parts.next()) && number(parts.next()) && parts.next().is_none()
        })
        .map(|entry| {
            let modified = entry.metadata().and_then(|m| m.modified()).ok();
            (modified, path.with_file_name(entry.file_name()))
        })
        .collect();
    copies.sort_by_key(|copy| std::cmp::Reverse(copy.0));
    copies.into_iter().map(|(_, copy)| copy).collect()
}

/// Gives `file`, the staged copy of `old`, the owner and group `old` has, when it has others than the
/// staged file's. A process that may not do that (it is not root) cannot replace the file by renaming
/// without handing it to another owner: that is an error, and the file is left as it is.
#[cfg(unix)]
fn keep_owner(file: &fs::File, old: &fs::Metadata, path: &Path) -> io::Result<()> {
    use std::os::unix::fs::MetadataExt;
    let staged = file.metadata()?;
    if (staged.uid(), staged.gid()) == (old.uid(), old.gid()) {
        return Ok(());
    }
    std::os::unix::fs::fchown(file, Some(old.uid()), Some(old.gid())).map_err(|error| {
        io::Error::new(
            error.kind(),
            format!(
                "{} is owned by another user or group, which a new file made here cannot take over: {error}",
                path.display()
            ),
        )
    })
}

#[cfg(not(unix))]
fn keep_owner(_: &fs::File, _: &fs::Metadata, _: &Path) -> io::Result<()> {
    Ok(())
}

/// Removes `path`, then makes the directory entry's removal durable the
/// same way [`write`] makes a replacement durable. A missing file is
/// already gone.
pub fn remove(path: &Path) -> io::Result<()> {
    match fs::remove_file(path) {
        Ok(()) => sync_dir(parent_dir(path)),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn writes_whole_and_leaves_no_temporary_file() {
        let name = "durable-whole";
        let dir =
            std::env::temp_dir().join(format!("horizon-private-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("api.json");
        write(&path, b"one").unwrap();
        write(&path, b"two").unwrap();
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "two");
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 1);
        remove(&path).unwrap();
        assert!(!path.exists());
        remove(&path).unwrap();
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 0);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn keeps_the_old_permissions_and_writes_through_a_link() {
        use std::os::unix::fs::PermissionsExt;
        let dir = std::env::temp_dir().join(format!(
            "horizon-private-durable-mode-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("ops.json");
        std::fs::write(&path, "old").unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600)).unwrap();
        write(&path, b"new").unwrap();
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "new");
        assert_eq!(
            std::fs::metadata(&path).unwrap().permissions().mode() & 0o777,
            0o600
        );
        // A list reached through a link stays a link: the file it names is the one replaced.
        let real = dir.join("real.json");
        std::fs::write(&real, "old").unwrap();
        let link = dir.join("link.json");
        std::os::unix::fs::symlink(&real, &link).unwrap();
        write(&link, b"through").unwrap();
        let is_link = std::fs::symlink_metadata(&link)
            .unwrap()
            .file_type()
            .is_symlink();
        assert!(is_link);
        assert_eq!(std::fs::read_to_string(&real).unwrap(), "through");
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn an_existing_file_written_in_place_keeps_its_inode_and_a_new_one_is_created() {
        use std::os::unix::fs::MetadataExt;
        let dir = std::env::temp_dir().join(format!(
            "horizon-private-durable-inplace-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("ops.json");
        std::fs::write(&path, "old and longer").unwrap();
        let inode = std::fs::metadata(&path).unwrap().ino();
        write_in_place(&path, b"new").unwrap();
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "new");
        assert_eq!(std::fs::metadata(&path).unwrap().ino(), inode);
        let fresh = dir.join("fresh.json");
        write_in_place(&fresh, b"x").unwrap();
        assert_eq!(std::fs::read_to_string(&fresh).unwrap(), "x");
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 2);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn saves_at_once_leave_one_whole_file_and_no_temporary() {
        let dir = std::env::temp_dir().join(format!(
            "horizon-private-durable-race-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("bans.json");
        std::fs::write(&path, "old").unwrap();
        std::thread::scope(|scope| {
            for n in 0..8 {
                let path = &path;
                scope.spawn(move || {
                    for round in 0..25 {
                        write(path, format!("writer {n} round {round}").as_bytes()).unwrap();
                    }
                });
            }
        });
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(
            text.starts_with("writer ") && text.contains(" round "),
            "{text}"
        );
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 1);
        std::fs::remove_dir_all(dir).unwrap();
    }

    /// A bare file name (the lists' defaults, in the working directory) has an empty parent.
    #[test]
    fn a_bare_file_name_is_written_and_replaced_in_the_working_directory() {
        let name = format!("durable-bare-{}.json", std::process::id());
        let path = Path::new(&name);
        let _ = std::fs::remove_file(path);
        struct Cleanup<'a>(&'a Path);
        impl Drop for Cleanup<'_> {
            fn drop(&mut self) {
                let _ = std::fs::remove_file(self.0);
            }
        }
        let _cleanup = Cleanup(path);
        write(path, b"one").unwrap();
        write(path, b"two").unwrap();
        assert_eq!(std::fs::read_to_string(path).unwrap(), "two");
        remove(path).unwrap();
        assert!(!path.exists());
    }
}
