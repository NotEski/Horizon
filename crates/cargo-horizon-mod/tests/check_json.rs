use horizon_mod_package::Package;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{fs, process::Command};

#[test]
fn native_package_check_keeps_the_json_output_contract() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("greeter.hmod");
    let pin = "0123456789abcdef0123456789abcdef01234567";
    let manifest = format!(
        "id = 'greeter'\nname = 'Greeter'\nversion = '0.1.0'\napi = '0.2'\ncapabilities = ['registries']\n\
         [native]\ngame = '26.3'\nhorizon = '{pin}'\nmixins = '{pin}'\n"
    );
    let cargo = b"[package]\nname = 'greeter'\nversion = '0.1.0'\n\
                  [dependencies]\nhorizon-mod-api = { path = '.horizon/sdk/api/crates/horizon-mod-api' }\n";
    let bytes =
        Package::write_files(&manifest, &[("Cargo.toml", cargo), ("src/lib.rs", b"")]).unwrap();
    fs::write(&path, &bytes).unwrap();

    let output = Command::new(env!("CARGO_BIN_EXE_cargo-horizon-mod"))
        .arg("check")
        .arg(&path)
        .arg("--json")
        .output()
        .unwrap();

    assert!(output.status.success(), "{output:?}");
    assert_eq!(
        serde_json::from_slice::<Value>(&output.stdout).unwrap(),
        json!({
            "ok": true,
            "report": {
                "kind": "native-mod",
                "id": "greeter",
                "version": "0.1.0",
                "api": format!("native-1/{pin}/{pin}"),
                "side": null,
                "capabilities": [],
                "game": "26.3",
                "requires": [],
                "sha256": format!("{:x}", Sha256::digest(&bytes)),
                "size": bytes.len(),
                "signed": false,
                "wasm": false
            }
        })
    );
    assert!(output.stderr.is_empty(), "{output:?}");
}
