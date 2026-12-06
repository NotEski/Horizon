use super::*;
use std::time::{SystemTime, UNIX_EPOCH};

struct Temp(PathBuf);
impl Temp {
    fn new() -> Self {
        // Tests run on parallel threads of one process, where two can read the same clock value.
        static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let path = std::env::temp_dir().join(format!(
            "horizon-native-cache-{}-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir(&path).unwrap();
        Self(path)
    }
    fn put(&self, name: &str, bytes: &[u8]) -> PathBuf {
        let path = self.0.join(name);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, bytes).unwrap();
        path
    }
}
impl Drop for Temp {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[test]
fn incomplete_targets_refuse_manual_and_automatic_cleanup_even_when_idle() {
    let home = Temp::new();
    let output = home.put(
        "native/target/fast/output",
        b"keep this game-accessible output",
    );
    let cache = Cache::acquire(&home.0).unwrap();
    assert!(matches!(cache.clear(), Err(Error::IncompleteUnit)));
    assert!(matches!(cache.trim(1), Err(Error::IncompleteUnit)));
    assert_eq!(
        fs::read(output).unwrap(),
        b"keep this game-accessible output"
    );
    assert_eq!(cache.trim(0).unwrap(), 0);
}

#[test]
fn clears_only_disposable_outputs_and_keeps_installed_games_and_player_data() {
    let dir = Temp::new();
    let protected = [
        "saves/W/level.dat",
        "instances/A/options.txt",
        "mods/player-mod.hnmod",
        "versions/native-game/horizon-client",
        "native/server-builds/engine/horizon-engine",
        "native/stage/Cargo.toml",
        "native/cache/mod-output",
        "cargo/registry/crate",
        "rust/old/bin/rustc",
        "native/target/debug/custom-output",
        "native/target/.rustc_info.json",
    ];
    for path in protected {
        dir.put(path, path.as_bytes());
    }
    dir.put("native/target/fast/deps/a", b"abc");
    dir.put("native/target/release/incremental/b", b"1234567");
    dir.put("native/target/fast/.cargo-lock", b"fast-lock");
    dir.put("native/target/release/.cargo-lock", b"release-lock");
    dir.put("native/built.json", b"old incremental records");
    let original_lock = File::options()
        .read(true)
        .write(true)
        .open(dir.0.join("native/target/fast/.cargo-lock"))
        .unwrap();
    let cache = Cache::acquire(&dir.0).unwrap();
    assert_eq!(cache.bytes().unwrap(), 10);
    assert_eq!(cache.process(None, true).unwrap(), 10);
    assert_eq!(cache.bytes().unwrap(), 0);
    assert_eq!(cache.process(None, true).unwrap(), 0);
    assert!(!dir.0.join("native/built.json").exists());
    for path in protected {
        assert_eq!(fs::read(dir.0.join(path)).unwrap(), path.as_bytes());
    }
    for (profile, contents) in [
        ("fast", b"fast-lock".as_slice()),
        ("release", b"release-lock".as_slice()),
    ] {
        assert!(dir.0.join("native/target").join(profile).is_dir());
        assert_eq!(
            fs::read(
                dir.0
                    .join("native/target")
                    .join(profile)
                    .join(".cargo-lock")
            )
            .unwrap(),
            contents
        );
    }
    original_lock.try_lock().unwrap();
    let reopened = File::options()
        .read(true)
        .write(true)
        .open(dir.0.join("native/target/fast/.cargo-lock"))
        .unwrap();
    assert!(
        matches!(reopened.try_lock(), Err(fs::TryLockError::WouldBlock)),
        "cleanup must retain the same Cargo lock file, not replace it"
    );
}

#[test]
fn a_released_lock_is_free_while_a_spawned_child_still_holds_its_descriptor() {
    let dir = Temp::new();
    let path = dir.put("native/.build.lock", b"");
    let held = lock(&path).unwrap();
    // What a child spawned at this moment holds until its exec: a copy of the same descriptor.
    let inherited = held.file().try_clone().unwrap();
    drop(held);
    assert!(lock(&path).is_ok());
    drop(inherited);
}

#[test]
fn limit_keeps_warm_cache_until_exceeded_and_zero_disables_automatic_cleanup() {
    let dir = Temp::new();
    let artifact = dir.put("native/target/fast/compiled", b"12345");
    let cache = Cache::acquire(&dir.0).unwrap();
    assert_eq!(cache.trim(0).unwrap(), 0);
    assert_eq!(cache.trim(6).unwrap(), 0);
    assert_eq!(cache.trim(5).unwrap(), 0);
    assert_eq!(fs::read(&artifact).unwrap(), b"12345");
    assert_eq!(cache.process(Some(4), true).unwrap(), 5);
    assert!(!artifact.exists());
}

#[test]
fn launcher_build_lease_refuses_concurrent_operations_and_releases_without_deleting_lock() {
    let dir = Temp::new();
    let artifact = dir.put("native/target/fast/a", b"keep");
    let first = Cache::acquire(&dir.0).unwrap();
    assert!(matches!(Cache::acquire(&dir.0), Err(Error::Busy)));
    assert_eq!(fs::read(artifact).unwrap(), b"keep");
    drop(first);
    assert!(dir.0.join("native/.build.lock").is_file());
    let next = Cache::acquire(&dir.0).unwrap();
    assert_eq!(next.process(None, true).unwrap(), 4);
}

#[test]
fn an_active_release_build_prevents_any_deletion_in_the_fast_profile_too() {
    let dir = Temp::new();
    let first = dir.put("native/target/fast/keep", b"first");
    let second = dir.put("native/target/release/keep", b"second");
    let cargo_lock = dir.put("native/target/release/.cargo-lock", b"");
    let active = File::options()
        .read(true)
        .write(true)
        .open(&cargo_lock)
        .unwrap();
    active.try_lock().unwrap();
    let cache = Cache::acquire(&dir.0).unwrap();
    assert!(matches!(cache.process(None, true), Err(Error::Busy)));
    assert_eq!(fs::read(first).unwrap(), b"first");
    assert_eq!(fs::read(second).unwrap(), b"second");
    active.unlock().unwrap(); // A parallel fork may still hold its pre-exec descriptor copy.
    drop(active);
    assert_eq!(cache.process(None, true).unwrap(), 11);
    assert!(cargo_lock.exists());
}

#[cfg(unix)]
fn link_dir(from: &Path, to: &Path) {
    std::os::unix::fs::symlink(from, to).unwrap();
}
#[cfg(windows)]
fn link_dir(from: &Path, to: &Path) {
    let output = Command::new("cmd")
        .args(["/C", "mklink", "/J"])
        .arg(to.to_string_lossy().replace('/', "\\"))
        .arg(from.to_string_lossy().replace('/', "\\"))
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
fn refuses_directory_links_and_junctions_before_deleting_anything() {
    for name in [
        "native",
        "native/target",
        "native/target/fast",
        "native/target/fast/nested",
    ] {
        let dir = Temp::new();
        let player = dir.put("player-data/level.dat", b"irreplaceable world");
        let outside = player.parent().unwrap();
        let link = dir.0.join(name);
        fs::create_dir_all(link.parent().unwrap()).unwrap();
        link_dir(outside, &link);
        let other = if name == "native" {
            dir.put("other-cache", b"other")
        } else {
            dir.put("native/target/release/must-survive", b"other")
        };
        match Cache::acquire(&dir.0) {
            Err(Error::Unsafe(_)) => assert_eq!(name, "native"),
            Ok(cache) => {
                assert!(matches!(cache.bytes(), Err(Error::Unsafe(_))));
                assert!(matches!(cache.process(None, true), Err(Error::Unsafe(_))));
            }
            Err(error) => panic!("{error:?}"),
        }
        assert_eq!(fs::read(&player).unwrap(), b"irreplaceable world");
        assert_eq!(fs::read(other).unwrap(), b"other");
        assert!(!outside.join(".build.lock").exists());
    }
}

#[test]
fn an_ancestor_redirect_cannot_remove_external_player_data() {
    let dir = Temp::new();
    let managed = dir.0.join("managed");
    let old = dir.0.join("previous-managed");
    let outside = dir.0.join("player-data");
    let original = dir.put("managed/native/target/fast/output", b"original cache");
    let player = dir.put("player-data/native/target/fast/world", b"player data");
    let cache = Cache::acquire(&managed).unwrap();
    match fs::rename(&managed, &old) {
        Ok(()) => link_dir(&outside, &managed),
        Err(error) => {
            // Windows can forbid renaming the ancestor while the lease is open. That OS
            // barrier also protects the player data; validate it instead of skipping the case.
            assert!(
                cfg!(windows) && error.kind() == io::ErrorKind::PermissionDenied,
                "{error}"
            );
            assert_eq!(fs::read(&original).unwrap(), b"original cache");
            assert_eq!(
                cache.process(None, true).unwrap(),
                b"original cache".len() as u64
            );
            assert_eq!(fs::read(&player).unwrap(), b"player data");
            return;
        }
    }
    assert!(matches!(cache.process(None, true), Err(Error::Unsafe(_))));
    assert_eq!(fs::read(player).unwrap(), b"player data");
    assert_eq!(
        fs::read(old.join(original.strip_prefix(managed).unwrap())).unwrap(),
        b"original cache"
    );
}

#[test]
fn unexpected_file_types_and_linked_records_fail_before_removing_outputs() {
    for wrong in [
        "native/target/release",
        "native/target/release/.cargo-lock",
        "native/built.json",
    ] {
        let dir = Temp::new();
        let artifact = dir.put("native/target/fast/keep", b"preserve");
        if wrong.ends_with("release") {
            dir.put(wrong, b"not a directory");
        } else {
            fs::create_dir_all(dir.0.join(wrong)).unwrap();
        }
        let cache = Cache::acquire(&dir.0).unwrap();
        assert!(matches!(cache.process(None, true), Err(Error::Unsafe(_))));
        assert_eq!(fs::read(artifact).unwrap(), b"preserve");
    }
}
