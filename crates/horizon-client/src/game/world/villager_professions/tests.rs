//! End-to-end registration and root publication, with unique resource and save roots.
use super::*;
use mod_api::{
    DataPackFilesEvent, Hooks, Identifier, PoiKey, ProfessionDefinition, ProfessionKey,
    ProfessionWorkstation, RegisterVillagerProfessionsEvent, RegistrationContext, ServerHost,
    TradeSetKey,
};
use std::sync::atomic::{AtomicBool, Ordering};

fn definition() -> ProfessionDefinition {
    let id = |name| Identifier::parse(name).unwrap();
    ProfessionDefinition {
        key: ProfessionKey(id("test:engineer")),
        workstations: vec![ProfessionWorkstation {
            poi: PoiKey(id("test:assembler")),
            block: id("test:assembler"),
            properties: vec![],
        }],
        held_poi: vec![PoiKey(id("test:assembler"))],
        acquirable_poi: vec![PoiKey(id("test:assembler"))],
        requested_items: vec![],
        secondary_blocks: vec![],
        work_sound: None,
        trades: vec![(1, TradeSetKey(id("test:engineer")))],
    }
}
struct Engineer {
    valid: Arc<AtomicBool>,
    key: &'static str,
}
#[mod_api::__subscriptions]
impl Hooks for Engineer {
    fn register_villager_professions(
        &self,
        _: &RegistrationContext,
        event: &mut RegisterVillagerProfessionsEvent<'_>,
    ) {
        let mut value = definition();
        value.key = ProfessionKey(Identifier::parse(self.key).unwrap());
        event.professions.register(value);
    }
    fn data_pack_files(&self, _: &mut dyn ServerHost, event: &mut DataPackFilesEvent<'_>) {
        if self.valid.load(Ordering::SeqCst) {
            event.files.push((
                "trade_set/test:engineer".into(),
                br#"{"amount":1,"trades":["test:engineer_offer"],"random_sequence":"test:engineer"}"#.to_vec(),
            ));
            event.files.push(("villager_trade/test:engineer_offer".into(), br#"{"gives":{"id":"minecraft:iron_ingot","count":2},"wants":{"id":"minecraft:emerald","count":3},"max_uses":12,"xp":7}"#.to_vec()));
        }
    }
}
fn resource_root(scratch: &std::path::Path) -> std::path::PathBuf {
    let base = std::path::PathBuf::from(std::env::var_os("HORIZON_TEST_RESOURCES").unwrap());
    let module = scratch.join("module");
    std::fs::create_dir_all(module.join("data/test/horizon/block")).unwrap();
    std::fs::write(module.join("horizon-mod.toml"), "id = 'test'\nname = 'Profession fixture'\nversion = '1.0'\napi = '0.2'\nside = 'both'\ncapabilities = ['registries']\n").unwrap();
    std::fs::write(
        module.join("data/test/horizon/block/assembler.json"),
        r#"{"template":"minecraft:stone"}"#,
    )
    .unwrap();
    let package = horizon_mod_package::Package::read(&module).unwrap();
    let content = horizon_mod_package::Content::read(&module, &package.manifest).unwrap();
    let root = scratch.join("resources");
    horizon_client::mod_content::build(
        &base,
        std::path::Path::new(""),
        &[horizon_client::mod_content::ContentMod {
            id: "test".into(),
            content,
            jars: vec![],
        }],
        &root,
        &horizon_mod_package::enabled::EnabledMods::new([("test".into(), mod_api::Side::Both)]),
    )
    .unwrap();
    root
}
fn request(root: &std::path::Path) -> world_loading::WorldRequest {
    let mut value = world_loading::WorldRequest::new(
        "profession test",
        Some("test"),
        Some(1),
        true,
        None,
        Arc::new(horizon_client::gamerules::RuleRegistry::vanilla()),
    )
    .unwrap();
    value.save_root = root.into();
    value
}
fn fixture(mods: mod_api::Mods, run: impl FnOnce(&mut Game<'_>)) {
    let scratch = tempfile::tempdir().unwrap();
    let root = resource_root(scratch.path());
    mod_platform::testing::with_mods(mods, || {
        crate::game::native_entity_refs::tests::with_game_at(root, |game| {
            game.load_world(request(&scratch.path().join("save")))
                .unwrap();
            run(game);
        });
    });
}

fn refused(mods: mod_api::Mods, expected: &[&str]) {
    let scratch = tempfile::tempdir().unwrap();
    let root = resource_root(scratch.path());
    mod_platform::testing::with_mods(mods, || {
        crate::game::native_entity_refs::tests::with_game_at(root, |game| {
            let old = game.stations().professions.clone();
            let error = game
                .load_world(request(&scratch.path().join("save")))
                .unwrap_err()
                .to_string();
            for text in expected {
                assert!(error.contains(text), "missing {text} in {error}");
            }
            assert!(Arc::ptr_eq(&old, &game.stations().professions));
            assert_eq!(game.stations().professions.entries().len(), 15);
            assert_eq!(
                game.stations().professions.resolve("minecraft:farmer"),
                Some(5)
            );
            assert_eq!(game.stations().professions.resolve("test:engineer"), None);
            assert!(!game.stations().trades.sets.contains_key("test:engineer"));
        });
    });
}

fn wasm_engineer() -> mod_api::ModEntry {
    wasm_profession(definition(), "wasm_engineer")
}
fn wasm_profession(value: ProfessionDefinition, owner: &str) -> mod_api::ModEntry {
    use mod_api::wire::Writer;
    fn data(bytes: &[u8]) -> String {
        bytes.iter().map(|byte| format!("\\{byte:02x}")).collect()
    }
    let mut subscriptions = Writer::new();
    subscriptions.put(&vec![(
        "register_villager_professions".to_owned(),
        0i32,
        false,
    )]);
    let subscriptions = subscriptions.into_bytes();
    let mut declaration = Writer::new();
    declaration.put(&value);
    let declaration = declaration.into_bytes();
    let operation = horizon_mod_wasm::fixture_import_id("VillagerProfessions", "register").unwrap();
    let subscribed = horizon_mod_wasm::fixture_export_id("Hooks", "subscribed").unwrap();
    let hook =
        horizon_mod_wasm::fixture_export_id("Hooks", "register_villager_professions").unwrap();
    let std = wat::parse_str(
        r#"(module (@custom "dylink.0" "\01\04\00\00\00\00") (import "env" "memory" (memory 1)))"#,
    )
    .unwrap();
    let module = wat::parse_str(horizon_mod_wasm::fixture::by_name(&format!(r#"(module
        (@custom "dylink.0" "\01\04\00\00\00\00")
        (import "env" "memory" (memory 1))
        (import "env" "__indirect_function_table" (table 1 funcref))
        (import "horizon" "host" (func $host (param i32 i32 i32 i32 i32) (result i32)))
        (import "horizon" "host_reply" (func $reply (param i32)))
        (data (i32.const 2048) "{subscriptions}")
        (data (i32.const 4096) "{declaration}")
        (func (export "horizon_layout") (result i64) i64.const {layout})
        (func (export "horizon_in") (param i32) (result i32) i32.const 512)
        (func (export "horizon_hook") (param i32) (result i64)
            local.get 0 i32.const {subscribed} i32.eq if (result i64)
                i64.const {sub_reply}
            else local.get 0 i32.const {hook} i32.eq if (result i64)
                i32.const {operation} i32.const 4096 i32.const {length} i32.const 0 i32.const 0 call $host
                i32.const 0 i32.ne if unreachable end
                i64.const 0
            else i64.const 0 end end))"#,
            subscriptions=data(&subscriptions), declaration=data(&declaration), layout=*mod_api::wire::LAYOUT,
            sub_reply=(2048u64<<32)|subscriptions.len() as u64, length=declaration.len()), &[("VillagerProfessions", "register")])).unwrap();
    let manifest = horizon_mod_package::manifest::Manifest::parse(&format!("id = '{owner}'\nname = 'Wasm engineer'\nversion = '1.0.0'\napi = '0.2'\ncapabilities = ['registries']\n[wasm]\nsha512 = '{}'\ntoolchain = 'test'\nbuilt_with = 'test'\n", "a".repeat(128))).unwrap();
    let mut loaded = horizon_mod_wasm::load(
        &std,
        vec![horizon_mod_wasm::WasmPackage { manifest, module }],
    );
    assert!(loaded.refused.is_empty(), "{:?}", loaded.refused);
    loaded.initialize(&[]).unwrap();
    assert_eq!(loaded.mods.len(), 1);
    loaded.mods.remove(0)
}
struct TradeFiles;
#[mod_api::__subscriptions]
impl Hooks for TradeFiles {
    fn data_pack_files(&self, _: &mut dyn ServerHost, event: &mut DataPackFilesEvent<'_>) {
        event.files.push((
            "trade_set/test:engineer".into(),
            br#"{"amount":1,"trades":["test:engineer_offer"],"random_sequence":"test:engineer"}"#
                .to_vec(),
        ));
        event.files.push(("villager_trade/test:engineer_offer".into(), br#"{"gives":{"id":"minecraft:iron_ingot","count":2},"wants":{"id":"minecraft:emerald","count":3},"max_uses":12,"xp":7}"#.to_vec()));
    }
}

