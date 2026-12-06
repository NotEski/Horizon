use super::*;
use std::{
    ffi::OsString,
    os::windows::{ffi::OsStrExt, fs::OpenOptionsExt, io::AsRawHandle},
};
use windows_sys::Win32::Foundation::{
    GetHandleInformation, SetHandleInformation, HANDLE_FLAG_INHERIT,
};

fn wait_for(path: &Path) {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
    while !path.exists() {
        assert!(
            std::time::Instant::now() < deadline,
            "actor rendezvous timed out"
        );
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
}

#[test]
fn actor() {
    if std::env::var_os("HORIZON_WINDOWS_LEASE_ACTOR").is_none() {
        return;
    }
    let numbers = std::env::var("HORIZON_RUNTIME_LEASE_HANDLES").unwrap();
    assert!(!numbers.is_empty());
    for number in numbers.split(',') {
        let handle = number.parse::<usize>().unwrap() as *mut std::ffi::c_void;
        let mut flags = 0;
        // SAFETY: GetHandleInformation only queries the candidate handle, never dereferences it.
        assert_ne!(unsafe { GetHandleInformation(handle, &mut flags) }, 0);
        assert_ne!(flags & HANDLE_FLAG_INHERIT, 0);
    }
    assert_ne!(std::env::var("HORIZON_RUNTIME_DATA_ROOT").unwrap(), "bogus");
    assert_eq!(
        std::env::var("HORIZON_WINDOWS_VALUE").unwrap(),
        "☃ = value\nline"
    );
    let values: Vec<Vec<u16>> = std::env::args_os()
        .map(|s| s.encode_wide().collect())
        .collect();
    let ready = std::path::PathBuf::from(std::env::var_os("HORIZON_WINDOWS_READY").unwrap());
    let staging = ready.with_extension("staging");
    std::fs::write(&staging, serde_json::to_vec(&values).unwrap()).unwrap();
    std::fs::rename(staging, ready).unwrap();
    wait_for(Path::new(
        &std::env::var_os("HORIZON_WINDOWS_STOP").unwrap(),
    ));
    std::process::exit(37);
}
