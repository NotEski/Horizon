use super::*;
use std::{fs, sync::Mutex};
static SERIAL: Mutex<()> = Mutex::new(());
fn scratch() -> PathBuf {
    let path = std::env::temp_dir().join(format!(
        "horizon-modprofile-{}-{}",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    ));
    fs::create_dir_all(&path).unwrap();
    path
}
#[test]
fn modprofile_atomic_file_and_fixed_bytes() {
    let _serial = SERIAL.lock().unwrap();
    let dir = scratch();
    let bytes = br#"{"meta":{"version":37},"threads":[]}"#;
    let first = write_profile(&dir, 123, bytes).unwrap();
    assert_eq!(fs::read(dir.join(&first)).unwrap(), bytes);
    let parsed: serde_json::Value =
        serde_json::from_slice(&fs::read(dir.join(&first)).unwrap()).unwrap();
    assert_eq!(parsed["meta"]["version"], 37);
    let second = write_profile(&dir, 123, bytes).unwrap();
    assert_ne!(
        first, second,
        "sessions at one timestamp must not overwrite"
    );
    // Force failure before rename: durable writes must leave an existing target intact.
    let next = NEXT.load(Ordering::Relaxed);
    let target = dir
        .join("profiles")
        .join(format!("modprofile-456-{next}.json"));
    fs::write(&target, b"old complete profile").unwrap();
    fs::create_dir(target.with_file_name(format!("modprofile-456-{next}.json_new"))).unwrap();
    assert!(write_profile(&dir, 456, bytes).is_err());
    assert_eq!(fs::read(target).unwrap(), b"old complete profile");
    fs::remove_dir_all(dir).unwrap();
}
