//! Add an exact, original Java jar as a passive asset/data source.
use horizon_mod_package::{
    Manifest,
    manifest::{JarRef, MANIFEST},
};
use std::{
    fs,
    io::{self, Write},
    path::{Path, PathBuf},
};

/// The game's jar store: `$HORIZON_HOME/jars`, else `<platform data dir>/horizon/jars`
/// (matching `horizon_client_render::logging::game_home().join("jars")`).
pub fn default_jar_store() -> PathBuf {
    let home = match std::env::var_os("HORIZON_HOME").filter(|h| !h.is_empty()) {
        Some(h) => PathBuf::from(h),
        None => horizon_mod_package::selection::data_dir_with(|key| std::env::var_os(key))
            .join("horizon"),
    };
    home.join("jars")
}

/// Copy `source` into `store` at `jar.cache_path(store)` atomically, verifying its SHA-512.
pub fn stage_jar(source: &Path, jar: &JarRef, store: &Path) -> Result<PathBuf, String> {
    let dest = jar.cache_path(store);
    if dest.is_file() {
        let existing = fs::File::open(&dest).map_err(|e| format!("{}: {e}", dest.display()))?;
        let hash = horizon_port_pack::fetch::hash_reader::<sha2::Sha512>(existing, io::sink())
            .map_err(|e| format!("{}: {e}", dest.display()))?;
        if format!("{hash:x}") == jar.sha512() {
            return Ok(dest);
        }
    }
    fs::create_dir_all(store).map_err(|e| format!("{}: {e}", store.display()))?;
    let partial = store.join(format!(
        "{}.jar.{}.partial",
        jar.sha512(),
        std::process::id()
    ));
    let mut reader = fs::File::open(source).map_err(|e| format!("{}: {e}", source.display()))?;
    let mut out = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&partial)
        .map_err(|e| format!("{}: {e}", partial.display()))?;
    let staged = (|| -> Result<(), String> {
        let hash = horizon_port_pack::fetch::hash_reader::<sha2::Sha512>(&mut reader, &mut out)
            .map_err(|e| format!("{}: {e}", source.display()))?;
        let got = format!("{hash:x}");
        if got != jar.sha512() {
            return Err(format!(
                "{}: sha512 changed while staging (expected {}, got {got})",
                source.display(),
                jar.sha512()
            ));
        }
        out.sync_all()
            .map_err(|e| format!("{}: {e}", partial.display()))?;
        drop(out);
        fs::rename(&partial, &dest).map_err(|e| format!("{}: {e}", dest.display()))
    })();
    if staged.is_err() {
        let _ = fs::remove_file(&partial);
    }
    staged?;
    Ok(dest)
}

/// If `extra` passes `--home <dir>` to the game, stage any `[[jar]]` entries already cached in
/// `default_store` into `<dir>/jars` so `cargo horizon-mod run -- --home <dir>` finds them.
pub fn stage_for_run(mod_dir: &Path, extra: &[String], default_store: &Path) -> Result<(), String> {
    let Some(custom_home) = game_home_arg(extra) else {
        return Ok(());
    };
    let manifest_path = mod_dir.join(MANIFEST);
    let text = fs::read_to_string(&manifest_path)
        .map_err(|e| format!("{}: {e}", manifest_path.display()))?;
    let manifest = Manifest::parse(&text)?;
    if manifest.jar.is_empty() {
        return Ok(());
    }
    let target_store = custom_home.join("jars");
    for jar in &manifest.jar {
        let cached = jar.cache_path(default_store);
        if cached.is_file() {
            stage_jar(&cached, jar, &target_store)?;
        }
    }
    Ok(())
}

fn game_home_arg(extra: &[String]) -> Option<PathBuf> {
    let mut i = 0;
    while i < extra.len() {
        if extra[i] == "--home" {
            return extra.get(i + 1).map(PathBuf::from);
        }
        if let Some(value) = extra[i].strip_prefix("--home=") {
            return Some(PathBuf::from(value));
        }
        i += 1;
    }
    None
}

pub fn run(args: &[String]) -> Result<(), String> {
    let [path] = args else {
        return Err("usage: cargo horizon-mod use-jar <path>".into());
    };
    use_jar_in(Path::new("."), Path::new(path), &default_jar_store())
}

fn use_jar_in(mod_dir: &Path, path: &Path, store: &Path) -> Result<(), String> {
    let manifest_path = mod_dir.join(MANIFEST);
    let text = fs::read_to_string(&manifest_path)
        .map_err(|e| format!("{}: {e}", manifest_path.display()))?;
    let manifest = Manifest::parse(&text)?;
    let file = fs::File::open(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let hash = horizon_port_pack::fetch::hash_reader::<sha2::Sha512>(file, io::sink())
        .map_err(|e| format!("{}: {e}", path.display()))?;
    let identity = horizon_port_pack::jar::read_identity(path)?;
    let jar = JarRef::new(identity.id, identity.version, format!("{hash:x}"))?;
    let mut listed = false;
    for existing in manifest
        .jar
        .iter()
        .filter(|entry| entry.sha512() == jar.sha512())
    {
        if existing != &jar {
            return Err(format!(
                "{MANIFEST}: this hash lists {} {}, but {} identifies {} {}; correct the existing entry",
                existing.id(),
                existing.version(),
                path.display(),
                jar.id(),
                jar.version()
            ));
        }
        listed = true;
    }
    if listed {
        let staged = stage_jar(path, &jar, store)?;
        println!(
            "Jar {} {} is already listed (staged at {})",
            jar.id(),
            jar.version(),
            staged.display()
        );
        return Ok(());
    }
    let entry = toml::to_string(&jar).map_err(|e| e.to_string())?;
    let candidate = format!("{text}\n[[jar]]\n{entry}");
    Manifest::parse(&candidate).map_err(|e| format!(
        "{MANIFEST}: cannot append a jar entry; use [[jar]] tables rather than an inline jar array: {e}"
    ))?;
    let staged = stage_jar(path, &jar, store)?;
    let partial = manifest_path.with_extension(format!("toml.{}.partial", std::process::id()));
    let mut file = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&partial)
        .map_err(|e| format!("{}: {e}", partial.display()))?;
    let result = (|| -> io::Result<()> {
        file.write_all(candidate.as_bytes())?;
        file.sync_all()?;
        drop(file);
        fs::rename(&partial, &manifest_path)
    })();
    if result.is_err() {
        let _ = fs::remove_file(&partial);
    }
    result.map_err(|e| format!("{MANIFEST}: {e}"))?;
    println!(
        "Added jar {} {} (staged at {})",
        jar.id(),
        jar.version(),
        staged.display()
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn make_fabric_jar(path: &Path, id: &str, version: &str) {
        let file = fs::File::create(path).unwrap();
        let mut zip = zip::ZipWriter::new(file);
        let options = zip::write::SimpleFileOptions::default();
        zip.start_file("fabric.mod.json", options).unwrap();
        write!(
            zip,
            r#"{{"schemaVersion":1,"id":"{id}","version":"{version}"}}"#
        )
        .unwrap();
        zip.finish().unwrap();
    }

    #[test]
    fn use_jar_stages_hashed_bytes_and_stage_for_run_copies_to_custom_home() {
        let tmp = tempfile::tempdir().unwrap();
        let mod_dir = tmp.path().join("mod");
        let default_store = tmp.path().join("home/jars");
        let custom_home = tmp.path().join("custom-home");
        fs::create_dir_all(&mod_dir).unwrap();
        fs::write(
            mod_dir.join(MANIFEST),
            "id = 'demo'\nname = 'Demo'\nversion = '0.1.0'\napi = '0.2'\ncapabilities = ['registries']\n",
        )
        .unwrap();
        let jar_path = tmp.path().join("example.jar");
        make_fabric_jar(&jar_path, "example_mod", "1.2.3");

        use_jar_in(&mod_dir, &jar_path, &default_store).unwrap();
        let manifest =
            Manifest::parse(&fs::read_to_string(mod_dir.join(MANIFEST)).unwrap()).unwrap();
        assert_eq!(manifest.jar.len(), 1);
        let cached = manifest.jar[0].cache_path(&default_store);
        assert!(
            cached.is_file(),
            "expected staged jar at {}",
            cached.display()
        );
        assert_eq!(fs::read(&cached).unwrap(), fs::read(&jar_path).unwrap());

        let extra = vec!["--home".into(), custom_home.display().to_string()];
        stage_for_run(&mod_dir, &extra, &default_store).unwrap();
        let custom_cached = manifest.jar[0].cache_path(&custom_home.join("jars"));
        assert!(custom_cached.is_file());
        assert_eq!(
            fs::read(&custom_cached).unwrap(),
            fs::read(&jar_path).unwrap()
        );
    }
}
