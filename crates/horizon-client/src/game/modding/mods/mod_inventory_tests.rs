use super::*;
use horizon_mod_package::selection::SelectedPackage;
use mod_api::{Hooks, ModEntry};
use mod_platform::testing::with_mods;

struct EmptyCode;
#[mod_api::__subscriptions]
impl Hooks for EmptyCode {}

fn selected(fixture: &Fixture, id: &str, code: bool, side: &str) -> SelectedPackage {
    // The smallest shared group member: `dylink.0` memory info and the three guest exports.
    let module = [
        b"\0asm\x01\0\0\0".as_slice(),
        b"\0\x0f\x08dylink.0\x01\x04\0\0\0\0",
        b"\x01\x04\x01\x60\0\0",
        b"\x03\x04\x03\0\0\0",
        b"\x07\x2e\x03\x0ehorizon_layout\0\0\x0ahorizon_in\0\x01\x0chorizon_hook\0\x02",
        b"\x0a\x0a\x03\x02\0\x0b\x02\0\x0b\x02\0\x0b",
    ]
    .concat();
    let wasm = if code {
        format!(
            "\n[wasm]\nsha512='{}'\ntoolchain='fixture'\n",
            horizon_mod_package::manifest::sha512_of(&module)
        )
    } else {
        String::new()
    };
    let manifest = format!(
        "id='{id}'\nname='{id}'\nversion='1'\napi='0.2'\nside='{side}'\nnamespaces=['shared_space']\ncapabilities=['registries']\n{wasm}"
    );
    let files: Vec<(&str, &[u8])> = if code {
        vec![
            ("mod.wasm", module.as_slice()),
            (
                "Cargo.toml",
                b"[package]\nname='inventory_fixture'\nversion='1.0.0'\n".as_slice(),
            ),
            ("src/lib.rs", b"pub struct Mod;".as_slice()),
        ]
    } else {
        Vec::new()
    };
    let path = fixture.0.join(format!("{id}.hmod"));
    std::fs::write(
        &path,
        horizon_mod_package::Package::write_files(&manifest, &files).unwrap(),
    )
    .unwrap();
    SelectedPackage {
        package: horizon_mod_package::Package::read(&path).unwrap(),
        path,
    }
}

#[test]
fn admission_uses_active_native_and_wasm_entries_and_accepted_content_not_startup_metadata() {
    let fixture = Fixture::new("inventory-admission");
    hmod(&fixture.0, "machine_sample");
    let sources = ModsState {
        native: Arc::new(fixture.runtime()),
        selected: vec![
            selected(&fixture, "wasm_mod", true, "both"),
            selected(&fixture, "client_code", true, "client"),
            selected(&fixture, "refused_code", true, "both"),
            selected(&fixture, "plain", false, "both"),
            selected(&fixture, "refused_content", false, "both"),
        ]
        .into(),
        ..Default::default()
    };
    with_mods(
        vec![
            ModEntry::new("machine_sample", Box::new(EmptyCode)),
            ModEntry::new("wasm_mod", Box::new(EmptyCode)),
            ModEntry::new("client_code", Box::new(EmptyCode)),
        ]
        .into(),
        || {
            mod_platform::__private::with_test_packages(&["refused_code", "shared_space"], || {
                assert!(
                    mod_api::__private::loaded_mods()
                        .get("refused_code")
                        .is_some()
                );
                let mut startup = sources.clone();
                let disabled =
                    std::collections::BTreeSet::from(["machine_sample".into(), "wasm_mod".into()]);
                startup.capture_code_switches(&disabled);
                assert!(mod_api::__private::mod_index_on(
                    mod_api::__private::mod_index("machine_sample").unwrap()
                ));
                assert_eq!(
                    startup
                        .enabled_inventory(|id| id == "plain")
                        .server_ids()
                        .collect::<Vec<_>>(),
                    ["plain"]
                );
                startup.apply_code_switches(&disabled);
                assert!(mod_api::__private::set_mod_enabled("machine_sample", true));
                assert!(mod_api::__private::set_mod_enabled("wasm_mod", true));
                assert_eq!(
                    startup
                        .enabled_inventory(|id| id == "plain")
                        .server_ids()
                        .collect::<Vec<_>>(),
                    ["machine_sample", "plain", "wasm_mod"]
                );
                let initial = sources.enabled_inventory(|id| id == "plain");
                assert_eq!(
                    initial.client_ids().collect::<Vec<_>>(),
                    ["client_code", "machine_sample", "plain", "wasm_mod"]
                );
                assert_eq!(
                    initial.server_ids().collect::<Vec<_>>(),
                    ["machine_sample", "plain", "wasm_mod"]
                );
                assert!(mod_api::__private::set_mod_enabled("machine_sample", false));
                assert!(mod_api::__private::set_mod_enabled("wasm_mod", false));
                let paused = sources.enabled_inventory(|id| id == "plain");
                assert_eq!(paused.server_ids().collect::<Vec<_>>(), ["plain"]);
                assert_eq!(
                    paused.client_ids().collect::<Vec<_>>(),
                    ["client_code", "plain"]
                );
                assert_eq!(
                    initial.server_ids().collect::<Vec<_>>(),
                    ["machine_sample", "plain", "wasm_mod"]
                );
            });
        },
    );
}


/// Capture metadata uses the same typed runtime and selected wasm provenance as loading.
#[test]
fn capture_metadata_distinguishes_content_native_wasm_and_unknown_code() {
    use horizon_perf_format::v1::ModKind;
    let fixture = Fixture::new("perf-inventory");
    hmod(&fixture.0, "machine_sample");
    let sources = ModsState {
        native: Arc::new(fixture.runtime()),
        selected: vec![selected(&fixture, "wasm_mod", true, "both")].into(),
        ..Default::default()
    };
    let inventory: Vec<_> = [
        ("plain", mod_api::PackageKind::Content),
        ("machine_sample", mod_api::PackageKind::Code),
        ("wasm_mod", mod_api::PackageKind::Code),
        ("builtin_code", mod_api::PackageKind::Code),
    ]
    .into_iter()
    .map(|(id, kind)| {
        mod_api::PackageInfo::new(
            id.to_owned(),
            "2.3".to_owned(),
            kind,
            mod_api::Side::Both,
            vec![id.to_owned()],
            vec![],
        )
    })
    .collect();
    let metadata = sources.perf_metadata(inventory.iter());
    assert_eq!(
        metadata
            .iter()
            .map(|m| (m.id.as_str(), m.version.as_str(), m.kind))
            .collect::<Vec<_>>(),
        vec![
            ("plain", "2.3", ModKind::Content as i32),
            ("machine_sample", "2.3", ModKind::Native as i32),
            ("wasm_mod", "2.3", ModKind::Wasm as i32),
            ("builtin_code", "2.3", ModKind::Unspecified as i32),
        ]
    );
    assert!(metadata.iter().all(|m| m.crate_name.is_empty()));
}
