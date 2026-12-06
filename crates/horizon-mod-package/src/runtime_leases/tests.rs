use super::*;
#[cfg(windows)]
#[test]
fn an_open_initializer_allows_readers_but_excludes_cleanup() {
    if isolated_test() {
        return;
    }
    let root = tempfile::tempdir().unwrap();
    let registry = Registry::with_release(root.path(), Release::Unlock).unwrap();
    let initializing = initialize_lock(&registry.directory, "initializing").unwrap();
    let acquire = |mode| {
        open_lock(
            &registry.directory,
            "initializing",
            mode,
            Release::Unlock,
            true,
        )
    };
    let reader = acquire(LockMode::Shared)
        .expect("an entry creator must not spuriously refuse a concurrent shared launch");
    drop(reader);
    assert!(matches!(acquire(LockMode::Exclusive), Err(Error::Busy)));
    drop(initializing);
    drop(acquire(LockMode::Exclusive).unwrap());
    // The old initializer's write access alone reproduces the sharing refusal.
    let writable_initializer = registry.directory.create("initializing").unwrap();
    assert!(acquire(LockMode::Shared).is_err());
    drop(writable_initializer);
    drop(acquire(LockMode::Shared).unwrap());
}

#[cfg(windows)]
#[test]
fn entry_refuses_junction_components() {
    if isolated_test() {
        return;
    }
    let root = tempfile::tempdir().unwrap();
    fs::create_dir_all(root.path().join("real/inner")).unwrap();
    let status = std::process::Command::new("cmd.exe")
        .args(["/D", "/C", "mklink", "/J"])
        .arg(root.path().join("junction"))
        .arg(root.path().join("real"))
        .stdout(std::process::Stdio::null())
        .status()
        .unwrap();
    assert!(status.success());
    let path = root.path().canonicalize().unwrap().join("junction/inner");
    assert!(open_directory(&path).is_err());
}

#[cfg(windows)]
#[test]
fn windows_unit_removal_never_restores_completion_after_a_rename_refusal() {
    if isolated_test() {
        return;
    }
    use std::os::windows::fs::OpenOptionsExt;
    let root = tempfile::tempdir().unwrap();
    let registry = Registry::with_release(root.path(), Release::Close).unwrap();
    let unit = root.path().join("unit");
    fs::create_dir(&unit).unwrap();
    fs::write(unit.join(".installed"), b"").unwrap();
    fs::write(unit.join("game.exe"), b"mapped executable").unwrap();
    let running = fs::OpenOptions::new()
        .read(true)
        .share_mode(1)
        .open(unit.join("game.exe"))
        .unwrap();
    assert!(matches!(
        registry.remove_unit::<Error>(&unit, |_, _| Ok(())),
        Err(Error::Busy)
    ));
    assert!(unit.is_dir());
    assert!(unit.join("game.exe").is_file());
    assert!(!fs::read_dir(root.path()).unwrap().any(|entry| {
        entry
            .unwrap()
            .file_name()
            .to_string_lossy()
            .starts_with(".trash-")
    }));
    assert!(!unit.join(".installed").exists());
    drop(running);
    registry.remove_unit::<Error>(&unit, |_, _| Ok(())).unwrap();
    assert!(!unit.exists());
}

#[test]
fn the_completion_marker_is_an_empty_file_that_a_bad_one_never_hides() {
    let root = tempfile::tempdir().unwrap();
    let unit = root.path().join("release");
    fs::create_dir(&unit).unwrap();
    write_completion(&unit).unwrap();
    let marker = unit.join(".installed");
    assert!(marker.is_file());
    assert_eq!(fs::metadata(&marker).unwrap().len(), 0);
    // What the game opens is an empty regular file: a marker that is not one is replaced, not trusted.
    fs::write(&marker, b"installed").unwrap();
    write_completion(&unit).unwrap();
    assert_eq!(fs::metadata(&marker).unwrap().len(), 0);
    // A directory there is not ours to delete.
    fs::remove_file(&marker).unwrap();
    fs::create_dir(&marker).unwrap();
    assert!(write_completion(&unit).is_err());
    assert!(marker.is_dir());
    fs::remove_dir(&marker).unwrap();
    write_completion(&unit).unwrap();
    assert_eq!(fs::metadata(&marker).unwrap().len(), 0);
}
