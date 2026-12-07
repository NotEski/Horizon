//! The cache entry a verified fetch and unpack leave for a build, around its `build-data/`.
use horizon_mod_package::{build_data, sdk};
use sha2::{Digest, Sha256};
use std::{fs, path::Path};

/// Writes into the cache entry `entry` the stamp and `sdk.json` of `build`, and into its
/// `build-data/` the stamp that binds it to the archive that index lists.
pub fn keep_index(entry: &Path, build: &str) {
    let release = tempfile::tempdir().unwrap();
    let archive = b"build data";
    fs::write(release.path().join("surface.json"), r#"{"hash":"ab"}"#).unwrap();
    fs::write(release.path().join(build_data::ARCHIVE), archive).unwrap();
    let info = sdk::Build {
        commit: build.into(),
        game: sdk::GAME.into(),
        date: "2026-11-13".into(),
        nightly: None,
    };
    let index = sdk::Index::of_folder(release.path(), info, "1.99.1".into()).unwrap();
    fs::write(entry.join(sdk::INDEX), index.to_json()).unwrap();
    let sha = format!("{:x}", Sha256::digest(archive));
    fs::write(entry.join("build-data/.archive.sha256"), sha).unwrap();
    fs::write(entry.join("build"), build).unwrap();
}
