//! Unpacking a release archive (a game build, a launcher) into a new, empty folder, refusing what no
//! Horizon build holds: more than [`LIMITS`] allow when unpacked, a path out of the folder (absolute,
//! or through `..`), an entry that is neither a file, a folder nor a link, and a link whose target
//! is outside the folder.
//!
//! Links are made last, after every file is written, so nothing is ever written through one; a
//! hard link is a copy of a file already unpacked. Each symbolic link must then resolve, through every
//! link on the way, to something inside the install folder (the archive's one top folder, which the
//! install renames into place), never passing above it: followed link by link on disk, so a chain
//! of links that each look inside but lead out together is refused too.
use std::fs;
use std::io::{self, Read};
use std::path::{Component, Path, PathBuf};

/// What one archive may unpack to.
pub(crate) struct Limits {
    /// Bytes written in all, the copies hard links make included.
    pub bytes: u64,
    /// Entries: files, folders and links.
    pub entries: u64,
}

/// Far above every build: on 2026-12-06 the largest (the 8c40222 Windows build) unpacked to 216 MiB in
/// 2,512 entries, and no build holds a link.
pub(crate) const LIMITS: Limits = Limits {
    bytes: 4 << 30,
    entries: 100_000,
};

/// Unpacks `archive` (a `.tar.gz` when `url` ends so, else a zip) into `to` within [`LIMITS`].
pub(crate) fn unpack(archive: &Path, url: &str, to: &Path) -> Result<(), String> {
    unpack_within(archive, url, to, &LIMITS)
}

/// [`unpack`] within `limits`. Nothing is removed on a refusal: `to` is the caller's new folder.
pub(crate) fn unpack_within(
    archive: &Path,
    url: &str,
    to: &Path,
    limits: &Limits,
) -> Result<(), String> {
    let name = url.rsplit(['/', '\\']).next().unwrap_or(url);
    let file = fs::File::open(archive).map_err(|e| e.to_string())?;
    fs::create_dir_all(to).map_err(|e| format!("{}: {e}", to.display()))?;
    let mut out = Out {
        to,
        name,
        bytes: limits.bytes,
        entries: limits.entries,
        hard: Vec::new(),
        soft: Vec::new(),
    };
    if url.ends_with(".tar.gz") {
        out.tar(file)?;
    } else {
        out.zip(file)?;
    }
    out.links()
}

/// One unpacking: what is left of the limits, and the links to make once every file is written.
struct Out<'a> {
    to: &'a Path,
    name: &'a str,
    bytes: u64,
    entries: u64,
    /// (path, the archive path of the file it is another name for)
    hard: Vec<(PathBuf, PathBuf)>,
    /// (path, target as written)
    soft: Vec<(PathBuf, PathBuf)>,
}

impl Out<'_> {
    fn tar(&mut self, file: fs::File) -> Result<(), String> {
        use tar::EntryType;
        let mut archive = tar::Archive::new(flate2::read::GzDecoder::new(file));
        for entry in archive.entries().map_err(|e| e.to_string())? {
            let mut entry = entry.map_err(|e| e.to_string())?;
            let kind = entry.header().entry_type();
            // Metadata for the entries after it (pax headers), not an entry of its own.
            if matches!(kind, EntryType::XGlobalHeader | EntryType::XHeader) {
                continue;
            }
            let path = self.inside(&entry.path().map_err(|e| e.to_string())?)?;
            self.count()?;
            match kind {
                EntryType::Directory => self.dir(&path)?,
                EntryType::Regular | EntryType::Continuous => {
                    let mode = entry.header().mode().ok();
                    self.file(&path, &mut entry, mode)?;
                }
                EntryType::Link | EntryType::Symlink => {
                    let target = entry
                        .link_name()
                        .map_err(|e| e.to_string())?
                        .ok_or_else(|| self.odd(&path))?
                        .into_owned();
                    match kind {
                        EntryType::Link => self.hard.push((path, self.inside(&target)?)),
                        _ => self.soft.push((path, target)),
                    }
                }
                _ => return Err(self.odd(&path)),
            }
        }
        Ok(())
    }

    fn zip(&mut self, file: fs::File) -> Result<(), String> {
        let mut archive = zip::ZipArchive::new(file).map_err(|e| e.to_string())?;
        for i in 0..archive.len() {
            let mut entry = archive.by_index(i).map_err(|e| e.to_string())?;
            let name = entry.name().map_err(|e| e.to_string())?.replace('\\', "/");
            let path = self.inside(Path::new(&name))?;
            self.count()?;
            let mode = entry.unix_mode();
            if entry.is_dir() {
                self.dir(&path)?;
            } else if entry.is_symlink() {
                let mut target = String::new();
                (&mut entry)
                    .take(4096)
                    .read_to_string(&mut target)
                    .map_err(|e| e.to_string())?;
                self.soft.push((path, PathBuf::from(target)));
            } else {
                self.file(&path, &mut entry, mode)?;
            }
        }
        Ok(())
    }

    /// `path` as a relative path of plain names, or why it is refused.
    fn inside(&self, path: &Path) -> Result<PathBuf, String> {
        let mut inside = PathBuf::new();
        for part in path.components() {
            match part {
                Component::Normal(name) => inside.push(name),
                Component::CurDir => {}
                _ => return Err(self.outside(path)),
            }
        }
        match inside.as_os_str().is_empty() {
            true => Err(self.outside(path)),
            false => Ok(inside),
        }
    }

    fn count(&mut self) -> Result<(), String> {
        self.entries = self.entries.checked_sub(1).ok_or_else(|| {
            format!(
                "{} holds more entries than any Horizon build, so it was not installed.",
                self.name
            )
        })?;
        Ok(())
    }

    fn dir(&self, path: &Path) -> Result<(), String> {
        let dir = self.to.join(path);
        fs::create_dir_all(&dir).map_err(|e| format!("{}: {e}", dir.display()))
    }

    /// Writes `path` from `body`, counted against the bytes left. No link exists yet, so its folders
    /// are plain folders.
    fn file(&mut self, path: &Path, body: &mut impl Read, mode: Option<u32>) -> Result<(), String> {
        let target = self.to.join(path);
        if let Some(parent) = target.parent() {
            fs::create_dir_all(parent).map_err(|e| format!("{}: {e}", parent.display()))?;
        }
        self.write(body, &target)?;
        #[cfg(unix)]
        if let Some(mode) = mode {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&target, fs::Permissions::from_mode(mode & 0o777))
                .map_err(|e| format!("{}: {e}", target.display()))?;
        }
        #[cfg(not(unix))]
        let _ = mode;
        Ok(())
    }

    fn write(&mut self, body: &mut impl Read, target: &Path) -> Result<(), String> {
        let mut file =
            fs::File::create(target).map_err(|e| format!("{}: {e}", target.display()))?;
        let written = io::copy(&mut body.take(self.bytes + 1), &mut file)
            .map_err(|e| format!("Unpacking {} was interrupted: {e}", self.name))?;
        self.bytes = self.bytes.checked_sub(written).ok_or_else(|| {
            format!(
                "{} unpacks to more than any Horizon build does, so it was not installed.",
                self.name
            )
        })?;
        Ok(())
    }

    /// The hard links as copies, then the symbolic links, then every symbolic link checked where it
    /// leads on disk.
    fn links(mut self) -> Result<(), String> {
        for (path, source) in std::mem::take(&mut self.hard) {
            let from = self.to.join(&source);
            let plain = fs::symlink_metadata(&from).is_ok_and(|m| m.is_file());
            if !plain {
                return Err(self.leads_out(&path, &source));
            }
            let mut body = fs::File::open(&from).map_err(|e| e.to_string())?;
            let target = self.to.join(&path);
            self.plain_parents(&path)?;
            self.write(&mut body, &target)?;
        }
        let soft = std::mem::take(&mut self.soft);
        for (path, target) in &soft {
            if target.has_root()
                || target
                    .components()
                    .any(|c| matches!(c, Component::Prefix(_)))
            {
                return Err(self.leads_out(path, target));
            }
            self.plain_parents(path)?;
            self.symlink(path, target)?;
        }
        // The install folder is the archive's one top folder when it has one, as the install takes
        // it (`installation::install_as`), else the whole folder: no link may lead out of it, nor
        // pass through its parent, which is another folder once it is in place.
        let entries: Vec<_> = fs::read_dir(self.to)
            .map_err(|e| e.to_string())?
            .flatten()
            .collect();
        let top = match entries.as_slice() {
            [only] if only.file_type().is_ok_and(|t| t.is_dir()) => Some(only.file_name()),
            _ => None,
        };
        let jail = top
            .as_ref()
            .map_or(self.to.to_path_buf(), |t| self.to.join(t));
        for (path, target) in &soft {
            let within = match &top {
                Some(top) => path.strip_prefix(top).ok(),
                None => Some(path.as_path()),
            };
            if within.and_then(|p| resolve_within(&jail, p)).is_none() {
                return Err(self.leads_out(path, target));
            }
        }
        Ok(())
    }

    /// Makes `path`'s folders where missing, each a plain folder: never one a link made, so a link
    /// is never made, nor a copy written, through another link.
    fn plain_parents(&self, path: &Path) -> Result<(), String> {
        let mut dir = self.to.to_path_buf();
        for part in path.parent().into_iter().flat_map(Path::components) {
            dir.push(part);
            match fs::symlink_metadata(&dir) {
                Ok(meta) if meta.is_dir() => {}
                Ok(_) => return Err(self.leads_out(path, &dir)),
                Err(_) => fs::create_dir(&dir).map_err(|e| format!("{}: {e}", dir.display()))?,
            }
        }
        Ok(())
    }

    #[cfg(unix)]
    fn symlink(&self, path: &Path, target: &Path) -> Result<(), String> {
        let at = self.to.join(path);
        std::os::unix::fs::symlink(target, &at).map_err(|e| format!("{}: {e}", at.display()))
    }

    /// Horizon's archives for Windows hold no links.
    #[cfg(not(unix))]
    fn symlink(&self, path: &Path, _: &Path) -> Result<(), String> {
        Err(self.odd(path))
    }

    fn outside(&self, path: &Path) -> String {
        format!(
            "{} holds {}, a path outside the folder it unpacks to, so it was not installed.",
            self.name,
            path.display()
        )
    }

    fn leads_out(&self, path: &Path, target: &Path) -> String {
        format!(
            "{} holds a link, {}, to {}, outside the folder it unpacks to (or to nothing), so it was not \
             installed.",
            self.name,
            path.display(),
            target.display()
        )
    }

    fn odd(&self, path: &Path) -> String {
        format!(
            "{} holds {}, which is neither a file, a folder nor a link, so it was not installed.",
            self.name,
            path.display()
        )
    }
}

/// Where `path` (relative to `jail`) leads on disk, every link on the way followed by hand, never
/// above `jail`: None when it would leave `jail` (through `..` or an absolute target), leads to
/// `jail` itself or to nothing, or follows more links than any build needs. Nothing outside `jail`
/// is ever looked at, so the answer holds wherever `jail` is moved.
fn resolve_within(jail: &Path, path: &Path) -> Option<PathBuf> {
    use std::ffi::OsString;
    let mut todo: Vec<OsString> = Vec::new();
    let push = |todo: &mut Vec<OsString>, path: &Path| -> Option<()> {
        for part in path.components().rev() {
            match part {
                Component::Normal(name) => todo.push(name.to_owned()),
                Component::ParentDir => todo.push("..".into()),
                Component::CurDir => {}
                Component::RootDir | Component::Prefix(_) => return None,
            }
        }
        Some(())
    };
    push(&mut todo, path)?;
    let mut at = PathBuf::new();
    let mut hops = 0;
    while let Some(part) = todo.pop() {
        if part == ".." {
            if !at.pop() {
                return None;
            }
            continue;
        }
        let next = at.join(&part);
        let meta = fs::symlink_metadata(jail.join(&next)).ok()?;
        if meta.file_type().is_symlink() {
            hops += 1;
            if hops > 40 {
                return None;
            }
            push(&mut todo, &fs::read_link(jail.join(&next)).ok()?)?;
        } else {
            at = next;
        }
    }
    (!at.as_os_str().is_empty()).then(|| jail.join(at))
}

#[cfg(test)]
#[path = "extract_tests.rs"]
mod tests;
