use super::*;
use std::io::Write;

/// One entry of a test archive. Names and link targets go into the header as raw bytes, so an
/// archive can hold what a careful writer refuses to write.
enum E<'a> {
    Dir(&'a str),
    File(&'a str, &'a [u8], u32),
    Sym(&'a str, &'a str),
    Hard(&'a str, &'a str),
    Fifo(&'a str),
    /// An extension entry (a GNU long name or link, PAX records) with its data.
    Ext(tar::EntryType, &'a [u8]),
    /// A header of a kind and name claiming `size` bytes, with none after it.
    Claims(tar::EntryType, &'a str, u64),
}

/// A PAX record: its length (itself included), the key and the value.
fn pax(key: &str, value: &str) -> Vec<u8> {
    let rest = format!(" {key}={value}\n");
    let mut length = rest.len() + 1;
    while format!("{length}").len() + rest.len() != length {
        length += 1;
    }
    format!("{length}{rest}").into_bytes()
}

fn tar_gz(dir: &Path, entries: &[E]) -> PathBuf {
    let path = dir.join(format!("{}.tar.gz", entries.len()));
    let gz = flate2::write::GzEncoder::new(
        fs::File::create(&path).unwrap(),
        flate2::Compression::fast(),
    );
    let mut builder = tar::Builder::new(gz);
    for entry in entries {
        let mut header = tar::Header::new_old();
        if let E::Claims(kind, name, size) = *entry {
            header.as_old_mut().name[..name.len()].copy_from_slice(name.as_bytes());
            header.set_entry_type(kind);
            header.set_size(size);
            header.set_cksum();
            builder.get_mut().write_all(header.as_bytes()).unwrap();
            continue;
        }
        let (name, link, kind, body, mode): (&str, &str, _, &[u8], u32) = match *entry {
            E::Dir(name) => (name, "", tar::EntryType::Directory, b"", 0o755),
            E::File(name, body, mode) => (name, "", tar::EntryType::Regular, body, mode),
            E::Sym(name, to) => (name, to, tar::EntryType::Symlink, b"", 0o777),
            E::Hard(name, to) => (name, to, tar::EntryType::Link, b"", 0o644),
            E::Fifo(name) => (name, "", tar::EntryType::Fifo, b"", 0o644),
            E::Ext(kind, body) => ("././@LongLink", "", kind, body, 0o644),
            E::Claims(..) => unreachable!(),
        };
        let old = header.as_old_mut();
        old.name[..name.len()].copy_from_slice(name.as_bytes());
        old.linkname[..link.len()].copy_from_slice(link.as_bytes());
        header.set_entry_type(kind);
        header.set_size(body.len() as u64);
        header.set_mode(mode);
        header.set_cksum();
        builder.append(&header, body).unwrap();
    }
    builder.into_inner().unwrap().finish().unwrap();
    path
}

/// A zip of `(name, body)` files; a body of `None` is a symbolic link to the name after `->`.
fn zip(dir: &Path, files: &[(&str, &[u8])], links: &[(&str, &str)]) -> PathBuf {
    let path = dir.join(format!("{}-{}.zip", files.len(), links.len()));
    let mut writer = zip::ZipWriter::new(fs::File::create(&path).unwrap());
    let options = zip::write::SimpleFileOptions::default().unix_permissions(0o755);
    for (name, body) in files {
        writer.start_file(*name, options).unwrap();
        writer.write_all(body).unwrap();
    }
    for (name, to) in links {
        writer.add_symlink(*name, *to, options).unwrap();
    }
    writer.finish().unwrap();
    path
}

fn limits() -> Limits {
    Limits {
        bytes: 1 << 20,
        entries: 100,
    }
}

/// `archive` unpacked into a new folder of `dir`, with `limits`.
fn unpacked(dir: &Path, archive: &Path, limits: &Limits) -> (PathBuf, Result<(), String>) {
    let to = tempfile::tempdir_in(dir).unwrap().keep();
    let name = archive.file_name().unwrap().to_string_lossy().into_owned();
    let result = unpack_within(archive, &name, &to, limits);
    (to, result)
}

#[test]
fn a_build_unpacks_whole_with_its_modes_and_links_inside() {
    let dir = tempfile::tempdir().unwrap();
    let mut entries = vec![
        E::Dir("horizon"),
        E::File("horizon/horizon-client", b"program", 0o755),
        E::File("horizon/assets/a.txt", b"text", 0o644),
        E::Hard("horizon/copy.txt", "horizon/assets/a.txt"),
    ];
    if cfg!(unix) {
        entries.push(E::Sym("horizon/current", "assets"));
        entries.push(E::Sym("horizon/assets/again.txt", "../current/a.txt"));
    }
    let (to, result) = unpacked(dir.path(), &tar_gz(dir.path(), &entries), &limits());
    result.unwrap();
    assert_eq!(
        fs::read(to.join("horizon/horizon-client")).unwrap(),
        b"program"
    );
    assert_eq!(fs::read(to.join("horizon/copy.txt")).unwrap(), b"text");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = fs::metadata(to.join("horizon/horizon-client"))
            .unwrap()
            .permissions()
            .mode();
        assert_eq!(mode & 0o777, 0o755);
        assert_eq!(
            fs::read(to.join("horizon/assets/again.txt")).unwrap(),
            b"text"
        );
        assert_eq!(
            fs::read_link(to.join("horizon/current")).unwrap(),
            Path::new("assets")
        );
    }
    let archive = zip(
        dir.path(),
        &[
            ("horizon/horizon-client.exe", b"program"),
            ("horizon/a/b.txt", b"b"),
        ],
        &[],
    );
    let (to, result) = unpacked(dir.path(), &archive, &limits());
    result.unwrap();
    assert_eq!(fs::read(to.join("horizon/a/b.txt")).unwrap(), b"b");
}

#[test]
fn a_path_out_of_the_folder_is_refused() {
    let dir = tempfile::tempdir().unwrap();
    for name in ["../evil", "a/../../evil", "/evil"] {
        let archive = tar_gz(dir.path(), &[E::File(name, b"x", 0o644)]);
        let (_, result) = unpacked(dir.path(), &archive, &limits());
        assert!(
            result
                .as_ref()
                .is_err_and(|e| e.contains("not a plain path")),
            "{name}: {result:?}"
        );
    }
    let archive = zip(dir.path(), &[("../evil", b"x")], &[]);
    let (_, result) = unpacked(dir.path(), &archive, &limits());
    assert!(
        result
            .as_ref()
            .is_err_and(|e| e.contains("not a plain path")),
        "zip: {result:?}"
    );
    assert!(!dir.path().join("evil").exists());
}

/// A name some OS reads as other than a plain name in the folder is refused on every OS: a drive
/// (`a/C:x`, read on Windows as `x` in drive C's current folder), a share, `..` between
/// backslashes, a device, a trailing dot or space Windows drops, a character Windows forbids.
#[test]
fn a_name_not_plain_on_every_os_is_refused() {
    let dir = tempfile::tempdir().unwrap();
    // Where `a/C:x` would land on Windows, if it were joined to the folder as a path.
    let by_drive = std::env::current_dir().unwrap().join("escaped-by-drive");
    let names = [
        "a/C:escaped-by-drive",
        "C:\\x",
        "C:x",
        "\\\\server\\share\\x",
        "a\\..\\..\\x",
        "CON.txt",
        "nul",
        "a/com1.log",
        "CON .txt",
        "a/b.",
        "a/b ",
        "a/<b>",
        "a/b|c",
        "a/b?",
        "./a",
        "a//b",
        "a/./b",
    ];
    for name in names {
        let archive = tar_gz(dir.path(), &[E::File(name, b"x", 0o644)]);
        let (to, result) = unpacked(dir.path(), &archive, &limits());
        let escaped = by_drive.exists();
        let _ = fs::remove_file(&by_drive);
        assert!(!escaped, "{name} was written outside the folder");
        assert!(
            result
                .as_ref()
                .is_err_and(|e| e.contains("not a plain path")),
            "tar {name}: {result:?}"
        );
        assert_eq!(fs::read_dir(&to).unwrap().count(), 0, "tar {name}");
        let archive = zip(dir.path(), &[(name, b"x")], &[]);
        // The zip holds the name as written, not one its writer made plain.
        let held = zip::ZipArchive::new(fs::File::open(&archive).unwrap()).unwrap();
        let held: Vec<_> = held.file_names().map(|n| n.unwrap().into_owned()).collect();
        assert_eq!(held, [name]);
        let (to, result) = unpacked(dir.path(), &archive, &limits());
        let escaped = by_drive.exists();
        let _ = fs::remove_file(&by_drive);
        assert!(!escaped, "zip {name} was written outside the folder");
        assert!(
            result
                .as_ref()
                .is_err_and(|e| e.contains("not a plain path")),
            "zip {name}: {result:?}"
        );
        assert_eq!(fs::read_dir(&to).unwrap().count(), 0, "zip {name}");
    }
    // A hard link's source is a name like any other.
    let archive = tar_gz(
        dir.path(),
        &[E::File("a", b"x", 0o644), E::Hard("b", "CON.txt")],
    );
    let (_, result) = unpacked(dir.path(), &archive, &limits());
    assert!(
        result
            .as_ref()
            .is_err_and(|e| e.contains("not a plain path")),
        "hard link: {result:?}"
    );
    // A folder's name may end in one `/`, as every build's do; nothing else may.
    let archive = tar_gz(dir.path(), &[E::Dir("top/"), E::File("top/a", b"x", 0o644)]);
    let (to, result) = unpacked(dir.path(), &archive, &limits());
    result.unwrap();
    assert_eq!(fs::read(to.join("top/a")).unwrap(), b"x");
    let archive = tar_gz(dir.path(), &[E::File("top/a/", b"x", 0o644)]);
    let (_, result) = unpacked(dir.path(), &archive, &limits());
    assert!(result.is_err(), "a file named as a folder: {result:?}");
}

/// A tar's metadata counts against its limits as its files do: every extension header is an
/// entry, one larger than any name needs is refused before it is read, and the whole stream read
/// is bounded, so neither memory nor time grows with what the archive claims.
#[test]
fn tar_metadata_is_bounded() {
    use tar::EntryType::{Directory, GNULongLink, GNULongName, XGlobalHeader, XHeader};
    let dir = tempfile::tempdir().unwrap();
    let refused = |entries: &[E], why: &str| {
        let (to, result) = unpacked(dir.path(), &tar_gz(dir.path(), entries), &limits());
        assert!(
            result.as_ref().is_err_and(|e| e.contains(why)),
            "{why}: {result:?}"
        );
        assert_eq!(fs::read_dir(&to).unwrap().count(), 0, "{why}");
    };
    // A long name of 1 GiB, with nothing after its header.
    refused(
        &[E::Claims(GNULongName, "././@LongLink", 1 << 30)],
        "a tar extension entry of 1073741824 bytes",
    );
    refused(
        &[E::Claims(XHeader, "pax", 1 << 30)],
        "a tar extension entry of 1073741824 bytes",
    );
    // A folder claiming 1 GiB of data.
    refused(&[E::Claims(Directory, "d", 1 << 30)], "neither a file");
    // Global records, long names and long links, each an entry.
    let global = pax("comment", "x");
    for kind in [XGlobalHeader, GNULongName, GNULongLink] {
        let flood: Vec<E> = (0..101).map(|_| E::Ext(kind, &global)).collect();
        refused(&flood, "more entries");
    }
    // Within the entries and each within the size an extension may have: 3 MiB of records in all,
    // far past what a 1 MiB archive of 100 entries holds.
    let record = pax("comment", &"x".repeat(60 << 10));
    let mut flood: Vec<E> = (0..50).map(|_| E::Ext(XHeader, &record)).collect();
    flood.push(E::File("a", b"x", 0o644));
    refused(&flood, "longer than any Horizon build's archive");
    // A record that changes how the stream is read.
    let size = pax("size", "1");
    refused(
        &[E::Ext(XHeader, &size), E::File("a", b"x", 0o644)],
        "PAX record \"size\"",
    );
    let path = pax("path", "a");
    refused(
        &[E::Ext(XGlobalHeader, &path), E::File("b", b"x", 0o644)],
        "PAX record \"path\"",
    );
    refused(&[E::Ext(GNULongName, b"a\0")], "no entry after it");
    // Long names and links as builds have them are applied to the entry after them.
    let long = format!("top/{}", "n".repeat(150));
    let pax_path = pax("path", &format!("{long}-pax"));
    let mut long_link = long.clone().into_bytes();
    long_link.push(0);
    let mut long_name = format!("{long}-copy").into_bytes();
    long_name.push(0);
    let entries = [
        E::Ext(GNULongName, &long_link),
        E::File("ignored", b"long", 0o644),
        E::Ext(XHeader, &pax_path),
        E::File("ignored too", b"pax", 0o644),
        E::Ext(GNULongName, &long_name),
        E::Ext(GNULongLink, &long_link),
        E::Hard("ignored", "ignored"),
    ];
    let (to, result) = unpacked(dir.path(), &tar_gz(dir.path(), &entries), &limits());
    result.unwrap();
    assert_eq!(fs::read(to.join(&long)).unwrap(), b"long");
    assert_eq!(fs::read(to.join(format!("{long}-pax"))).unwrap(), b"pax");
    assert_eq!(fs::read(to.join(format!("{long}-copy"))).unwrap(), b"long");
    assert!(!to.join("ignored").exists() && !to.join("ignored too").exists());
}

#[cfg(unix)]
#[test]
fn a_link_leading_out_of_the_folder_is_refused() {
    let dir = tempfile::tempdir().unwrap();
    let cases: Vec<(&str, Vec<E>)> = vec![
        ("absolute", vec![E::Sym("horizon-client", "/bin/sh")]),
        ("up", vec![E::Sym("horizon-client", "../outside")]),
        // Each link alone resolves inside; together l1 leads to the folder's parent.
        (
            "chain",
            vec![
                E::Dir("a/b"),
                E::Sym("a/b/l2", "../.."),
                E::Sym("a/b/l1", "l2/.."),
            ],
        ),
        ("dangling", vec![E::Sym("horizon-client", "nothing-here")]),
        (
            "through a link",
            vec![E::Sym("a", ".."), E::Sym("a/b", "x")],
        ),
        ("hard, up", vec![E::Hard("horizon-client", "../outside")]),
        // Inside the unpacked folder, but out of the top folder the install renames into place:
        // there `..` is the folder of every version.
        (
            "above the top folder",
            vec![E::File("top/b", b"b", 0o644), E::Sym("top/a", "../top/b")],
        ),
        (
            "above the top folder, by a chain",
            vec![
                E::File("top/b", b"b", 0o644),
                E::Dir("top/x"),
                E::Sym("top/x/l2", ".."),
                E::Sym("top/l1", "x/l2/../top/b"),
            ],
        ),
    ];
    fs::write(dir.path().join("outside"), b"not the game's").unwrap();
    for (case, entries) in cases {
        let (_, result) = unpacked(dir.path(), &tar_gz(dir.path(), &entries), &limits());
        assert!(result.is_err(), "{case}: {result:?}");
    }
    let archive = zip(
        dir.path(),
        &[("horizon-client", b"x")],
        &[("lib", "/usr/lib")],
    );
    let (_, result) = unpacked(dir.path(), &archive, &limits());
    assert!(
        result.as_ref().is_err_and(|e| e.contains("a link")),
        "zip: {result:?}"
    );
    assert_eq!(
        fs::read(dir.path().join("outside")).unwrap(),
        b"not the game's"
    );
}

#[test]
fn an_archive_past_its_limits_is_refused() {
    let dir = tempfile::tempdir().unwrap();
    let small = Limits {
        bytes: 10,
        entries: 100,
    };
    let archive = tar_gz(
        dir.path(),
        &[
            E::File("a", b"0123456789", 0o644),
            E::File("b", b"!", 0o644),
        ],
    );
    let (_, result) = unpacked(dir.path(), &archive, &small);
    assert!(
        result
            .as_ref()
            .is_err_and(|e| e.contains("more than any Horizon build")),
        "{result:?}"
    );
    // A hard link's copy counts as well.
    let archive = tar_gz(
        dir.path(),
        &[E::File("a", b"012345", 0o644), E::Hard("b", "a")],
    );
    let (_, result) = unpacked(dir.path(), &archive, &small);
    assert!(result.is_err(), "hard link copy: {result:?}");
    let archive = zip(dir.path(), &[("a", b"0123456789!")], &[]);
    let (_, result) = unpacked(dir.path(), &archive, &small);
    assert!(result.is_err(), "zip: {result:?}");
    // A link target longer than any path, which the zip crate's extraction refused too.
    let long = "t/".repeat(2049);
    let mut long_link = long.clone().into_bytes();
    long_link.push(0);
    let tar = tar_gz(
        dir.path(),
        &[
            E::Ext(tar::EntryType::GNULongLink, &long_link),
            E::Sym("link", "x"),
        ],
    );
    for archive in [tar, zip(dir.path(), &[], &[("link", &long)])] {
        let (_, result) = unpacked(dir.path(), &archive, &limits());
        assert!(
            result
                .as_ref()
                .is_err_and(|e| e.contains("longer than any path")),
            "{result:?}"
        );
    }
    let few = Limits {
        bytes: 1 << 20,
        entries: 2,
    };
    let archive = tar_gz(
        dir.path(),
        &[
            E::Dir("d"),
            E::File("d/a", b"", 0o644),
            E::File("d/b", b"", 0o644),
        ],
    );
    let (_, result) = unpacked(dir.path(), &archive, &few);
    assert!(
        result.as_ref().is_err_and(|e| e.contains("more entries")),
        "{result:?}"
    );
    // Every build so far is far below the limits built in.
    const { assert!(LIMITS.bytes >= (16 * 216) << 20 && LIMITS.entries >= 16 * 2775) };
}

/// A zip end record declaring `entries` and a central directory of `size` bytes at `offset`.
fn end_record(entries: u16, size: u32, offset: u32) -> Vec<u8> {
    let mut end = END_RECORD.to_vec();
    end.extend([0; 4]);
    end.extend(entries.to_le_bytes());
    end.extend(entries.to_le_bytes());
    end.extend(size.to_le_bytes());
    end.extend(offset.to_le_bytes());
    end.extend([0, 0]);
    end
}

/// Room for `entries` central headers (46 bytes each), the first one's signature at the start so
/// the zip crate takes the record, and an end record declaring them in `size` bytes there.
fn zip32(entries: u16, size: u32) -> Vec<u8> {
    let mut file = b"PK".to_vec();
    file.resize(46 * usize::from(entries), 0);
    file.extend(end_record(entries, size, 0));
    file
}

/// A ZIP64 end record at `at` declaring `entries` in a central directory of `[size, offset]`,
/// with `sector` bytes of extensible data; its locator, pointing at the record (or at the file's
/// start, so the zip crate looks for it from there); and an end record leaving the counts to it.
fn zip64_end(at: u64, entries: u64, directory: [u64; 2], sector: u64, pointed: bool) -> Vec<u8> {
    let mut end = ZIP64_END.to_vec();
    end.extend((44 + sector).to_le_bytes());
    end.extend([45, 0, 45, 0, 0, 0, 0, 0, 0, 0, 0, 0]);
    end.extend(entries.to_le_bytes());
    end.extend(entries.to_le_bytes());
    end.extend(directory.map(u64::to_le_bytes).concat());
    end.resize(end.len() + sector as usize, 0);
    end.extend(LOCATOR);
    end.extend([0; 4]);
    end.extend(if pointed { at } else { 0 }.to_le_bytes());
    end.extend(1u32.to_le_bytes());
    end.extend(end_record(0xFFFF, 0xFFFF_FFFF, 0xFFFF_FFFF));
    end
}

/// Room for `entries` central headers (46 bytes each, as the zip crate requires), then
/// [`zip64_end`] declaring them.
fn zip64(entries: u64, pointed: bool, sector: u64) -> Vec<u8> {
    let mut file = vec![0; 46 * entries as usize];
    file.extend(zip64_end(
        file.len() as u64,
        entries,
        [0, 0],
        sector,
        pointed,
    ));
    file
}

/// A real zip of `files` empty files `f0`, `f1`... whose end record leaves its counts to a ZIP64
/// end record, as a writer's does past 65,535 entries.
fn real_zip64(files: u64) -> Vec<u8> {
    let mut writer = zip::ZipWriter::new(io::Cursor::new(Vec::new()));
    for i in 0..files {
        let options = zip::write::SimpleFileOptions::default();
        writer.start_file(format!("f{i}"), options).unwrap();
    }
    let mut file = writer.finish().unwrap().into_inner();
    let end = file.split_off(file.len() - 22);
    let field = |at: usize| u64::from(u32::from_le_bytes(end[at..at + 4].try_into().unwrap()));
    file.extend(zip64_end(
        file.len() as u64,
        files,
        [field(12), field(16)],
        0,
        true,
    ));
    file
}

#[test]
fn a_zip_declaring_more_than_its_limits_is_refused_before_it_is_read() {
    let dir = tempfile::tempdir().unwrap();
    // limits() allows 100 entries. The last end record fails in the zip crate, which then takes
    // the one before it.
    let earlier = [zip64(101, true, 0), end_record(1, 0, 0)].concat();
    let cases = [
        ("end", zip32(101, 46 * 101), Some("more entries")),
        ("zip64", zip64(101, true, 0), Some("more entries")),
        ("zip64-moved", zip64(101, false, 0), Some("more entries")),
        ("zip64-earlier", earlier, Some("more entries")),
        ("directory", zip32(1, 1 << 20), Some("damaged")),
        ("zip64-sector", zip64(1, true, 8 << 10), Some("damaged")),
        // Unpacks whole.
        ("zip64-within", real_zip64(100), None),
    ];
    let wrong: Vec<_> = cases
        .into_iter()
        .filter_map(|(name, bytes, refusal)| {
            let archive = dir.path().join(format!("{name}.zip"));
            fs::write(&archive, bytes).unwrap();
            let (to, result) = unpacked(dir.path(), &archive, &limits());
            let right = match (refusal, &result) {
                (Some(why), Err(error)) => error.contains(why),
                (None, Ok(())) => (0..100).all(|i| to.join(format!("f{i}")).is_file()),
                _ => false,
            };
            (!right).then(|| format!("{name}: {result:?}"))
        })
        .collect();
    assert!(wrong.is_empty(), "{wrong:#?}");
}

#[test]
fn an_entry_of_another_kind_is_refused() {
    let dir = tempfile::tempdir().unwrap();
    let archive = tar_gz(dir.path(), &[E::Fifo("pipe")]);
    let (_, result) = unpacked(dir.path(), &archive, &limits());
    assert!(
        result.as_ref().is_err_and(|e| e.contains("neither a file")),
        "{result:?}"
    );
}
