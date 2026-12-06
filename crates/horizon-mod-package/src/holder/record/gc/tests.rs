use super::*;
use crate::runtime_leases::Registry;

#[cfg(unix)]
#[test]
fn closed_stdio_actor() {
    use std::os::fd::AsRawFd;
    let Some(root) = std::env::var_os("RECORD_GC_CLOSED_ROOT") else {
        return;
    };
    // SAFETY: isolated child process, no further standard IO is required.
    unsafe {
        for fd in 0..3 {
            libc::close(fd);
        }
    }
    let cleanup = Cleanup::existing(Path::new(&root)).unwrap();
    let dir = retained_dir(cleanup.data.open_dir_nofollow("run-records").unwrap()).unwrap();
    assert!(dir.as_raw_fd() > 2);
    assert_eq!(cleanup.collect_records().unwrap(), 1);
    std::process::exit(0);
}

#[test]
fn independent_owner_actor() {
    let Some(root) = std::env::var_os("RECORD_GC_OWNER_ROOT") else {
        return;
    };
    let _owner = Registry::existing(Path::new(&root)).unwrap();
    println!("OWNER_READY");
    std::io::stdout().flush().unwrap();
    let mut byte = [0];
    std::io::stdin().read_exact(&mut byte).unwrap();
}
