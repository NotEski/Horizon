use super::*;

fn scratch(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "horizon-install-lock-{name}-{}",
        std::process::id()
    ));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

#[test]
fn filesystem_errors_refuse_mutation_and_release_the_reservation() {
    let home = scratch("error");
    fs::create_dir(home.join(".mod-browser.lock")).unwrap();
    assert!(lock_home(&home).is_err());
    assert!(try_lock_home(&home).is_none());
    fs::remove_dir(home.join(".mod-browser.lock")).unwrap();
    drop(lock_home(&home).unwrap());
    fs::remove_dir_all(home).unwrap();
}

/// Invoked in a separate process by the transaction test below.
#[test]
fn process_probe() {
    let Some(home) = std::env::var_os("HORIZON_INSTALL_LOCK_TEST_HOME") else {
        return;
    };
    let home = PathBuf::from(home);
    assert!(
        try_lock_home(&home).is_none(),
        "the parent owns the OS lock"
    );
    fs::write(home.join("ready"), b"").unwrap();
    let _guard = lock_home(&home).unwrap();
    let path = home.join("mod-browser.json");
    let mut entries: Vec<String> = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    entries.push("game".into());
    fs::write(
        home.join("manifest.part"),
        serde_json::to_vec(&entries).unwrap(),
    )
    .unwrap();
    fs::rename(home.join("manifest.part"), path).unwrap();
}

#[cfg(unix)]
#[test]
fn symlinked_homes_share_the_reentrant_lock() {
    let root = scratch("symlink");
    let home = root.join("home");
    let alias = root.join("alias");
    fs::create_dir(&home).unwrap();
    std::os::unix::fs::symlink(&home, &alias).unwrap();
    let first = lock_home(&home).unwrap();
    let second = try_lock_home(&alias).unwrap();
    drop(first);
    drop(second);
    fs::remove_dir_all(root).unwrap();
}
