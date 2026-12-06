use super::*;

#[test]
fn unknown_farmland_base_is_a_typed_load_error() {
    let Some(base) = prepared() else { return };
    let scratch =
        std::env::temp_dir().join(format!("horizon-farmland-unknown-{}", std::process::id()));
    let _ = fs::remove_dir_all(&scratch);
    let m = folder_mod(
        &scratch,
        &[
            (
                "horizon-mod.toml",
                "id = \"soil\"\nname = \"Soil\"\nversion = \"0.1\"\napi = \"0.2\"\ncapabilities = [\"registries\"]\n",
            ),
            (
                "data/soil/horizon/block/farm.json",
                r#"{"template":"minecraft:farmland","base_block":"minecraft:missing_farmland_base"}"#,
            ),
        ],
    );
    let error = Plan::new(&base, &[m]).err().unwrap();
    assert!(error.downcast_ref::<UnknownBaseBlock>().is_some());
    fs::remove_dir_all(scratch).unwrap();
}
