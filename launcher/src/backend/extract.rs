//! Unpacking a release archive (a game build, a launcher) into a new, empty folder, refusing what no
//! Horizon build holds: more than [`LIMITS`] allow, an entry name that is not a plain path inside the
//! folder on every OS ([`plain`]), an entry that is neither a file, a folder nor a link, and a link
//! whose target is outside the folder.
//!
//! A tar is read header by header, raw: a GNU long name or link and a PAX record set are read here,
//! each within [`EXTENSION_LIMIT`] and counted as an entry, and applied to the entry after them; and
//! the whole stream read, metadata and padding included, is bounded besides the bytes written.
//!
//! Links are made last, after every file is written, so nothing is ever written through one; a
//! hard link is a copy of a file already unpacked. Each symbolic link must then resolve, through every
//! link on the way, to something inside the install folder (the archive's one top folder, which the
//! install renames into place), never passing above it: followed link by link on disk, so a chain
//! of links that each look inside but lead out together is refused too.
use std::cell::Cell;
use std::fs;
use std::io::{self, Read, Seek, SeekFrom};
use std::path::{Component, Path, PathBuf};
use std::rc::Rc;

/// What one archive may unpack to.
pub(crate) struct Limits {
    /// Bytes written in all, the copies hard links make included.
    pub bytes: u64,
    /// Entries: files, folders and links, and in a tar every extension header too.
    pub entries: u64,
}

/// Far above every build: on 2026-12-06 the largest (the 8c40222 Windows build) unpacked to 216 MiB,
/// the most entries were the 8c40222 Linux build's 2,775 tar headers (267 of them GNU long names),
/// and no build holds a link or a PAX record.
pub(crate) const LIMITS: Limits = Limits {
    bytes: 4 << 30,
    entries: 100_000,
};

/// The most one tar extension entry (a GNU long name or link, a PAX record set) may hold: it is
/// read whole into memory.
const EXTENSION_LIMIT: u64 = 64 << 10;

/// What a tar stream may hold besides the bytes written, per entry: its 512-byte header and the
/// padding of its data to 512 bytes, or an extension entry's data. Plus [`END`].
const PER_ENTRY: u64 = 1 << 10;

/// The tar's end: two zero blocks, padded to a 10 KiB record.
const END: u64 = 10 << 10;

/// The longest symbolic link target, as the zip crate's own extraction allows.
const LINK_LIMIT: u64 = 4096;

/// The PAX records a tar may hold: `path` and `linkpath`, applied to the entry after them, and
/// metadata that changes nothing here. Any other (a `size` override, which the raw read ignores,
/// a sparse map) is refused.
const PAX_KEYS: [&str; 10] = [
    "path", "linkpath", "mtime", "atime", "ctime", "uid", "gid", "uname", "gname", "comment",
];

/// A zip end record's signature. The record's 22 bytes hold the entries at 10 (2 bytes), the
/// central directory's size at 12 (4) and the comment's length at 20 (2).
const END_RECORD: [u8; 4] = *b"PK\x05\x06";

/// A ZIP64 end locator's, in the 20 bytes before an end record: where the ZIP64 end record is,
/// at 8 (8 bytes).
const LOCATOR: [u8; 4] = *b"PK\x06\x07";

/// A ZIP64 end record's: the record's size after that field at 4, the entries at 32 and the central
/// directory's size at 40 (8 bytes each).
const ZIP64_END: [u8; 4] = *b"PK\x06\x06";

/// The largest ZIP64 end record size taken. The zip crate reads the record's extensible data (what
/// follows its 44 fixed bytes) into memory before the archive opens; writers put none there.
const ZIP64_RECORD_LIMIT: u64 = 4 << 10;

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
        let over = Rc::new(Cell::new(false));
        let stream = Capped {
            inner: flate2::read::GzDecoder::new(file),
            left: limits
                .bytes
                .saturating_add(limits.entries.saturating_mul(PER_ENTRY))
                .saturating_add(END),
            over: over.clone(),
        };
        // The tar reader may wrap the error the cap gives; the flag says it was the cap.
        out.tar(stream).map_err(|e| match over.get() {
            true => format!(
                "{name} is longer than any Horizon build's archive, so it was not installed."
            ),
            false => e,
        })?;
    } else {
        out.zip(file)?;
    }
    out.links()
}

/// A stream that fails, and says so in `over`, once it has given more than `left` bytes.
struct Capped<R> {
    inner: R,
    left: u64,
    over: Rc<Cell<bool>>,
}

impl<R: Read> Read for Capped<R> {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        let read = self.inner.read(buffer)?;
        match self.left.checked_sub(read as u64) {
            Some(left) => self.left = left,
            None => {
                self.over.set(true);
                return Err(io::Error::other("past the archive's limit"));
            }
        }
        Ok(read)
    }
}

/// `name`, an entry's name as the archive holds it (a folder's may end in one `/`), as a relative
/// path of names plain on every OS, or None. It is split on both `/` and `\`, and every part must
/// be a name Windows and Unix both write as given, in the folder: never empty, `.` or `..`, nor
/// holding `:` (a drive or a stream), a NUL or another control character, or any of `<>"|?*`,
/// nor ending in a dot or a space, nor a device name (`CON`, `PRN`, `AUX`, `NUL`, `CONIN$`,
/// `CONOUT$`, `CLOCK$`, `COM1`-`COM9`, `LPT1`-`LPT9`, with any extension), nor longer than Windows
/// allows (255 UTF-16 units). That is everything the zip crate's own extraction refuses on
/// Windows, refused on every OS.
fn plain(name: &[u8], dir: bool) -> Option<PathBuf> {
    let name = std::str::from_utf8(name).ok()?;
    let name = match dir {
        true => name.strip_suffix('/').unwrap_or(name),
        false => name,
    };
    let mut path = PathBuf::new();
    for part in name.split(['/', '\\']) {
        let stem = part
            .split(['.', ':'])
            .next()
            .unwrap_or(part)
            .trim_end_matches([' ', '.'])
            .to_ascii_uppercase();
        let device = matches!(
            stem.as_str(),
            "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$" | "CLOCK$"
        ) || stem.split_at_checked(3).is_some_and(|(port, number)| {
            matches!(port, "COM" | "LPT")
                && matches!(
                    number,
                    "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9" | "¹" | "²" | "³"
                )
        });
        if part.is_empty()
            || part == "."
            || part == ".."
            || part.ends_with(['.', ' '])
            || part.contains(['<', '>', ':', '"', '|', '?', '*'])
            || part.chars().any(char::is_control)
            || part.encode_utf16().count() > 255
            || device
        {
            return None;
        }
        path.push(part);
    }
    Some(path)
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
    /// Every header is counted before anything else is done with it, and an extension's size is
    /// checked before its data is read. A long name or link with no entry after it is refused.
    fn tar(&mut self, stream: impl Read) -> Result<(), String> {
        use tar::EntryType;
        let error = |e: io::Error| e.to_string();
        let mut archive = tar::Archive::new(stream);
        let (mut long_name, mut long_link): (Option<Vec<u8>>, Option<Vec<u8>>) = (None, None);
        for entry in archive.entries().map_err(error)?.raw(true) {
            let mut entry = entry.map_err(error)?;
            self.count()?;
            let kind = entry.header().entry_type();
            let size = entry.header().entry_size().map_err(error)?;
            if kind.is_gnu_longname()
                || kind.is_gnu_longlink()
                || kind.is_pax_local_extensions()
                || kind.is_pax_global_extensions()
            {
                if size > EXTENSION_LIMIT {
                    return Err(format!(
                        "{} holds a tar extension entry of {size} bytes, more than any Horizon \
                         build, so it was not installed.",
                        self.name
                    ));
                }
                let mut data = Vec::with_capacity(size as usize);
                entry.read_to_end(&mut data).map_err(error)?;
                let until_nul =
                    |data: &[u8]| data.split(|b| *b == 0).next().unwrap_or_default().to_vec();
                if kind.is_gnu_longname() {
                    long_name = Some(until_nul(&data));
                } else if kind.is_gnu_longlink() {
                    long_link = Some(until_nul(&data));
                } else {
                    for record in tar::PaxExtensions::new(&data) {
                        let record = record.map_err(error)?;
                        let key = record.key().unwrap_or_default();
                        let global = kind.is_pax_global_extensions();
                        if !PAX_KEYS.contains(&key) || (global && key.ends_with("path")) {
                            return Err(format!(
                                "{} holds a tar PAX record {key:?}, which no Horizon build does, \
                                 so it was not installed.",
                                self.name
                            ));
                        }
                        match key {
                            "path" => long_name = Some(record.value_bytes().to_vec()),
                            "linkpath" => long_link = Some(record.value_bytes().to_vec()),
                            _ => {}
                        }
                    }
                }
                continue;
            }
            let name = long_name
                .take()
                .unwrap_or_else(|| entry.path_bytes().into_owned());
            let link = long_link
                .take()
                .or_else(|| entry.link_name_bytes().map(|l| l.into_owned()));
            let path = self.inside(&name, kind == EntryType::Directory)?;
            // Only a file's data is read; anything else claiming some is no entry of a build.
            let file = matches!(kind, EntryType::Regular | EntryType::Continuous);
            if size > 0 && !file {
                return Err(self.odd(&path));
            }
            match kind {
                EntryType::Directory => self.dir(&path)?,
                _ if file => {
                    let mode = entry.header().mode().ok();
                    self.file(&path, &mut entry, mode)?;
                }
                EntryType::Link => {
                    let source = link.ok_or_else(|| self.odd(&path))?;
                    let source = self.inside(&source, false)?;
                    self.hard.push((path, source));
                }
                EntryType::Symlink => {
                    let target = link
                        .and_then(|l| String::from_utf8(l).ok())
                        .ok_or_else(|| self.odd(&path))?;
                    self.symbolic(path, target)?;
                }
                _ => return Err(self.odd(&path)),
            }
        }
        if long_name.is_some() || long_link.is_some() {
            return Err(format!(
                "{} ends with a tar long name and no entry after it, so it was not installed.",
                self.name
            ));
        }
        Ok(())
    }

    fn zip(&mut self, mut file: fs::File) -> Result<(), String> {
        // The zip crate reserves memory for the entries its end record declares (as many as the
        // file's size allows) and reads every central header before the count below.
        let (entries, directory, record, len) = declared(&mut file).map_err(|e| e.to_string())?;
        if entries > self.entries {
            return Err(self.too_many());
        }
        if directory > len || record > ZIP64_RECORD_LIMIT {
            return Err(format!(
                "{} is a damaged zip archive, so it was not installed.",
                self.name
            ));
        }
        file.rewind().map_err(|e| e.to_string())?;
        let mut archive = zip::ZipArchive::new(file).map_err(|e| e.to_string())?;
        if archive.len() as u64 > self.entries {
            return Err(self.too_many());
        }
        for i in 0..archive.len() {
            let mut entry = archive.by_index(i).map_err(|e| e.to_string())?;
            let name = entry.name().map_err(|e| e.to_string())?.into_owned();
            let path = self.inside(name.as_bytes(), entry.is_dir())?;
            self.count()?;
            let mode = entry.unix_mode();
            if entry.is_dir() {
                self.dir(&path)?;
            } else if entry.is_symlink() {
                let mut target = String::new();
                (&mut entry)
                    .take(LINK_LIMIT + 1)
                    .read_to_string(&mut target)
                    .map_err(|e| e.to_string())?;
                self.symbolic(path, target)?;
            } else {
                self.file(&path, &mut entry, mode)?;
            }
        }
        Ok(())
    }

    /// `name` as [`plain`] takes it, or why it is refused. The path it gives is checked again
    /// joined to the folder: nothing but plain names under it.
    fn inside(&self, name: &[u8], dir: bool) -> Result<PathBuf, String> {
        let refused = || {
            format!(
                "{} holds {:?}, which is not a plain path inside the folder it unpacks to, so it \
                 was not installed.",
                self.name,
                String::from_utf8_lossy(name)
            )
        };
        let path = plain(name, dir).ok_or_else(refused)?;
        let joined = self.to.join(&path);
        let under = joined.strip_prefix(self.to).map_err(|_| refused())?;
        match under
            .components()
            .all(|c| matches!(c, Component::Normal(_)))
        {
            true => Ok(path),
            false => Err(refused()),
        }
    }

    fn count(&mut self) -> Result<(), String> {
        self.entries = self.entries.checked_sub(1).ok_or_else(|| self.too_many())?;
        Ok(())
    }

    fn too_many(&self) -> String {
        format!(
            "{} holds more entries than any Horizon build, so it was not installed.",
            self.name
        )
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

    /// A symbolic link to make once every file is written; its target no longer than
    /// [`LINK_LIMIT`].
    fn symbolic(&mut self, path: PathBuf, target: String) -> Result<(), String> {
        if target.len() as u64 > LINK_LIMIT {
            return Err(format!(
                "{} holds a link, {}, whose target is longer than any path, so it was not \
                 installed.",
                self.name,
                path.display()
            ));
        }
        self.soft.push((path, PathBuf::from(target)));
        Ok(())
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

/// The most entries, the largest central directory and the largest ZIP64 end record size any end
/// record of zip `file` declares, and the file's length. Every record the zip crate may take
/// counts: each end record whose comment fits in the file, in the last 64 KiB and a little (the
/// longest comment, the record and the crate's own margin), and each ZIP64 end record its locator
/// may lead to, which the crate looks for from where the locator points up to the locator. A 32-bit
/// field at its largest value with a locator before the record says the ZIP64 record holds it. One
/// linear pass reads the tail, then the range from the lowest place a locator points to up to the
/// last locator.
fn declared(file: &mut fs::File) -> io::Result<(u64, u64, u64, u64)> {
    let le = |bytes: &[u8]| bytes.iter().rev().fold(0, |n, &b| n << 8 | u64::from(b));
    let len = file.seek(SeekFrom::End(0))?;
    // With the 20 bytes of a locator before the first record looked at.
    let start = len.saturating_sub((1 << 16) + 64 + 20);
    let mut tail = Vec::new();
    file.seek(SeekFrom::Start(start))?;
    file.read_to_end(&mut tail)?;
    let (mut most, mut zip64) = ((0, 0, 0), (u64::MAX, 0));
    for i in 0..tail.len().saturating_sub(21) {
        let (end, at) = (&tail[i..i + 22], start + i as u64);
        if end[..4] != END_RECORD || at + 22 + le(&end[20..22]) > len {
            continue;
        }
        let locator = i.checked_sub(20).map(|l| &tail[l..i]);
        let locator = locator.filter(|l| l[..4] == LOCATOR);
        let (entries, size) = (le(&end[10..12]), le(&end[12..16]));
        if !(locator.is_some() && entries == 0xFFFF) {
            most.0 = most.0.max(entries);
        }
        if !(locator.is_some() && size == 0xFFFF_FFFF) {
            most.1 = most.1.max(size);
        }
        if let Some(locator) = locator {
            zip64 = (zip64.0.min(le(&locator[8..16])), at - 20);
        }
    }
    each(file, zip64.0, zip64.1, ZIP64_END, 48, |record| {
        most.0 = most.0.max(le(&record[32..40]));
        most.1 = most.1.max(le(&record[40..48]));
        most.2 = most.2.max(le(&record[4..12]));
    })?;
    Ok((most.0, most.1, most.2, len))
}

/// Calls `found` with the `len` bytes at each `sig` that starts in `file` within `from..to`,
/// reading 64 KiB at a time. One that runs past the file's end is skipped.
fn each(
    file: &mut fs::File,
    from: u64,
    to: u64,
    sig: [u8; 4],
    len: usize,
    mut found: impl FnMut(&[u8]),
) -> io::Result<()> {
    let mut chunk = Vec::new();
    let mut at = from;
    while at < to {
        chunk.clear();
        file.seek(SeekFrom::Start(at))?;
        // `len - 1` bytes past `to`, so a record starting before it is whole.
        let want = (to - at).saturating_add(len as u64 - 1).min(1 << 16);
        (&mut *file).take(want).read_to_end(&mut chunk)?;
        if chunk.len() < len {
            break;
        }
        for record in chunk.windows(len).filter(|r| r[..4] == sig) {
            found(record);
        }
        at += (chunk.len() - len + 1) as u64;
    }
    Ok(())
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
