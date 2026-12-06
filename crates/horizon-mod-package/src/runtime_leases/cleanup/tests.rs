#[cfg(windows)]
#[test]
fn windows_open_reader_blocks_exclusive_gate_and_collection_shares_no_gate() {
    if isolated() {
        return;
    }
    let (root, registry) = setup();
    let reader = initialize_lock(&registry.directory, "gate");
    assert!(reader.is_err()); // permanent gate is never recreated
    let mut options = OpenOptions::new();
    options.read(true);
    let reader = registry.directory.open_with("gate", &options).unwrap();
    drop(registry);
    assert!(matches!(Cleanup::existing(root.path()), Err(Error::Busy)));
    drop(reader);
    let _cleanup = Cleanup::existing(root.path()).unwrap();
    let directory = open_directory(&root.path().join("run-leases")).unwrap();
    assert!(directory.open("gate").is_err());
}
