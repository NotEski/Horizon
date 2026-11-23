//! `.hpack`, a Horizon modpack (docs/modding/src/reference/registry-index.md): registry mods
//! played together as a profile. A zip holding `horizon-modpack.toml`, which
//! names each mod by id, version and SHA-256 (the files themselves come from
//! the registry), and optionally `overrides/`: settings and resource packs
//! copied into the profile's game folder.
use crate::manifest::STORAGE_DIR;
use serde::Deserialize;
use std::{
    io::Read,
    path::{Path, PathBuf},
};

/// The manifest's file name in a `.hpack`.
pub const MANIFEST: &str = "horizon-modpack.toml";
/// The manifest formats this build reads.
pub const FORMAT: u32 = 1;
const OVERRIDES: &str = "overrides/";
/// Bytes per override file and in all, unpacked.
const MAX_OVERRIDE: u64 = 64 << 20;
const MAX_OVERRIDES: u64 = 256 << 20;
/// The settings files an override may replace.
const SETTINGS: [&str; 3] = ["options.txt", "horizon-graphics.txt", "horizon-extras.txt"];

#[derive(Clone, Debug, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Manifest {
    pub format: u32,
    /// `[a-z0-9_]{1,64}`: its profile's folder.
    pub id: String,
    pub name: String,
    pub version: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub authors: Vec<String>,
    /// The Minecraft version it is for.
    pub game: String,
    #[serde(default)]
    pub mods: Vec<PackMod>,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct PackMod {
    pub id: String,
    pub version: String,
    pub sha256: String,
    /// Turned on in the profile (`horizon-mods.txt`).
    #[serde(default = "on")]
    pub on: bool,
}

fn on() -> bool {
    true
}

#[cfg(feature = "index")]
impl PackMod {
    pub fn requirement(&self) -> crate::index::Requirement {
        crate::index::Requirement {
            id: self.id.clone(),
            version: self.version.clone(),
            sha256: self.sha256.clone(),
        }
    }
}

impl Manifest {
    pub fn parse(text: &str) -> Result<Manifest, String> {
        let m: Manifest = toml::from_str(text).map_err(|e| format!("{MANIFEST}: {e}"))?;
        if m.format != FORMAT {
            return Err(format!(
                "{MANIFEST}: format {}; this Horizon reads {FORMAT}",
                m.format
            ));
        }
        let id_ok = |id: &str| {
            (1..=64).contains(&id.len())
                && id
                    .bytes()
                    .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
        };
        if !id_ok(&m.id) {
            return Err(format!(
                "{MANIFEST}: id {:?} is not [a-z0-9_]{{1,64}}",
                m.id
            ));
        }
        for (i, pm) in m.mods.iter().enumerate() {
            let hex = pm.sha256.len() == 64
                && pm
                    .sha256
                    .bytes()
                    .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b));
            if !id_ok(&pm.id) || !hex || pm.version.is_empty() {
                return Err(format!(
                    "{MANIFEST}: mod {:?} needs an id, a version and a lowercase hex sha256",
                    pm.id
                ));
            }
            if m.mods[..i].iter().any(|other| other.id == pm.id) {
                return Err(format!("{MANIFEST}: mod {} is listed twice", pm.id));
            }
        }
        Ok(m)
    }
}

/// A `.hpack` as read from disk: its manifest and its override files, by
/// path under `overrides/`.
#[derive(Debug)]
pub struct Modpack {
    pub manifest: Manifest,
    pub overrides: Vec<String>,
}

impl Modpack {
    pub fn read(path: &Path) -> Result<Modpack, String> {
        let file = std::fs::File::open(path).map_err(|e| format!("{}: {e}", path.display()))?;
        let mut zip = zip::ZipArchive::new(file).map_err(|e| e.to_string())?;
        let mut text = String::new();
        zip.by_name(MANIFEST)
            .map_err(|_| format!("{MANIFEST}: missing"))?
            .take(1 << 20)
            .read_to_string(&mut text)
            .map_err(|e| format!("{MANIFEST}: {e}"))?;
        let manifest = Manifest::parse(&text)?;
        let (mut overrides, mut total) = (Vec::new(), 0u64);
        for i in 0..zip.len() {
            let entry = zip.by_index_raw(i).map_err(|e| e.to_string())?;
            let name = entry.name().map_err(|e| e.to_string())?.into_owned();
            if name == MANIFEST || entry.is_dir() {
                continue;
            }
            let Some(rest) = name.strip_prefix(OVERRIDES) else {
                return Err(format!(
                    "{name}: a modpack holds only {MANIFEST} and overrides/"
                ));
            };
            check_override(rest, &manifest)?;
            if entry.size() > MAX_OVERRIDE {
                return Err(format!("{name} is over {} MiB", MAX_OVERRIDE >> 20));
            }
            total += entry.size();
            overrides.push(rest.to_owned());
        }
        if total > MAX_OVERRIDES {
            return Err(format!("overrides are over {} MiB", MAX_OVERRIDES >> 20));
        }
        overrides.sort();
        // A path that is both a file and the folder of another entry cannot be installed; refused
        // here so staging never creates folders for a pack that fails on it.
        for name in &overrides {
            for (at, _) in name.match_indices('/') {
                if overrides
                    .binary_search_by(|o| o.as_str().cmp(&name[..at]))
                    .is_ok()
                {
                    return Err(format!(
                        "overrides/{} is a file and a folder of overrides/{name}",
                        &name[..at]
                    ));
                }
            }
        }
        Ok(Modpack {
            manifest,
            overrides,
        })
    }

    /// Writes the overrides of the pack at `path` into the game folder
    /// `home`, each checked again.
    pub fn extract_overrides(path: &Path, home: &Path) -> Result<Vec<PathBuf>, String> {
        let pack = Modpack::read(path)?;
        let file = std::fs::File::open(path).map_err(|e| format!("{}: {e}", path.display()))?;
        let mut zip = zip::ZipArchive::new(file).map_err(|e| e.to_string())?;
        // Each override is staged next to its target and renamed into place
        // only once every entry went through, so a failure leaves the
        // player's existing files as they were.
        let mut staged: Vec<(PathBuf, PathBuf)> = Vec::new();
        let mut total = 0u64;
        for name in &pack.overrides {
            // A zip's declared sizes are the pack's own claim, so the limits
            // are counted again on the bytes actually inflated.
            match Self::extract_one(&mut zip, name, home, &mut total) {
                Ok(pair) => staged.push(pair),
                Err(e) => {
                    for (temp, _) in &staged {
                        let _ = std::fs::remove_file(temp);
                    }
                    return Err(e);
                }
            }
        }
        Self::commit(&staged)
    }

    /// Moves the staged files into place. Every existing target is checked before anything moves
    /// (a folder, a symlink, a read-only file or unreadable metadata fails the whole call). A target
    /// that exists is then set aside, not overwritten, until every file is in: a failure puts the
    /// earlier ones back and removes the files it created. When a restore itself fails, the error
    /// names the backup that still holds the original so a retry or the player can recover it.
    fn commit(staged: &[(PathBuf, PathBuf)]) -> Result<Vec<PathBuf>, String> {
        let drop_staged = |from: usize| {
            for (temp, _) in &staged[from..] {
                let _ = std::fs::remove_file(temp);
            }
        };
        for (_, target) in staged {
            if let Err(e) = check_replaceable(target) {
                drop_staged(0);
                return Err(e);
            }
        }
        // For each committed file: where its original went, `None` when there was none.
        let mut done: Vec<(&Path, Option<PathBuf>)> = Vec::new();
        let mut failure = None;
        for (i, (temp, target)) in staged.iter().enumerate() {
            let step = (|| {
                // The replacement keeps the access the player gave the file it replaces.
                if let Ok(meta) = std::fs::symlink_metadata(target) {
                    std::fs::set_permissions(temp, meta.permissions())
                        .map_err(|e| format!("{}: {e}", temp.display()))?;
                }
                let kept = if std::fs::symlink_metadata(target).is_ok() {
                    let old = reserve_sibling(target, "hpack-old")?;
                    if let Err(e) = std::fs::rename(target, &old) {
                        let _ = std::fs::remove_file(&old);
                        return Err(format!("{}: {e}", target.display()));
                    }
                    Some(old)
                } else {
                    None
                };
                match std::fs::rename(temp, target) {
                    Ok(()) => {
                        done.push((target, kept));
                        Ok(())
                    }
                    Err(e) => {
                        let mut msg = format!("{}: {e}", target.display());
                        if let Some(old) = &kept
                            && let Err(r) = std::fs::rename(old, target)
                        {
                            msg.push_str(&format!(
                                "; its original is kept at {} ({r})",
                                old.display()
                            ));
                        }
                        Err(msg)
                    }
                }
            })();
            if let Err(e) = step {
                drop_staged(i);
                failure = Some(e);
                break;
            }
        }
        if let Some(mut e) = failure {
            for (target, kept) in done.iter().rev() {
                match kept {
                    Some(old) => {
                        if let Err(r) = std::fs::rename(old, target) {
                            e.push_str(&format!(
                                "; could not restore {}: its original is kept at {} ({r})",
                                target.display(),
                                old.display()
                            ));
                        }
                    }
                    None => {
                        if let Err(r) = std::fs::remove_file(target) {
                            e.push_str(&format!(
                                "; could not remove the new {} ({r})",
                                target.display()
                            ));
                        }
                    }
                }
            }
            return Err(e);
        }
        for (_, kept) in &done {
            if let Some(old) = kept {
                let _ = std::fs::remove_file(old);
            }
        }
        Ok(done
            .iter()
            .map(|(target, _)| target.to_path_buf())
            .collect())
    }

    /// Inflates one override to a temporary file beside its target and returns
    /// `(temporary, target)`.
    fn extract_one(
        zip: &mut zip::ZipArchive<std::fs::File>,
        name: &str,
        home: &Path,
        total: &mut u64,
    ) -> Result<(PathBuf, PathBuf), String> {
        let mut entry = zip
            .by_name(&format!("{OVERRIDES}{name}"))
            .map_err(|e| format!("{name}: {e}"))?;
        let target = home.join(name);
        if let Some(dir) = target.parent() {
            std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
        }
        // A leading dot is never a valid override part (`check_override`), so
        // these names cannot be another override's.
        // `create_new` never empties a file that was already there under the staging name.
        let (temp, mut out) = create_sibling(&target, "hpack-new")?;
        let copied = match std::io::copy(&mut (&mut entry).take(MAX_OVERRIDE + 1), &mut out) {
            Ok(copied) => copied,
            Err(e) => {
                let _ = std::fs::remove_file(&temp);
                return Err(format!("{}: {e}", target.display()));
            }
        };
        *total += copied;
        if copied > MAX_OVERRIDE || *total > MAX_OVERRIDES {
            let _ = std::fs::remove_file(&temp);
            return Err(if copied > MAX_OVERRIDE {
                format!("{name} is over {} MiB", MAX_OVERRIDE >> 20)
            } else {
                format!("overrides are over {} MiB", MAX_OVERRIDES >> 20)
            });
        }
        Ok((temp, target))
    }
}

/// A target that may be replaced: absent, or a plain writable file. A folder, a symlink, a
/// read-only file or a metadata error is refused, so nothing is replaced on a path the commit
/// could not put back.
fn check_replaceable(target: &Path) -> Result<(), String> {
    match std::fs::symlink_metadata(target) {
        Ok(m) if m.is_dir() => Err(format!("{}: is a folder", target.display())),
        Ok(m) if m.file_type().is_symlink() => {
            Err(format!("{}: is a symbolic link", target.display()))
        }
        Ok(m) if m.permissions().readonly() => Err(format!("{}: is read-only", target.display())),
        Ok(_) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(format!("{}: {e}", target.display())),
    }
}

/// Creates a new, empty file `.<suffix>-<n>` in the folder of `target` under the first free
/// number, and returns its path and handle. The name does not depend on the target's own name, so
/// it stays short, and `create_new` means no file that was already there is ever touched.
fn create_sibling(target: &Path, suffix: &str) -> Result<(PathBuf, std::fs::File), String> {
    for n in 0..10_000 {
        let path = target.with_file_name(format!(".{suffix}-{n}"));
        match std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&path)
        {
            Ok(file) => return Ok((path, file)),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
            Err(e) => return Err(format!("{}: {e}", path.display())),
        }
    }
    Err(format!(
        "{}: no free staging name beside it",
        target.display()
    ))
}

/// Like [`create_sibling`], keeping only the reserved path (the empty file is replaced by the
/// rename that fills it).
fn reserve_sibling(target: &Path, suffix: &str) -> Result<PathBuf, String> {
    create_sibling(target, suffix).map(|(path, _)| path)
}

/// An override's path under `overrides/`: a settings file, a resource pack
/// zip, or the stored settings of one of the pack's mods. Plain parts only.
fn check_override(path: &str, manifest: &Manifest) -> Result<(), String> {
    let bad = || {
        format!(
            "overrides/{path}: only {}, resourcepacks/<name>.zip and horizon-mods/{STORAGE_DIR}/<a listed mod>/ may be overridden",
            SETTINGS.join(", ")
        )
    };
    let parts: Vec<&str> = path.split('/').collect();
    let plain = |p: &&str| {
        !p.is_empty()
            && !p.starts_with('.')
            && p.bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"._-+ ".contains(&b))
    };
    let ok = match parts.as_slice() {
        [file] => SETTINGS.contains(file),
        ["resourcepacks", name] => plain(name) && name.ends_with(".zip"),
        ["horizon-mods", dir, id, rest @ ..] => {
            *dir == STORAGE_DIR
                && manifest.mods.iter().any(|m| m.id == *id)
                && !rest.is_empty()
                && rest.iter().all(plain)
        }
        _ => false,
    };
    if ok { Ok(()) } else { Err(bad()) }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    const PACK: &str = r#"
format = 1
id = "cozy"
name = "Cozy"
version = "1.0.0"
game = "26.3"
[[mods]]
id = "coords_hud"
version = "0.1.0"
sha256 = "0000000000000000000000000000000000000000000000000000000000000000"
"#;

    fn write_pack(dir: &Path, manifest: &str, files: &[(&str, &[u8])]) -> PathBuf {
        let path = dir.join("cozy.hpack");
        let mut zip = zip::ZipWriter::new(std::fs::File::create(&path).unwrap());
        let options = zip::write::SimpleFileOptions::default();
        zip.start_file(MANIFEST, options).unwrap();
        zip.write_all(manifest.as_bytes()).unwrap();
        for (name, bytes) in files {
            zip.start_file(*name, options).unwrap();
            zip.write_all(bytes).unwrap();
        }
        zip.finish().unwrap();
        path
    }

    fn scratch(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("horizon-hpack-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn reads_a_pack_and_writes_its_overrides() {
        let dir = scratch("read");
        let storage = format!("overrides/horizon-mods/{STORAGE_DIR}/coords_hud/corner.txt");
        let path = write_pack(
            &dir,
            PACK,
            &[
                ("overrides/options.txt", b"renderDistance:8\n"),
                ("overrides/resourcepacks/Cozy Look.zip", b"zip"),
                (&storage, b"top-left"),
            ],
        );
        let pack = Modpack::read(&path).unwrap();
        assert_eq!(pack.manifest.mods[0].id, "coords_hud");
        assert!(pack.manifest.mods[0].on);
        assert_eq!(pack.overrides.len(), 3);
        let home = dir.join("home");
        Modpack::extract_overrides(&path, &home).unwrap();
        let options = std::fs::read_to_string(home.join("options.txt")).unwrap();
        assert_eq!(options, "renderDistance:8\n");
        let corner = home.join(format!("horizon-mods/{STORAGE_DIR}/coords_hud/corner.txt"));
        assert!(corner.is_file());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_failed_extraction_keeps_the_players_files() {
        let dir = scratch("rollback");
        let path = write_pack(
            &dir,
            PACK,
            &[
                ("overrides/options.txt", b"renderDistance:8\n"),
                ("overrides/resourcepacks/Cozy Look.zip", b"zip"),
            ],
        );
        let home = dir.join("home");
        std::fs::create_dir_all(&home).unwrap();
        std::fs::write(home.join("options.txt"), "renderDistance:16\n").unwrap();
        // A file where the second entry needs a folder makes it fail after the
        // first one was already staged.
        std::fs::write(home.join("resourcepacks"), "not a folder").unwrap();
        assert!(Modpack::extract_overrides(&path, &home).is_err());
        let options = std::fs::read_to_string(home.join("options.txt")).unwrap();
        assert_eq!(options, "renderDistance:16\n");
        let mut left: Vec<_> = std::fs::read_dir(&home)
            .unwrap()
            .map(|e| e.unwrap().file_name())
            .collect();
        left.sort();
        assert_eq!(left, ["options.txt", "resourcepacks"]);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_failed_commit_puts_the_replaced_files_back() {
        let dir = scratch("commit");
        let path = write_pack(
            &dir,
            PACK,
            &[
                ("overrides/options.txt", b"renderDistance:8\n"),
                ("overrides/resourcepacks/Cozy Look.zip", b"zip"),
            ],
        );
        let home = dir.join("home");
        // A folder where the second entry's file goes: both entries stage, then the commit
        // cannot place the second.
        std::fs::create_dir_all(home.join("resourcepacks/Cozy Look.zip")).unwrap();
        std::fs::write(home.join("options.txt"), "renderDistance:16\n").unwrap();
        assert!(Modpack::extract_overrides(&path, &home).is_err());
        let options = std::fs::read_to_string(home.join("options.txt")).unwrap();
        assert_eq!(options, "renderDistance:16\n");
        assert!(home.join("resourcepacks/Cozy Look.zip").is_dir());
        let mut left: Vec<_> = std::fs::read_dir(&home)
            .unwrap()
            .map(|e| e.unwrap().file_name())
            .collect();
        left.sort();
        assert_eq!(left, ["options.txt", "resourcepacks"]);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_pack_with_a_file_and_its_folder_is_refused_before_anything_is_made() {
        let dir = scratch("conflict");
        let base = format!("overrides/horizon-mods/{STORAGE_DIR}/coords_hud");
        let (file, child) = (format!("{base}/a"), format!("{base}/a/b"));
        let near = format!("{base}/a-b"); // sorts between `a` and `a/b`
        let bad = write_pack(&dir, PACK, &[(&file, b"x"), (&near, b"z"), (&child, b"y")]);
        let home = dir.join("home");
        let error = Modpack::extract_overrides(&bad, &home).unwrap_err();
        assert!(error.contains("file and a folder"), "{error}");
        assert!(!home.exists());
        // The corrected pack installs on a retry.
        let good = write_pack(&dir, PACK, &[(&child, b"y")]);
        Modpack::extract_overrides(&good, &home).unwrap();
        let stored = home.join(format!("horizon-mods/{STORAGE_DIR}/coords_hud/a/b"));
        assert_eq!(std::fs::read(stored).unwrap(), b"y");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn a_replaced_file_keeps_its_private_permissions() {
        use std::os::unix::fs::PermissionsExt;
        let dir = scratch("private");
        let path = write_pack(&dir, PACK, &[("overrides/options.txt", b"new")]);
        let home = dir.join("home");
        std::fs::create_dir_all(&home).unwrap();
        let options = home.join("options.txt");
        std::fs::write(&options, "old").unwrap();
        std::fs::set_permissions(&options, std::fs::Permissions::from_mode(0o600)).unwrap();
        Modpack::extract_overrides(&path, &home).unwrap();
        assert_eq!(std::fs::read_to_string(&options).unwrap(), "new");
        let mode = std::fs::metadata(&options).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_late_commit_failure_restores_the_replaced_and_removes_the_new_file() {
        let dir = scratch("late");
        let home = dir.join("home");
        std::fs::create_dir_all(&home).unwrap();
        let (opts, fresh, never) = (
            home.join("options.txt"),
            home.join("new.txt"),
            home.join("never.txt"),
        );
        std::fs::write(&opts, "old").unwrap();
        let temps: Vec<_> = ["a", "b"]
            .iter()
            .map(|n| home.join(format!(".hpack-new-{n}")))
            .collect();
        std::fs::write(&temps[0], "replacement").unwrap();
        std::fs::write(&temps[1], "created").unwrap();
        // The third staged file does not exist, so its rename fails after the other two landed.
        let staged = vec![
            (temps[0].clone(), opts.clone()),
            (temps[1].clone(), fresh.clone()),
            (home.join(".hpack-new-missing"), never.clone()),
        ];
        assert!(Modpack::commit(&staged).is_err());
        assert_eq!(std::fs::read_to_string(&opts).unwrap(), "old");
        assert!(!fresh.exists() && !never.exists());
        let mut left: Vec<_> = std::fs::read_dir(&home)
            .unwrap()
            .map(|e| e.unwrap().file_name())
            .collect();
        left.sort();
        assert_eq!(left, ["options.txt"]);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// Which targets the commit refuses, on every platform: a read-only file is the attribute on
    /// Windows and the missing write bits on Unix, and both are refused before anything moves.
    #[test]
    fn only_a_missing_or_writable_plain_target_is_replaceable() {
        let dir = scratch("replaceable");
        let (plain, folder, read_only) = (
            dir.join("options.txt"),
            dir.join("resourcepacks"),
            dir.join("servers.dat"),
        );
        std::fs::write(&plain, "old").unwrap();
        std::fs::create_dir(&folder).unwrap();
        std::fs::write(&read_only, "old").unwrap();
        let mut permissions = std::fs::metadata(&read_only).unwrap().permissions();
        permissions.set_readonly(true);
        std::fs::set_permissions(&read_only, permissions.clone()).unwrap();
        assert_eq!(check_replaceable(&dir.join("missing.txt")), Ok(()));
        assert_eq!(check_replaceable(&plain), Ok(()));
        assert!(
            check_replaceable(&folder)
                .unwrap_err()
                .contains("is a folder")
        );
        assert!(
            check_replaceable(&read_only)
                .unwrap_err()
                .contains("is read-only")
        );
        // Writable again so the folder can be removed on Windows as well.
        #[allow(clippy::permissions_set_readonly_false)]
        permissions.set_readonly(false);
        std::fs::set_permissions(&read_only, permissions).unwrap();
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn existing_targets_that_cannot_be_replaced_fail_before_anything_moves() {
        use std::os::unix::fs::{PermissionsExt, symlink};
        let dir = scratch("preflight");
        let home = dir.join("home");
        std::fs::create_dir_all(&home).unwrap();
        let ok = home.join("options.txt");
        std::fs::write(&ok, "old").unwrap();
        let t = home.join(".hpack-new-0");
        std::fs::write(&t, "new").unwrap();
        let t2 = home.join(".hpack-new-1");
        for (label, bad) in [("link", home.join("link.txt")), ("ro", home.join("ro.txt"))] {
            std::fs::write(&t2, "new2").unwrap();
            if label == "link" {
                symlink(&ok, &bad).unwrap();
            } else {
                std::fs::write(&bad, "ro").unwrap();
                std::fs::set_permissions(&bad, std::fs::Permissions::from_mode(0o444)).unwrap();
            }
            let staged = vec![(t.clone(), ok.clone()), (t2.clone(), bad.clone())];
            assert!(Modpack::commit(&staged).is_err(), "{label}");
            assert_eq!(std::fs::read_to_string(&ok).unwrap(), "old", "{label}");
            assert!(!t.exists() && !t2.exists(), "{label}");
            std::fs::write(&t, "new").unwrap();
        }
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn staging_never_empties_a_file_that_has_its_name() {
        let dir = scratch("staging");
        let path = write_pack(
            &dir,
            PACK,
            &[("overrides/options.txt", b"renderDistance:8\n")],
        );
        let home = dir.join("home");
        std::fs::create_dir_all(&home).unwrap();
        std::fs::write(home.join(".hpack-new-0"), "mine").unwrap();
        Modpack::extract_overrides(&path, &home).unwrap();
        assert_eq!(
            std::fs::read_to_string(home.join(".hpack-new-0")).unwrap(),
            "mine"
        );
        assert_eq!(
            std::fs::read_to_string(home.join("options.txt")).unwrap(),
            "renderDistance:8\n"
        );
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn refuses_what_a_pack_may_not_hold() {
        let dir = scratch("refuse");
        for name in [
            "mods/evil.jar",
            "overrides/../../.bashrc",
            "overrides/horizon-mods/evil.hmod",
            "overrides/resourcepacks/../options.txt",
            "overrides/servers.dat",
            "overrides/horizon-mods/.horizon-mod-data/other_mod/x",
            "overrides/resourcepacks/.hidden.zip",
        ] {
            let path = write_pack(&dir, PACK, &[(name, b"x")]);
            assert!(Modpack::read(&path).is_err(), "{name} was accepted");
        }
        let twice = format!("{PACK}{}", &PACK[PACK.find("[[mods]]").unwrap()..]);
        assert!(Manifest::parse(&twice).unwrap_err().contains("twice"));
        let newer = PACK.replace("format = 1", "format = 2");
        assert!(Manifest::parse(&newer).unwrap_err().contains("format 2"));
        let short = PACK.replace("0000000000000000", "00");
        assert!(Manifest::parse(&short).is_err());
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
