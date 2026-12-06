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
        let (name, link, kind, body, mode): (&str, &str, _, &[u8], u32) = match *entry {
            E::Dir(name) => (name, "", tar::EntryType::Directory, b"", 0o755),
            E::File(name, body, mode) => (name, "", tar::EntryType::Regular, body, mode),
            E::Sym(name, to) => (name, to, tar::EntryType::Symlink, b"", 0o777),
            E::Hard(name, to) => (name, to, tar::EntryType::Link, b"", 0o644),
            E::Fifo(name) => (name, "", tar::EntryType::Fifo, b"", 0o644),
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
            result.as_ref().is_err_and(|e| e.contains("a path outside")),
            "{name}: {result:?}"
        );
    }
    let archive = zip(dir.path(), &[("../evil", b"x")], &[]);
    let (_, result) = unpacked(dir.path(), &archive, &limits());
    assert!(
        result.as_ref().is_err_and(|e| e.contains("a path outside")),
        "zip: {result:?}"
    );
    assert!(!dir.path().join("evil").exists());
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
    const { assert!(LIMITS.bytes >= (16 * 216) << 20 && LIMITS.entries >= 16 * 2512) };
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
