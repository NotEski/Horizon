//! Horizon modpacks from the registry (`.hpack`, docs/modding/src/reference/registry-index.md), each played as its own
//! profile: `horizon-packs/<id>/` in the game's home holds the pack's file, `pack.json` (what
//! was installed) and `home/`, the profile's game folder: its saves, its options, and the pack's
//! mods in `home/horizon-mods/`, each downloaded and checked against the index like any
//! registry mod, turned on or off as the pack says. The pack's overrides (settings, resource
//! packs, a mod's saved settings) are copied in once, when it is installed.
use super::{fetch, index, install_version, local, newest, Index};
use crate::browser::{java, FileRef};
use horizon_platform::mod_package::{index as idx, modpack::Modpack};
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

const RECORD: &str = "pack.json";

/// Where registry modpacks live.
pub fn packs_dir() -> PathBuf {
    crate::backend::game_home().join("horizon-packs")
}

/// What `pack.json` keeps of an installed pack.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Installed {
    pub id: String,
    pub name: String,
    pub version: String,
    pub sha256: String,
    /// The pack's mods: `id version`.
    pub mods: Vec<String>,
    #[serde(skip)]
    pub work: PathBuf,
}

/// The installed registry packs, by name.
pub fn list() -> Vec<Installed> {
    list_in(&packs_dir())
}

pub(crate) fn list_in(dir: &Path) -> Vec<Installed> {
    let mut packs: Vec<_> = list_results(dir).into_iter().flatten().flatten().collect();
    packs.sort_by_key(|p| p.name.to_lowercase());
    packs
}

pub(crate) fn list_checked_in(dir: &Path) -> Result<Vec<Installed>, String> {
    list_results(dir)?.collect()
}

fn list_results(
    dir: &Path,
) -> Result<impl Iterator<Item = Result<Installed, String>> + '_, String> {
    Ok(crate::modpacks::pack_folders(dir)?.map(|work| read_record(&work?)))
}

fn read(work: &Path) -> Option<Installed> {
    read_record(work).ok()
}

pub(crate) fn read_record(work: &Path) -> Result<Installed, String> {
    let mut pack: Installed = horizon_port_pack::pipeline::read_json(&work.join(RECORD))?;
    pack.work = work.to_path_buf();
    Ok(pack)
}

/// Whether `work` is a registry pack's folder.
pub fn is_pack(work: &Path) -> bool {
    // Imported Java packs also have pack.json, with a different record format.
    read(work).is_some()
}

/// The profile's game folder.
pub fn home(work: &Path) -> PathBuf {
    work.join("home")
}

/// Installs the registry modpack `id`: its newest version for this game, then each of its mods.
/// Installing it again updates it; its saves and options stay.
pub fn install(id: &str, progress: &dyn Fn(&str, f32)) -> Result<Installed, String> {
    install_in(&*index()?, local(), id, &packs_dir(), progress)
}

fn install_in(
    index: &Index,
    local: bool,
    id: &str,
    dir: &Path,
    progress: &dyn Fn(&str, f32),
) -> Result<Installed, String> {
    let p = index
        .project(id)
        .ok_or_else(|| format!("{id} isn't in Horizon's registry."))?;
    if p.kind != idx::Kind::Modpack {
        return Err(format!("{} is a {}, not a modpack.", p.name, p.kind.name()));
    }
    let work = dir.join(&p.id);
    let _game = crate::game_shader_api::for_home(&home(&work));
    let v = newest(index, p)?;
    let fresh = !work.exists();
    let result = install_version_in(index, local, p, v, &work, progress);
    if result.is_err() && fresh {
        let _ = fs::remove_dir_all(&work);
    }
    result
}

fn install_version_in(
    index: &Index,
    local: bool,
    p: &idx::Project,
    v: &idx::Version,
    work: &Path,
    progress: &dyn Fn(&str, f32),
) -> Result<Installed, String> {
    let line = format!("{} {}", p.name, v.version);
    let file = FileRef {
        url: v.file.url.clone(),
        name: v.file.name.clone(),
        size: v.file.size,
        sha512: None,
        sha256: Some(v.file.sha256.clone()),
        sha1: None,
        primary: true,
    };
    let downloads = crate::modpacks::downloads()?;
    let path = fetch(&file, downloads.path(), local, &|f| progress(&line, f))?;
    idx::check_file(index, p, v, &path).inspect_err(|_| {
        let _ = fs::remove_file(&path);
    })?;
    let pack = Modpack::read(&path)?;
    let home = home(work);
    fs::create_dir_all(&home).map_err(|e| format!("{}: {e}", home.display()))?;
    // System temp and the game home may be on different drives. Finish writing the archive
    // on the profile's drive before changing any installed mods.
    let kept = work.join(&v.file.name);
    let stage_archive = || -> std::io::Result<tempfile::NamedTempFile> {
        let mut pending = tempfile::NamedTempFile::new_in(work)?;
        std::io::copy(&mut fs::File::open(&path)?, pending.as_file_mut())?;
        pending.as_file().sync_all()?;
        Ok(pending)
    };
    let archive = stage_archive().map_err(|e| format!("{}: {e}", kept.display()))?;

    // A mod the pack's last version listed keeps the player's on/off choice from the Mods
    // page; a mod this version adds starts at the pack's `on`. `install_version` turns a mod
    // on, so the choice is read before it and written back after.
    let before = read(work).map(|p| p.mods).unwrap_or_default();
    let mut mods = Vec::new();
    for m in &pack.manifest.mods {
        let found = index
            .project(&m.id)
            .and_then(|mp| Some((mp, mp.versions.iter().find(|w| w.version == m.version)?)));
        let Some((mp, mv)) = found.filter(|(_, mv)| mv.file.sha256 == m.sha256) else {
            return Err(format!(
                "{} needs {} {}, which isn't in the registry.",
                p.name, m.id, m.version
            ));
        };
        let was = before
            .iter()
            .any(|s| s.split(' ').next() == Some(m.id.as_str()))
            .then(|| java::is_enabled(&home, &m.id));
        install_version(index, local, mp, mv, &home, progress)?;
        java::set_enabled(&home, &m.id, was.unwrap_or(m.on))?;
        mods.push(format!("{} {}", m.id, m.version));
    }
    // Settings once: the player's own changes to the profile stay on updates.
    let first = !work.join(RECORD).exists();
    let mut overrides = None;
    if first {
        overrides = Some(Overrides::put_in(&path, &pack, work, &home)?);
    }
    archive
        .persist(&kept)
        .map_err(|e| format!("{}: {e}", kept.display()))?;
    let record = Installed {
        id: p.id.clone(),
        name: p.name.clone(),
        version: v.version.clone(),
        sha256: v.file.sha256.clone(),
        mods,
        work: work.to_path_buf(),
    };
    let manifest = work.join(RECORD);
    let write_record = || -> std::io::Result<()> {
        let mut pending = tempfile::NamedTempFile::new_in(work)?;
        serde_json::to_writer_pretty(pending.as_file_mut(), &record)?;
        pending.persist(&manifest)?;
        Ok(())
    };
    write_record().map_err(|e| format!("{}: {e}", manifest.display()))?;
    if let Some(overrides) = &mut overrides {
        overrides.done = true;
    }
    Ok(record)
}

/// A pack's overrides put into its profile, undone when dropped before the install is done: what
/// they added goes again, and each file of the player's one replaced gets its own bytes back.
struct Overrides {
    /// Where they were unpacked (`new/`), and the player's files they replaced (`old/`).
    stage: Option<tempfile::TempDir>,
    /// Each file put in, and where the player's file it replaced was kept.
    put: Vec<(PathBuf, Option<PathBuf>)>,
    done: bool,
}

impl Overrides {
    /// Unpacks the overrides of the pack at `path` beside the profile (in `work`), so one that
    /// can't be unpacked changes nothing in it, then moves each into `home`. A file there is moved
    /// aside first; anything else there refuses the pack.
    fn put_in(path: &Path, pack: &Modpack, work: &Path, home: &Path) -> Result<Self, String> {
        let at = |path: &Path, e: std::io::Error| format!("{}: {e}", path.display());
        let stage = tempfile::Builder::new()
            .prefix(".overrides-")
            .tempdir_in(work)
            .map_err(|e| at(work, e))?;
        let (new, old) = (stage.path().join("new"), stage.path().join("old"));
        Modpack::extract_overrides(path, &new)?;
        let mut done = Overrides {
            stage: Some(stage),
            put: Vec::new(),
            done: false,
        };
        for (n, name) in pack.overrides.iter().enumerate() {
            let to = home.join(name);
            let there = match fs::symlink_metadata(&to) {
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => false,
                Err(e) => return Err(at(&to, e)),
                Ok(meta) if !meta.is_file() => {
                    return Err(format!(
                        "{} is in the way: move it away first.",
                        to.display()
                    ))
                }
                Ok(_) => {
                    fs::create_dir_all(&old).map_err(|e| at(&old, e))?;
                    let kept = old.join(n.to_string());
                    fs::rename(&to, &kept).map_err(|e| at(&to, e))?;
                    done.put.push((to.clone(), Some(kept)));
                    true
                }
            };
            if let Some(dir) = to.parent() {
                fs::create_dir_all(dir).map_err(|e| at(dir, e))?;
            }
            fs::rename(new.join(name), &to).map_err(|e| at(&to, e))?;
            if !there {
                done.put.push((to, None));
            }
        }
        Ok(done)
    }
}

impl Drop for Overrides {
    fn drop(&mut self) {
        if self.done {
            return;
        }
        let mut failed = Vec::new();
        for (to, kept) in self.put.iter().rev() {
            let undone = match kept {
                Some(kept) => fs::rename(kept, to),
                None => fs::remove_file(to),
            };
            if let Err(e) = undone {
                failed.push(format!("{}: {e}", to.display()));
            }
        }
        if !failed.is_empty() {
            // What couldn't be put back stays where it was kept, for the player.
            let stage = self.stage.take().map(tempfile::TempDir::keep);
            eprintln!(
                "The pack's settings weren't all taken back out: {} (the player's files are in {})",
                failed.join("; "),
                stage.map_or_else(String::new, |s| s.display().to_string())
            );
        }
    }
}

/// Turns the game's command into the pack's profile: its own game folder (the player's
/// options.txt copied in when the pack brings none), its taken-down mods turned off first.
pub fn apply(cmd: &mut Command, work: &Path) -> Result<(), String> {
    read_record(work)?;
    let home = home(work);
    fs::create_dir_all(&home).map_err(|e| format!("{}: {e}", home.display()))?;
    let options = home.join("options.txt");
    let own = crate::backend::game_home().join("options.txt");
    if !options.exists() && own.is_file() {
        let _ = fs::copy(own, &options);
    }
    super::before_play(&home);
    cmd.current_dir(&home).env("HORIZON_HOME", &home);
    Ok(())
}

/// Removes an installed pack: its mods and the profile's saves.
pub fn remove(work: &Path) -> Result<(), String> {
    if work.parent() != Some(packs_dir().as_path()) || !is_pack(work) {
        return Err(format!("{} is not an installed modpack.", work.display()));
    }
    fs::remove_dir_all(work).map_err(|e| format!("{}: {e}", work.display()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    /// A local registry: the mod and a pack of it, as `file://` files.
    fn registry(dir: &Path, on: bool, extra: &str) -> Index {
        registry_at(dir, "1.0.0", on, extra)
    }

    /// [`registry`] with the pack at `pack_version`.
    fn registry_at(dir: &Path, pack_version: &str, on: bool, extra: &str) -> Index {
        registry_with(dir, pack_version, on, extra, OPTIONS)
    }

    const OPTIONS: &[(&str, &str)] = &[("options.txt", "renderDistance:8\n")];

    /// [`registry_at`] with the pack's `overrides`.
    fn registry_with(
        dir: &Path,
        pack_version: &str,
        on: bool,
        extra: &str,
        overrides: &[(&str, &str)],
    ) -> Index {
        let hmod_src = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../crates/horizon-mod-package/tests/index/coords_hud-0.1.0.hmod");
        let hmod = dir.join("coords_hud-0.1.0.hmod");
        fs::copy(hmod_src, &hmod).unwrap();
        let hmod_sha = idx::sha256_file(&hmod).unwrap();
        let hpack = dir.join(format!("cozy-{pack_version}.hpack"));
        let mut zip = zip::ZipWriter::new(fs::File::create(&hpack).unwrap());
        let o = zip::write::SimpleFileOptions::default();
        zip.start_file("horizon-modpack.toml", o).unwrap();
        write!(
            zip,
            "format = 1\nid = \"cozy\"\nname = \"Cozy\"\nversion = \"{pack_version}\"\ngame = \"26.3\"\n\
             [[mods]]\nid = \"coords_hud\"\nversion = \"0.1.0\"\nsha256 = \"{hmod_sha}\"\non = {on}\n"
        )
        .unwrap();
        for (name, text) in overrides {
            zip.start_file(format!("overrides/{name}"), o).unwrap();
            zip.write_all(text.as_bytes()).unwrap();
        }
        zip.finish().unwrap();
        let size = |p: &Path| fs::metadata(p).unwrap().len();
        // A `file:///` URL: forward slashes (a Windows path's backslashes would be escapes in
        // the JSON) and a leading slash before a Windows drive.
        let url = |p: &Path| {
            let path = p.display().to_string().replace('\\', "/");
            if path.starts_with('/') {
                path
            } else {
                format!("/{path}")
            }
        };
        let text = format!(
            r#"{{"schema": 1, "projects": [
              {{"id": "coords_hud", "kind": "mod", "name": "Coordinates HUD", "summary": "", "license": "MIT",
                "source": "https://x.test", "versions": [{{"version": "0.1.0", "api": "0.2", "side": "client",
                "capabilities": ["registries"], "game": "26.3", "file": {{"name": "coords_hud-0.1.0.hmod",
                "url": "file://{}", "size": {}, "sha256": "{hmod_sha}"}}}}]}},
              {{"id": "cozy", "kind": "modpack", "name": "Cozy", "summary": "", "license": "MIT",
                "source": "https://x.test", "versions": [{{"version": "{pack_version}", "api": "1", "game": "26.3",
                "requires": [{{"id": "coords_hud", "version": "0.1.0", "sha256": "{hmod_sha}"}}],
                "file": {{"name": "cozy-{pack_version}.hpack", "url": "file://{}", "size": {}, "sha256": "{}"}}}}]}}
            ]{extra}}}"#,
            url(&hmod),
            size(&hmod),
            url(&hpack),
            size(&hpack),
            idx::sha256_file(&hpack).unwrap()
        );
        Index::parse_local(&text).unwrap()
    }

    fn scratch(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "horizon-launcher-hpack-{name}-{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn a_pack_installs_as_a_profile_with_its_mods() {
        let dir = scratch("install");
        let index = registry(&dir, false, "");
        let packs = dir.join("horizon-packs");
        let pack = install_in(&index, true, "cozy", &packs, &|_, _| {}).unwrap();
        assert_eq!(pack.mods, ["coords_hud 0.1.0"]);
        let kept = pack.work.join("cozy-1.0.0.hpack");
        assert_eq!(idx::sha256_file(&kept).unwrap(), pack.sha256);
        assert!(!pack.work.join("downloads").exists());
        let home = home(&packs.join("cozy"));
        assert!(home.join("horizon-mods/coords_hud.hmod").is_file());
        assert!(
            !java::is_enabled(&home, "coords_hud"),
            "the pack turns it off"
        );
        assert_eq!(
            fs::read_to_string(home.join("options.txt")).unwrap(),
            "renderDistance:8\n"
        );
        assert_eq!(
            list_in(&packs),
            [Installed {
                work: packs.join("cozy"),
                ..pack
            }]
        );
        // Settings the player changed stay on an update.
        fs::write(home.join("options.txt"), "renderDistance:12\n").unwrap();
        install_in(&index, true, "cozy", &packs, &|_, _| {}).unwrap();
        assert_eq!(
            fs::read_to_string(home.join("options.txt")).unwrap(),
            "renderDistance:12\n"
        );
        // Not a modpack, and not there.
        assert!(install_in(&index, true, "coords_hud", &packs, &|_, _| {})
            .unwrap_err()
            .contains("not a modpack"));
        assert!(install_in(&index, true, "nope", &packs, &|_, _| {}).is_err());
        fs::remove_dir_all(&dir).unwrap();
    }

    /// A pack update keeps the mods the player turned on or off in the Mods page, as a Java
    /// mod update does; a mod the new pack version adds takes the pack's own `on`.
    #[test]
    fn a_pack_update_keeps_the_players_mod_choices() {
        let dir = scratch("keep-choice");
        let packs = dir.join("horizon-packs");
        let first = registry_at(&dir, "1.0.0", true, "");
        install_in(&first, true, "cozy", &packs, &|_, _| {}).unwrap();
        let home = home(&packs.join("cozy"));
        assert!(
            java::is_enabled(&home, "coords_hud"),
            "the pack turns it on"
        );

        // The player turns it off on the Mods page; the next pack version leaves it off.
        java::set_enabled(&home, "coords_hud", false).unwrap();
        let second = registry_at(&dir, "1.1.0", true, "");
        let pack = install_in(&second, true, "cozy", &packs, &|_, _| {}).unwrap();
        assert_eq!(pack.version, "1.1.0", "it was an update");
        assert!(
            !java::is_enabled(&home, "coords_hud"),
            "the update kept it off"
        );

        // Turned back on, the next one leaves it on.
        java::set_enabled(&home, "coords_hud", true).unwrap();
        let third = registry_at(&dir, "1.2.0", true, "");
        install_in(&third, true, "cozy", &packs, &|_, _| {}).unwrap();
        assert!(java::is_enabled(&home, "coords_hud"));
        fs::remove_dir_all(&dir).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn an_archive_staging_failure_leaves_existing_mods_untouched() {
        use std::os::unix::fs::PermissionsExt;

        let dir = tempfile::tempdir().unwrap();
        let packs = dir.path().join("horizon-packs");
        let first = registry(dir.path(), true, "");
        let pack = install_in(&first, true, "cozy", &packs, &|_, _| {}).unwrap();
        let module = home(&pack.work).join("horizon-mods/coords_hud.hmod");
        fs::remove_file(&module).unwrap();

        let second = registry_at(dir.path(), "1.1.0", true, "");
        let permissions = fs::metadata(&pack.work).unwrap().permissions();
        fs::set_permissions(&pack.work, fs::Permissions::from_mode(0o555)).unwrap();
        let refused = tempfile::NamedTempFile::new_in(&pack.work).is_err();
        let update = refused.then(|| install_in(&second, true, "cozy", &packs, &|_, _| {}));
        fs::set_permissions(&pack.work, permissions).unwrap();

        if let Some(result) = update {
            let error = result.unwrap_err();
            assert!(error.contains("cozy-1.1.0.hpack"), "{error}");
            assert_eq!(read_record(&pack.work).unwrap(), pack);
            assert!(
                !module.exists(),
                "the failed update must not reinstall the mod"
            );
        }
    }

    /// What a pack's first install leaves in a profile the player set up before it, with
    /// `options.txt` of their own: the install's result, `options.txt`, whether the pack's resource
    /// pack is in, and how many files beside `home` the install left. A folder can be put in the
    /// way of the pack's resource pack (`resource_pack`), which fails the install partway, or of the
    /// archive it keeps (`archive`), which fails it once the overrides are in.
    fn first_install(
        name: &str,
        resource_pack: bool,
        archive: bool,
    ) -> (Result<Installed, String>, String, bool, usize) {
        let dir = scratch(name);
        let overrides = [OPTIONS[0], ("resourcepacks/Cozy Look.zip", "zip")];
        let index = registry_with(&dir, "1.0.0", true, "", &overrides);
        let packs = dir.join("horizon-packs");
        let home = home(&packs.join("cozy"));
        fs::create_dir_all(&home).unwrap();
        fs::write(home.join("options.txt"), "the player's").unwrap();
        let pack = home.join("resourcepacks/Cozy Look.zip");
        if resource_pack {
            fs::create_dir_all(&pack).unwrap();
        }
        if archive {
            fs::create_dir_all(packs.join("cozy/cozy-1.0.0.hpack")).unwrap();
        }
        let result = install_in(&index, true, "cozy", &packs, &|_, _| {});
        let options =
            fs::read_to_string(home.join("options.txt")).unwrap_or_else(|e| format!("({e})"));
        let left = fs::read_dir(packs.join("cozy"))
            .unwrap()
            .filter(|e| e.as_ref().unwrap().file_name() != "home")
            .count();
        let added = pack.is_file();
        fs::remove_dir_all(&dir).unwrap();
        (result, options, added, left)
    }

    /// A first install into a profile with the player's `options.txt` succeeds, and the pack's
    /// `options.txt` replaces theirs, as it always did.
    #[test]
    fn a_first_install_puts_the_packs_settings_over_the_players() {
        let (result, options, added, left) = first_install("first-ok", false, false);
        result.unwrap();
        assert!(added);
        assert_eq!(options, OPTIONS[0].1);
        assert_eq!(left, 2, "the archive and the record, nothing staged");
    }

    /// A first install that fails partway, before all the pack's overrides are in, gives the player
    /// their own `options.txt` back.
    #[test]
    fn a_first_install_that_fails_partway_puts_the_players_settings_back() {
        let (result, options, _, left) = first_install("first-partway", true, false);
        assert!(result.is_err());
        assert_eq!(options, "the player's");
        assert_eq!(left, 0, "nothing staged left");
    }

    /// A first install that fails once the pack's overrides are in gives the player their own
    /// `options.txt` back and takes out what it added.
    #[test]
    fn a_first_install_that_fails_late_puts_the_players_settings_back() {
        let (result, options, added, left) = first_install("first-late", false, true);
        assert!(result.is_err());
        assert_eq!(options, "the player's");
        assert!(!added, "what it added went again");
        assert_eq!(left, 1, "the folder in the archive's way, nothing staged");
    }

    #[test]
    fn a_pack_with_a_taken_down_mod_installs_nothing() {
        let dir = scratch("revoked");
        let index = registry(
            &dir,
            true,
            r#", "revoked": [{"id": "coords_hud", "reason": "Test."}]"#,
        );
        let packs = dir.join("horizon-packs");
        let e = install_in(&index, true, "cozy", &packs, &|_, _| {}).unwrap_err();
        assert!(e.contains("taken down: Test."), "{e}");
        assert!(!packs.join("cozy").exists(), "nothing left behind");
        fs::remove_dir_all(&dir).unwrap();
    }

    /// A pack that pins a shader pack made for another shader API fails as a whole, and the
    /// pinned pack isn't downloaded (#17245).
    #[test]
    fn a_pack_pinning_a_shader_pack_for_another_shader_api_installs_nothing() {
        let dir = scratch("shader-api");
        let mut index = registry(&dir, true, "");
        let pinned = index
            .projects
            .iter_mut()
            .find(|p| p.id == "coords_hud")
            .unwrap();
        pinned.kind = idx::Kind::Shader;
        pinned.versions[0].api = "0.1".into();
        let packs = dir.join("horizon-packs");
        let fetched = std::sync::Mutex::new(Vec::new());
        let install = || {
            install_in(&index, true, "cozy", &packs, &|line, _| {
                fetched.lock().unwrap().push(line.to_owned())
            })
        };
        let e = crate::game_shader_api::tests::with_game(&["0.2"], install).unwrap_err();
        assert_eq!(
            e,
            "Coordinates HUD needs shader API 0.1; this Horizon serves 0.2."
        );
        assert!(
            fetched
                .lock()
                .unwrap()
                .iter()
                .all(|l| l.starts_with("Cozy ")),
            "only the pack's own file was downloaded"
        );
        assert!(!packs.join("cozy").exists(), "nothing left behind");
        fs::remove_dir_all(&dir).unwrap();
    }
}
