use super::*;
use crate::{blocks::BlockFacts, items::Items};
use horizon_mod_package::manifest::JarRef;
use horizon_world::native_load_context::DataLoadOrigin;
#[path = "mod_content_biome_modifier_tests.rs"]
mod biome_modifier_tests;
#[path = "mod_content_block_entity_tests.rs"]
mod block_entity_tests;
#[path = "mod_content_block_state_properties_tests.rs"]
mod block_state_properties_tests;
#[path = "mod_content_block_state_tables_tests.rs"]
mod block_state_tables_tests;
#[path = "mod_content_farmland_tests.rs"]
mod farmland_tests;
#[path = "mod_content_jar_tests.rs"]
mod jar_tests;
#[path = "mod_content_shapes_tests.rs"]
mod shapes_tests;
#[path = "mod_content_structure_modifier_tests.rs"]
mod structure_modifier_tests;
#[path = "mod_content_tuple_shapes_tests.rs"]
mod tuple_shapes_tests;
/// A Java jar's assets are a pack layer under the mod's own files, in mod
/// order under the later mods. Passive assets stay in the jar, and the files
/// every pack stacks (atlases here) merge across vanilla, the jars and the
/// mods in that same order.
#[test]
fn a_mods_jars_layer_under_its_files_in_mod_order() {
    use std::io::Write as _;
    let scratch = std::env::temp_dir().join(format!("horizon-mod-jars-{}", std::process::id()));
    let _ = fs::remove_dir_all(&scratch);
    let base = scratch.join("base");
    small_base(&base);
    // `build` reads the base's registry tables even for a plan with no
    // blocks: a minimal facts pair satisfies it without the full export.
    fs::write(
        base.join("facts.json"),
        r#"{"states": [["minecraft:stone"]], "defaults": {"minecraft:stone": 0}}"#,
    )
    .unwrap();
    fs::write(
        base.join("gameplay-facts.json"),
        r#"{"states": [{"item": "minecraft:stone"}]}"#,
    )
    .unwrap();
    let vanilla_path = "assets/minecraft/textures/block/vanilla_path.png";
    fs::create_dir_all(base.join(vanilla_path).parent().unwrap()).unwrap();
    fs::write(base.join(vanilla_path), b"vanilla").unwrap();
    fs::create_dir_all(base.join("assets/minecraft/atlases")).unwrap();
    fs::write(
        base.join("assets/minecraft/atlases/blocks.json"),
        r#"{"sources": [{"type": "directory", "source": "block"}]}"#,
    )
    .unwrap();
    let atlas = |source: &str| format!("{{\"sources\": [{{\"source\": \"{source}\"}}]}}");
    // A jar in the store as the launcher names it: `<sha512>.jar`, with
    // entries in any namespace (a jar is not fenced as a mod's files are).
    let jar = |name: &str, entries: &[(&str, String)]| {
        let sha512 = format!("{}{}", "1".repeat(127), name.chars().last().unwrap());
        let file = scratch.join(format!("jars/{sha512}.jar"));
        fs::create_dir_all(file.parent().unwrap()).unwrap();
        let mut zip = zip::ZipWriter::new(fs::File::create(&file).unwrap());
        let options = zip::write::SimpleFileOptions::default();
        for (entry, text) in entries
            .iter()
            .chain(std::iter::once(&("Example.class", "dummy".to_owned())))
        {
            zip.start_file(*entry, options).unwrap();
            zip.write_all(text.as_bytes()).unwrap();
        }
        zip.finish().unwrap();
        JarRef::new(name.into(), "1.0".into(), sha512).unwrap()
    };
    let ported = |dir: &str, id: &str, files: &[(&str, String)], jars: Vec<JarRef>| {
        let mut m = folder_mod(
            &scratch.join(dir),
            &files
                .iter()
                .map(|(name, text)| (*name, text.as_str()))
                .chain(std::iter::once((
                    "horizon-mod.toml",
                    manifest(id, "").as_str(),
                )))
                .collect::<Vec<_>>(),
        );
        m.jars = jars;
        m
    };
    fn own<'a>(path: &'a str, text: &str) -> (&'a str, String) {
        (path, text.to_owned())
    }
    let atlas_file = |source: &str| ("assets/minecraft/atlases/blocks.json", atlas(source));
    let jar_a = jar(
        "porteda",
        &[
            own("assets/alpha/own_and_jar.png", "jar-a"),
            own("assets/alpha/own_only.png", "jar-a"),
            own(vanilla_path, "jar-a-mc"),
            atlas_file("jar_a"),
        ],
    );
    let jar_b = jar(
        "portedb",
        &[
            own("assets/alpha/own_and_jar.png", "jar-b"),
            own("assets/beta/only_jar.png", "jar-b-only"),
            atlas_file("jar_b"),
        ],
    );
    let alpha = ported(
        "alpha",
        "alpha",
        &[
            own("assets/alpha/own_and_jar.png", "mod-a"),
            own("assets/alpha/own_only.png", "mod-a"),
            atlas_file("mod_a"),
        ],
        vec![jar_a.clone()],
    );
    let beta = ported(
        "beta",
        "beta",
        &[own("assets/beta/own.png", "mod-b"), atlas_file("mod_b")],
        vec![jar_b.clone()],
    );
    let root = scratch.join("root");
    let mods = [alpha, beta];
    let warnings = build_fixture(&base, &scratch.join("jars"), &mods, &root).unwrap();
    let resources = resolved_resources(
        &base,
        root.clone(),
        &scratch.join("jars"),
        &mods,
        scratch.join("cache"),
    )
    .unwrap();
    assert!(!root.join("assets/alpha").exists());
    assert!(!root.join("assets/beta").exists());
    let mut listed = warnings.clone();
    listed.sort();
    assert_eq!(
        listed,
        [
            "mod alpha: jar porteda also provides assets/alpha/own_and_jar.png; the mod's own file wins",
            "mod alpha: jar porteda also provides assets/alpha/own_only.png; the mod's own file wins",
        ]
    );
    // A mod's own files win over its jars; a later mod's jar wins over an
    // earlier mod's own file; a jar wins over vanilla.
    assert_eq!(
        resources
            .source()
            .read("assets/alpha/own_only.png")
            .unwrap(),
        b"mod-a"
    );
    assert_eq!(
        resources
            .source()
            .read("assets/alpha/own_and_jar.png")
            .unwrap(),
        b"jar-b"
    );
    assert_eq!(resources.source().read(vanilla_path).unwrap(), b"jar-a-mc");
    assert_eq!(
        resources.source().read("assets/beta/only_jar.png").unwrap(),
        b"jar-b-only"
    );
    // The stacked files merge across vanilla, the jars and the mods in the
    // same order, and no root Java bytecode leaves the jar.
    let sources: Vec<_> = serde_json::from_slice::<serde_json::Value>(
        &resources
            .source()
            .read("assets/minecraft/atlases/blocks.json")
            .unwrap(),
    )
    .unwrap()["sources"]
        .as_array()
        .unwrap()
        .iter()
        .map(|s| s["source"].as_str().unwrap().to_owned())
        .collect();
    assert_eq!(sources, ["block", "jar_a", "mod_a", "jar_b", "mod_b"]);
    assert!(!root.join("Example.class").exists());
    // A mod without its own files still layers its jar, under an earlier
    // mod's own files.
    let root = scratch.join("root2");
    let mods = [
        ported(
            "alpha2",
            "alpha",
            &[own("assets/alpha/own.png", "mod-a")],
            vec![jar_a],
        ),
        ported("beta-empty", "beta", &[], vec![jar_b]),
    ];
    build_fixture(&base, &scratch.join("jars"), &mods, &root).unwrap();
    let resources = resolved_resources(
        &base,
        root.clone(),
        &scratch.join("jars"),
        &mods,
        scratch.join("cache"),
    )
    .unwrap();
    assert!(resources.source().contains("assets/alpha/own.png"));
    assert!(!root.join("assets/alpha").exists());
    assert_eq!(
        resources.source().read("assets/beta/only_jar.png").unwrap(),
        b"jar-b-only"
    );
    let _ = fs::remove_dir_all(&scratch);
}

/// An absent original refuses publication before either the tables or the
/// decoded pack root exists.
#[test]
fn a_missing_jar_refuses_the_whole_load_before_decoded_output() {
    let scratch =
        std::env::temp_dir().join(format!("horizon-mod-jar-missing-{}", std::process::id()));
    let _ = fs::remove_dir_all(&scratch);
    let base = scratch.join("base");
    small_base(&base);
    // `build` reads the base's registry tables even for a plan with no
    // blocks: a minimal facts pair satisfies it without the full export.
    fs::write(
        base.join("facts.json"),
        r#"{"states": [["minecraft:stone"]], "defaults": {"minecraft:stone": 0}}"#,
    )
    .unwrap();
    fs::write(
        base.join("gameplay-facts.json"),
        r#"{"states": [{"item": "minecraft:stone"}]}"#,
    )
    .unwrap();
    let shared = "assets/alpha/textures/block/own.png";
    let mut m = folder_mod(
        &scratch.join("alpha"),
        &[
            ("horizon-mod.toml", &manifest("alpha", "")),
            (shared, "own"),
        ],
    );
    m.jars = vec![JarRef::new("porteda".into(), "1.0".into(), "2".repeat(128)).unwrap()];
    let root = scratch.join("root");
    let error = build_fixture(
        &base,
        &scratch.join("jars"),
        std::slice::from_ref(&m),
        &root,
    )
    .unwrap_err();
    let missing = error
        .downcast_ref::<horizon_mod_package::manifest::MissingJar>()
        .unwrap();
    assert_eq!(missing.owners, ["alpha"]);
    assert_eq!(missing.jar, m.jars[0]);
    assert_eq!(missing.path, m.jars[0].cache_path(&scratch.join("jars")));
    assert!(!root.exists());
    assert!(!scratch.join("root-tables").exists());
    let _ = fs::remove_dir_all(&scratch);
}

use std::sync::Arc;

#[test]
fn state_light_compiles_in_final_order_and_relights_across_a_chunk_boundary() {
    use crate::{
        chunk::Chunk,
        light::{self, LightChanges, LightTables},
    };
    use horizon_world::{
        level::GameplayStateSource,
        registry::{BlockRegistry, BlockStateId},
    };
    use std::collections::HashMap;
    let declaration = r#"{"template":"minecraft:test","item":false,"properties":{"light":3},
      "state_properties":{"mode":{"type":"enum","values":["off","dim","bright"]}},
      "outline_context_shapes":{"item":{"properties":["mode"],"values":{
        "dim":[[0,0,0,0.5,1,1]]},"default":[]}},
      "state_light":{"properties":["mode","axis"],"values":{
        "dim,x":8,"dim,y":9,"bright,x":15,"bright,y":12},"default":0}}"#;
    let (base, mods) = block_base_of(
        "state-light-propagation",
        &[declaration],
        r#"{"states":[
      ["minecraft:air",false,false,"",{"id":"minecraft:air"}],
      ["minecraft:test",false,false,"",{"id":"minecraft:test","properties":{"axis":"x"}}],
      ["minecraft:test",false,false,"",{"id":"minecraft:test","properties":{"axis":"y"}}]],
      "defaults":{"minecraft:air":0,"minecraft:test":1}}"#,
    );
    let plan = Plan::new(&base, &mods).unwrap();
    let mut facts: J = read_json(&base.join("facts.json")).unwrap();
    let mut gameplay: J = read_json(&base.join("gameplay-facts.json")).unwrap();
    let Some(J::Arr(rows)) = gameplay.at("states") else {
        unreachable!()
    };
    for (i, row) in rows.iter_mut().enumerate() {
        row.set("id", J::Num(i.into()));
        row.set("emission", J::Num(if i == 0 { 0 } else { 3 }.into()));
    }
    plan.json("facts.json", &mut facts).unwrap();
    plan.json("gameplay-facts.json", &mut gameplay).unwrap();
    fs::write(
        base.join("gameplay-facts.json"),
        serde_json::to_vec(&gameplay).unwrap(),
    )
    .unwrap();
    let registry =
        BlockRegistry::from_facts_json(serde_json::to_vec(&facts).unwrap().as_slice()).unwrap();
    let blocks: BTreeSet<_> = (0..registry.len())
        .map(|i| {
            registry
                .state(BlockStateId(i as u32))
                .unwrap()
                .name
                .as_str()
        })
        .collect();
    let blocks: Vec<_> = blocks
        .iter()
        .map(|name| serde_json::json!({"name":name,"class":["Block"]}))
        .collect();
    let behaviours = serde_json::json!({
        "states": vec![serde_json::json!([0,0]);registry.len()],"blocks":blocks
    });
    let (facts, projection) =
        BlockFacts::load_with_projection(&base, &registry, &behaviours, false).unwrap();
    assert_eq!(
        facts.get(BlockStateId(1)).emission,
        3,
        "the template is unchanged"
    );
    let tables = LightTables::new(&facts);
    let mut by_state = BTreeMap::new();
    for i in 3..registry.len() as u32 {
        let state = registry.state(BlockStateId(i)).unwrap();
        let key = (
            state.properties["axis"].as_str(),
            state.properties["mode"].as_str(),
        );
        let expected = match key {
            (_, "off") => 0,
            ("x", "dim") => 8,
            ("y", "dim") => 9,
            ("x", "bright") => 15,
            ("y", "bright") => 12,
            _ => unreachable!(),
        };
        assert_eq!(facts.get(BlockStateId(i)).emission, expected);
        assert_eq!(
            projection[i as usize].unsigned("emission"),
            u64::from(expected)
        );
        assert_eq!(tables.emission(i), expected);
        let item_outline = &plan.blocks[0].context_shapes["outline_item"][(i - 3) as usize];
        assert_eq!(
            item_outline.bounds().map(|bounds| bounds.max(Axis::X)),
            (key.1 == "dim").then_some(0.5)
        );
        by_state.insert(key, i);
    }
    let off = by_state[&("x", "off")];
    let dim = by_state[&("x", "dim")];
    let bright = by_state[&("x", "bright")];
    assert!(tables.differs(dim, bright));
    assert!(tables.differs(bright, off));
    let mut world = HashMap::new();
    for z in -1..=1 {
        for x in -1..=1 {
            let mut chunk = Chunk::empty(x, z);
            if (x, z) == (0, 0) {
                chunk.set(15, 64, 8, dim);
            }
            world.insert((x, z), Arc::new(chunk));
        }
    }
    let lit: Vec<_> = world
        .keys()
        .map(|&(x, z)| {
            let region = std::array::from_fn(|dz| {
                std::array::from_fn(|dx| {
                    world
                        .get(&(x + dx as i32 - 1, z + dz as i32 - 1))
                        .map(AsRef::as_ref)
                })
            });
            let mut chunk = (*world[&(x, z)]).clone();
            light::apply_lighting(&mut chunk, light::light_chunk(&region, &tables, false));
            chunk.lit = true;
            ((x, z), Arc::new(chunk))
        })
        .collect();
    world = lit.into_iter().collect();
    let level = |world: &HashMap<(i32, i32), Arc<Chunk>>, x: i32| {
        world[&(x >> 4, 0)].light(x & 15, 64, 8) & 15
    };
    assert_eq!((level(&world, 15), level(&world, 16)), (8, 7));
    for (state, expected) in [(bright, 15u8), (off, 0u8)] {
        Arc::make_mut(world.get_mut(&(0, 0)).unwrap()).set(15, 64, 8, state);
        let mut changed = LightChanges::default();
        light::relight(
            &mut world,
            &tables,
            false,
            &[(15, 64, 8)],
            false,
            &mut changed,
        );
        assert_eq!(
            (level(&world, 15), level(&world, 16)),
            (expected, expected.saturating_sub(1))
        );
        assert!(!changed.is_empty());
    }
    fs::remove_dir_all(base.parent().unwrap()).unwrap();
}

#[test]
fn state_light_rejects_unknown_unreachable_and_uncovered_state_tuples() {
    for (i, spec) in [
        r#"{"property":"missing","default":0}"#,
        r#"{"property":"axis","values":{"x":1}}"#,
        r#"{"property":"axis","values":{"x":1,"z":2},"default":0}"#,
    ]
    .iter()
    .enumerate()
    {
        let declaration = format!(r#"{{"template":"minecraft:test","state_light":{spec}}}"#);
        let (base, mods) = block_base(&format!("state-light-selection-{i}"), &[&declaration]);
        assert!(Plan::new(&base, &mods).is_err(), "{spec}");
        fs::remove_dir_all(base.parent().unwrap()).unwrap();
    }
    for (i, light) in ["", r#", "properties":{"light":4}"#].iter().enumerate() {
        let declaration = format!(r#"{{"template":"minecraft:test"{light}}}"#);
        let (base, mods) = block_base(&format!("state-light-absent-{i}"), &[&declaration]);
        let plan = Plan::new(&base, &mods).unwrap();
        let mut doc: J =
            serde_json::from_str(r#"{"states":[{"emission":6},{"emission":7}]}"#).unwrap();
        plan.json("gameplay-facts.json", &mut doc).unwrap();
        let expected = if i == 0 { vec![6, 7] } else { vec![4, 4] };
        let doc = serde_json::to_value(doc).unwrap();
        assert_eq!(doc["states"][2]["emission"], expected[0]);
        assert_eq!(doc["states"][3]["emission"], expected[1]);
        fs::remove_dir_all(base.parent().unwrap()).unwrap();
    }
}

#[test]
fn state_light_from_native_declarations_invalidates_the_content_cache() {
    let (base, mut mods) = block_base(
        "state-light-cache",
        &[r#"{"template":"minecraft:test","state_light":{"default":8}}"#],
    );
    fs::write(base.join("horizon-resources.json"), b"{}").unwrap();
    let initial = stamp(&base, &base.join("jars"), &mods, &fixture_inventory(&mods)).unwrap();
    let declaration = &mut mods[0].content.blocks[0];
    declaration.state_light.as_mut().unwrap().default = Some(15);
    assert_ne!(
        stamp(&base, &base.join("jars"), &mods, &fixture_inventory(&mods)).unwrap(),
        initial
    );
    mods[0].content.blocks[0]
        .state_light
        .as_mut()
        .unwrap()
        .default = Some(8);
    assert_eq!(
        stamp(&base, &base.join("jars"), &mods, &fixture_inventory(&mods)).unwrap(),
        initial
    );
    fs::remove_dir_all(base.parent().unwrap()).unwrap();
}

#[test]
fn block_compiles_ordinary_bindings_without_changing_components() {
    use horizon_mod_package::content::Item;
    let (base, mut mods) = block_base(
        "place-block-bindings",
        &[r#"{"template":"minecraft:test","item":false}"#],
    );
    let item = |id: &str, target: Option<&str>| Item {
        id: id.into(),
        template: "minecraft:test".into(),
        block: target.map(str::to_owned),
        ..Default::default()
    };
    mods[0]
        .content
        .declare(
            &[],
            &[
                item("testmod:empty", Some("testmod:test")),
                item("testmod:filled", Some("testmod:test")),
                item("testmod:vanilla", Some("minecraft:test")),
                item("testmod:plain", None),
            ],
        )
        .unwrap();
    let plan = Plan::new(&base, &mods).unwrap();
    let mut behaviours:J=serde_json::from_str(r#"{"states":[{},{}],"blocks":[],"items":{"minecraft:test":{"class":["Item"],"fields":{}}}}"#).unwrap();
    plan.json("block-behaviours.json", &mut behaviours).unwrap();
    let behaviours = serde_json::to_value(behaviours).unwrap();
    for name in ["empty", "filled", "vanilla"] {
        let binding = &behaviours["items"][format!("testmod:{name}")];
        assert_eq!(binding["class"], serde_json::json!(["BlockItem", "Item"]));
        assert_eq!(
            binding["fields"]["block"],
            if name == "vanilla" {
                "minecraft:test"
            } else {
                "testmod:test"
            }
        );
    }
    assert_eq!(
        behaviours["items"]["testmod:plain"]["class"],
        serde_json::json!(["Item"])
    );
    let mut components:J=serde_json::from_str(r#"{"minecraft:test":{"minecraft:max_stack_size":16,"minecraft:item_model":"minecraft:test"}}"#).unwrap();
    plan.json("items.json", &mut components).unwrap();
    let components = serde_json::to_value(components).unwrap();
    assert_eq!(components["testmod:empty"]["minecraft:max_stack_size"], 16);
    assert_eq!(
        components["testmod:empty"]["minecraft:item_model"],
        "testmod:empty"
    );
    drop(plan);
    for target in ["testmod:missing", "testmod:plain", "minecraft:missing"] {
        mods[0].content.items[0].block = Some(target.into());
        assert!(
            Plan::new(&base, &mods)
                .err()
                .unwrap()
                .to_string()
                .contains("not a block")
        );
    }
    fs::remove_dir_all(base.parent().unwrap()).unwrap();
}

#[test]
fn renames_ids_keys_and_states() {
    let mut r = Rename::new("minecraft:iron_block", "ruby:ruby_block");
    r.states = 10..12;
    r.first = 100;
    assert_eq!(
        r.string("minecraft:iron_block").as_deref(),
        Some("ruby:ruby_block")
    );
    assert_eq!(
        r.string("Block{minecraft:iron_block}").as_deref(),
        Some("Block{ruby:ruby_block}")
    );
    assert_eq!(
        r.string("block.minecraft.iron_block").as_deref(),
        Some("block.ruby.ruby_block")
    );
    assert_eq!(r.string("minecraft:iron_blocks"), None);
    assert_eq!(r.string("block.minecraft.iron_bars"), None);
    assert_eq!(
        (r.id(9), r.id(10), r.id(11), r.id(12)),
        (None, Some(100), Some(101), None)
    );
}

#[test]
fn json_keeps_key_order_and_numbers() {
    let text = r#"{"z":1,"a":[0.6,5.0,-1,{"m":null,"b":true}],"k":"v"}"#;
    let doc: J = serde_json::from_str(text).unwrap();
    assert_eq!(serde_json::to_string(&doc).unwrap(), text);
}

#[test]
fn item_components_patch_the_template_entry() {
    let mut entry: J =
        serde_json::from_str(r#"{"minecraft:max_damage": 250, "minecraft:repairable": {}}"#)
            .unwrap();
    let known: BTreeSet<String> = [
        "minecraft:max_damage",
        "minecraft:repairable",
        "minecraft:food",
    ]
    .map(str::to_owned)
    .into();
    let patch = |text: &str| -> Vec<(String, J)> {
        let J::Obj(o) = serde_json::from_str(text).unwrap() else {
            unreachable!()
        };
        o
    };
    patch_components(
        &mut entry,
        &patch(r#"{"minecraft:max_damage": 900, "!minecraft:repairable": {}, "minecraft:food": {"nutrition": 4}}"#),
        &known,
    )
    .unwrap();
    assert_eq!(
        serde_json::to_string(&entry).unwrap(),
        r#"{"minecraft:max_damage":900,"minecraft:food":{"nutrition":4}}"#
    );
    for typo in [r#"{"minecraft:fod": {}}"#, r#"{"!minecraft:fod": {}}"#] {
        let e = patch_components(&mut entry, &patch(typo), &known).unwrap_err();
        assert_eq!(e, "minecraft:fod is not a known component type");
    }
}

#[test]
fn creative_tabs_keep_vanilla_items_missing_from_search() {
    let tab = horizon_mod_package::content::CreativeTab {
        id: "test:restricted".into(),
        title: "Restricted".into(),
        icon: "minecraft:barrier".into(),
        items: [
            "minecraft:barrier",
            "minecraft:command_block",
            "minecraft:written_book",
            "minecraft:knowledge_book",
        ]
        .map(str::to_owned)
        .into(),
    };
    let plan = Plan {
        blocks: Vec::new(),
        items: Vec::new(),
        vanilla_items: tab.items.iter().cloned().collect(),
        effects: Vec::new(),
        fluids: Vec::new(),
        entity_types: Vec::new(),
        block_entity_types: Vec::new(),
        block_entity_factories: BTreeMap::new(),
        menu_types: Vec::new(),
        vanilla_contexts: BTreeMap::new(),
        warnings: Vec::new(),
        states: 0,
        defaults: BTreeMap::new(),
        sounds: BTreeMap::new(),
        tabs: vec![&tab],
        names: BTreeMap::new(),
    };
    let mut doc: J = serde_json::from_str(
        r#"{"tabs":[{"type":"SEARCH","items":["{count:1,id:\"minecraft:stone\"}"]}]}"#,
    )
    .unwrap();
    plan.creative_tabs(&mut doc).unwrap();
    let doc: serde_json::Value = serde_json::to_value(doc).unwrap();
    assert_eq!(
        doc["tabs"][1]["items"],
        serde_json::json!([
            "{count:1,id:\"minecraft:barrier\"}",
            "{count:1,id:\"minecraft:command_block\"}",
            "{count:1,id:\"minecraft:written_book\"}",
            "{count:1,id:\"minecraft:knowledge_book\"}",
        ])
    );
}

/// A block item's patch goes over its template block's item, and a type no
/// vanilla item has fails the build.
#[test]
fn block_items_patch_their_template_item() {
    let scratch = std::env::temp_dir().join(format!("horizon-block-item-{}", std::process::id()));
    let _ = fs::remove_dir_all(&scratch);
    let base = scratch.join("base");
    fs::create_dir_all(&base).unwrap();
    fs::write(
        base.join("facts.json"),
        r#"{"states": [["minecraft:iron_block"]], "defaults": {"minecraft:iron_block": 0}}"#,
    )
    .unwrap();
    fs::write(
        base.join("gameplay-facts.json"),
        r#"{"states": [{"item": "minecraft:iron_block"}]}"#,
    )
    .unwrap();
    let items = r##"{"minecraft:iron_block": {"minecraft:max_stack_size": 64,
        "minecraft:item_name": {"translate": "block.minecraft.iron_block"}},
        "minecraft:netherite_block": {"minecraft:damage_resistant": {"types": "#minecraft:is_fire"}}}"##;
    let block = |dir: &str, components: &str| {
        folder_mod(
            &scratch.join(dir),
            &[
                ("horizon-mod.toml", &manifest("ruby", "")),
                (
                    "data/ruby/horizon/block/ruby_block.json",
                    &format!(
                        r#"{{"template": "minecraft:iron_block", "components": {components}}}"#
                    ),
                ),
            ],
        )
    };
    let mods = [block(
        "ruby",
        r##"{"minecraft:max_stack_size": 16, "minecraft:damage_resistant": {"types": "#minecraft:is_fire"}}"##,
    )];
    let mut doc: J = serde_json::from_str(items).unwrap();
    Plan::new(&base, &mods)
        .unwrap()
        .json("items.json", &mut doc)
        .unwrap();
    let doc: serde_json::Value = serde_json::to_value(&doc).unwrap();
    assert_eq!(
        doc["ruby:ruby_block"],
        serde_json::json!({"minecraft:max_stack_size": 16,
            "minecraft:item_name": {"translate": "block.ruby.ruby_block"},
            "minecraft:damage_resistant": {"types": "#minecraft:is_fire"}})
    );
    assert_eq!(doc["minecraft:iron_block"]["minecraft:max_stack_size"], 64);
    let mods = [block("typo", r#"{"minecraft:fod": {}}"#)];
    let mut doc: J = serde_json::from_str(items).unwrap();
    let e = Plan::new(&base, &mods)
        .unwrap()
        .json("items.json", &mut doc)
        .unwrap_err();
    assert_eq!(
        e.to_string(),
        "ruby:ruby_block: minecraft:fod is not a known component type"
    );
    fs::remove_dir_all(scratch).unwrap();
}

#[test]
fn a_mods_atlas_sources_follow_vanillas() {
    let vanilla = r#"{"sources": [{"type": "directory", "source": "block", "prefix": "block/"}]}"#;
    let more = [serde_json::json!({"type": "directory", "source": "mek_chemical"})];
    let merged: serde_json::Value = serde_json::from_slice(
        &crate::packs::append_atlas_sources(Some(vanilla), &more, "a").unwrap(),
    )
    .unwrap();
    let sources: Vec<_> = merged["sources"]
        .as_array()
        .unwrap()
        .iter()
        .map(|s| s["source"].as_str().unwrap())
        .collect();
    assert_eq!(sources, ["block", "mek_chemical"]);
}

/// Registry IDs and state IDs must not depend on package discovery order.
#[test]
fn allocated_ids_follow_mod_and_entry_order_after_vanilla() {
    let scratch = std::env::temp_dir().join(format!("horizon-mod-order-{}", std::process::id()));
    let _ = fs::remove_dir_all(&scratch);
    let base = scratch.join("base");
    fs::create_dir_all(&base).unwrap();
    fs::write(
        base.join("facts.json"),
        r#"{"states": [["minecraft:iron_block"], ["minecraft:iron_block"], ["minecraft:stone"]],
            "defaults": {"minecraft:iron_block": 0, "minecraft:stone": 2}}"#,
    )
    .unwrap();
    fs::write(
        base.join("gameplay-facts.json"),
        r#"{"states": [{"item":"minecraft:iron_block"}, {"item":"minecraft:iron_block"},
            {"item":"minecraft:stone"}]}"#,
    )
    .unwrap();
    fs::write(
        base.join("items.json"),
        r#"{"minecraft:stone": {}, "minecraft:iron_block": {}}"#,
    )
    .unwrap();
    fs::write(
        base.join("registries.json"),
        r#"{"minecraft:item":{"entries":{"minecraft:stone":{"protocol_id":4},
            "minecraft:iron_block":{"protocol_id":9}}},
            "minecraft:block":{"entries":{"minecraft:stone":{"protocol_id":7},
            "minecraft:iron_block":{"protocol_id":11}}},
            "minecraft:mob_effect":{"entries":{"minecraft:speed":{"protocol_id":0},
            "minecraft:luck":{"protocol_id":25}}},
            "minecraft:fluid":{"entries":{"minecraft:empty":{"protocol_id":0},
            "minecraft:flowing_water":{"protocol_id":1},"minecraft:water":{"protocol_id":2},
            "minecraft:flowing_lava":{"protocol_id":3},"minecraft:lava":{"protocol_id":4}}},
            "minecraft:block_entity_type":{"entries":{"minecraft:chest":{"protocol_id":1}}}}"#,
    )
    .unwrap();
    fs::create_dir_all(base.join("assets/minecraft/blockstates")).unwrap();
    fs::write(
        base.join("assets/minecraft/blockstates/iron_block.json"),
        "{}",
    )
    .unwrap();
    fs::write(base.join("assets/minecraft/blockstates/stone.json"), "{}").unwrap();
    let ruby = folder_mod(
        &scratch.join("ruby"),
        &[
            ("horizon-mod.toml", &manifest("ruby", "")),
            (
                "data/ruby/horizon/block/zblock.json",
                r#"{"template":"minecraft:stone"}"#,
            ),
            (
                "data/ruby/horizon/item/aitem.json",
                r#"{"template":"minecraft:stone"}"#,
            ),
            (
                "data/ruby/horizon/mob_effect/glow.json",
                r#"{"category":"beneficial","color":16711680}"#,
            ),
            (
                "data/ruby/horizon/fluid/honey.json",
                r#"{"sprite":"ruby:block/h"}"#,
            ),
        ],
    );
    let alpha = folder_mod(
        &scratch.join("alpha"),
        &[
            ("horizon-mod.toml", &manifest("alpha", "")),
            (
                "data/alpha/horizon/block/zblock.json",
                r#"{"template":"minecraft:iron_block"}"#,
            ),
            (
                "data/alpha/horizon/item/aitem.json",
                r#"{"template":"minecraft:stone"}"#,
            ),
            (
                "data/alpha/horizon/mob_effect/zap.json",
                r#"{"category":"harmful","color":255}"#,
            ),
            (
                "data/alpha/horizon/mob_effect/dull.json",
                r#"{"category":"neutral","color":0}"#,
            ),
            (
                "data/alpha/horizon/fluid/molten/tin.json",
                r#"{"sprite":"alpha:block/s"}"#,
            ),
        ],
    );
    let mut mods = vec![ruby, alpha];
    mods[0].content.block_entity_types.push(BlockEntityType {
        id: "ruby:machine".into(),
        blocks: vec!["alpha:zblock".into()],
    });
    mods[1].content.block_entity_types.push(BlockEntityType {
        id: "alpha:machine".into(),
        blocks: vec!["ruby:zblock".into()],
    });
    for index in 0..2 {
        let plan = Plan::new(&base, &mods).unwrap();
        let blocks: Vec<_> = plan
            .blocks
            .iter()
            .map(|block| {
                (
                    block.decl.id.as_str(),
                    block.rename.first,
                    block.rename.states.len(),
                )
            })
            .collect();
        assert_eq!(blocks, [("alpha:zblock", 3, 2), ("ruby:zblock", 5, 1)]);
        let items: Vec<_> = plan
            .items
            .iter()
            .map(|item| item.rename.to.as_str())
            .collect();
        assert_eq!(
            items,
            ["alpha:aitem", "alpha:zblock", "ruby:aitem", "ruby:zblock"]
        );

        // Exercise the same registry rewrite the game and server read.
        let mut registry: J = serde_json::from_str(
            r#"{"minecraft:item":{"entries":{"minecraft:stone":{"protocol_id":4},
                "minecraft:iron_block":{"protocol_id":9}}},
                "minecraft:block":{"entries":{"minecraft:stone":{"protocol_id":7},
                "minecraft:iron_block":{"protocol_id":11}}},
                "minecraft:mob_effect":{"entries":{"minecraft:speed":{"protocol_id":0},
                "minecraft:luck":{"protocol_id":25}}},
                "minecraft:fluid":{"entries":{"minecraft:empty":{"protocol_id":0},
                "minecraft:flowing_water":{"protocol_id":1},"minecraft:water":{"protocol_id":2},
                "minecraft:flowing_lava":{"protocol_id":3},"minecraft:lava":{"protocol_id":4}}},
                "minecraft:block_entity_type":{"entries":{"minecraft:chest":{"protocol_id":1}}}}"#,
        )
        .unwrap();
        plan.json("registries.json", &mut registry).unwrap();
        let registry: serde_json::Value =
            serde_json::from_str(&serde_json::to_string(&registry).unwrap()).unwrap();
        let id = |kind: &str, name: &str| {
            registry[kind]["entries"][name]["protocol_id"]
                .as_u64()
                .unwrap()
        };
        assert_eq!(id("minecraft:item", "minecraft:stone"), 4);
        assert_eq!(id("minecraft:item", "minecraft:iron_block"), 9);
        assert_eq!(id("minecraft:item", "alpha:aitem"), 10);
        assert_eq!(id("minecraft:item", "alpha:zblock"), 11);
        assert_eq!(id("minecraft:item", "ruby:aitem"), 12);
        assert_eq!(id("minecraft:item", "ruby:zblock"), 13);
        assert_eq!(id("minecraft:block", "minecraft:stone"), 7);
        assert_eq!(id("minecraft:block", "minecraft:iron_block"), 11);
        assert_eq!(id("minecraft:block", "alpha:zblock"), 12);
        assert_eq!(id("minecraft:block", "ruby:zblock"), 13);
        // Only declared block entity types get IDs, sorted independently of blocks.
        assert_eq!(id("minecraft:block_entity_type", "minecraft:chest"), 1);
        assert_eq!(id("minecraft:block_entity_type", "alpha:machine"), 2);
        assert_eq!(id("minecraft:block_entity_type", "ruby:machine"), 3);
        assert!(registry["minecraft:block_entity_type"]["entries"]["alpha:zblock"].is_null());
        assert!(registry["minecraft:block_entity_type"]["entries"]["ruby:zblock"].is_null());

        assert_eq!(id("minecraft:mob_effect", "minecraft:luck"), 25);
        assert_eq!(id("minecraft:mob_effect", "alpha:dull"), 26);
        assert_eq!(id("minecraft:mob_effect", "alpha:zap"), 27);
        assert_eq!(id("minecraft:mob_effect", "ruby:glow"), 28);
        // Each mod fluid after vanilla's, by id: its source, then its flowing form.
        assert_eq!(id("minecraft:fluid", "minecraft:lava"), 4);
        assert_eq!(id("minecraft:fluid", "alpha:molten/tin"), 5);
        assert_eq!(id("minecraft:fluid", "alpha:flowing_molten/tin"), 6);
        assert_eq!(id("minecraft:fluid", "ruby:honey"), 7);
        assert_eq!(id("minecraft:fluid", "ruby:flowing_honey"), 8);

        // `/effect` and the mob_effect arguments check ids against this table.
        let mut commands: J = serde_json::from_str(
            r#"{"blocks":[],"items":[],"effects":["minecraft:speed"],
                "by_registry":{"minecraft:mob_effect":{"ids":["minecraft:speed"]},
                "minecraft:fluid":{"ids":["minecraft:water"]}}}"#,
        )
        .unwrap();
        plan.json("command-registries.json", &mut commands).unwrap();
        let commands: serde_json::Value =
            serde_json::from_str(&serde_json::to_string(&commands).unwrap()).unwrap();
        let want = ["minecraft:speed", "alpha:dull", "alpha:zap", "ruby:glow"];
        assert_eq!(commands["effects"], serde_json::json!(want));
        assert_eq!(
            commands["by_registry"]["minecraft:mob_effect"]["ids"],
            serde_json::json!(want)
        );
        // Fluid tag files and fluid arguments check ids against this table.
        assert_eq!(
            commands["by_registry"]["minecraft:fluid"]["ids"],
            serde_json::json!([
                "minecraft:water",
                "alpha:molten/tin",
                "alpha:flowing_molten/tin",
                "ruby:honey",
                "ruby:flowing_honey"
            ])
        );
        drop(plan);

        let output = scratch.join(format!("output-{index}"));
        build_fixture(&base, Path::new(""), &mods, &output).unwrap();
        let built: serde_json::Value =
            serde_json::from_slice(&fs::read(output.join("registries.json")).unwrap()).unwrap();
        assert_eq!(
            built, registry,
            "the built root must use the tested allocation"
        );
        assert_eq!(
            fs::read_to_string(output.join(BLOCK_ENTITY_TYPES)).unwrap(),
            r#"{"alpha:zblock":"ruby:machine","ruby:zblock":"alpha:machine"}"#
        );
        mods.reverse();
    }
    fs::remove_dir_all(scratch).unwrap();
}

fn prepared() -> Option<PathBuf> {
    if let Some(root) = std::env::var_os("HORIZON_TEST_RESOURCES") {
        let root = PathBuf::from(root);
        assert!(
            root.join("gameplay-facts.json").is_file(),
            "HORIZON_TEST_RESOURCES is not prepared"
        );
        return Some(root);
    }
    let manifest = Path::new(env!("CARGO_MANIFEST_DIR"));
    [
        manifest.join("../../.local/horizon-client/26.3"),
        manifest.join("../../../../.local/horizon-client/26.3"),
    ]
    .into_iter()
    .find(|root| root.join("gameplay-facts.json").exists())
}

/// A content mod folder: a full block, a door and an item-less glass from
/// templates, items, a recipe, a vanilla tag addition and a language file.
fn ruby_mod(dir: &Path) -> ContentMod {
    ruby_mod_with_pistons(dir, false)
}

fn ruby_mod_with_pistons(dir: &Path, pistons: bool) -> ContentMod {
    let files: [(&str, &str); 11] = [
        (
            "horizon-mod.toml",
            "id = \"ruby\"\nname = \"Ruby\"\nversion = \"0.1.0\"\napi = \"0.2\"\nside = \"both\"\ncapabilities = [\"registries\"]\n",
        ),
        (
            "data/ruby/horizon/block/ruby_block.json",
            r##"{"template": "minecraft:iron_block", "properties": {"hardness": 4.0, "light": 3,
                "sounds": "minecraft:amethyst_block", "map_color": 28, "friction": 0.8,
                "random_ticks": true, "occludes": false, "destroy_overlay": false},
                "components": {"minecraft:max_stack_size": 16,
                    "minecraft:damage_resistant": {"types": "#minecraft:is_fire"}}}"##,
        ),
        (
            "data/ruby/horizon/block/ruby_door.json",
            r#"{"template": "minecraft:oak_door", "properties": {"push_reaction": "IMMOVEABLE"}}"#,
        ),
        (
            "data/ruby/horizon/block/ruby_glass.json",
            r#"{"template": "minecraft:glass", "item": false,
                "properties": {"render_shape": "ENTITYBLOCK_ANIMATED"}}"#,
        ),
        (
            "data/ruby/horizon/item/ruby.json",
            r#"{"template": "minecraft:diamond", "max_stack_size": 16, "rarity": "rare", "block": "ruby:ruby_glass"}"#,
        ),
        (
            "data/ruby/horizon/item/ruby_sword.json",
            r#"{"template": "minecraft:iron_sword", "block": "minecraft:wheat", "components": {"minecraft:max_damage": 900,
                "minecraft:attribute_modifiers": [{"type": "minecraft:attack_damage",
                    "id": "minecraft:base_attack_damage", "amount": 7.0,
                    "operation": "add_value", "slot": "mainhand"}],
                "!minecraft:repairable": {}}}"#,
        ),
        (
            "data/ruby/horizon/item/ruby_stew.json",
            r#"{"template": "minecraft:mushroom_stew", "crafting_remainder": "minecraft:bowl"}"#,
        ),
        (
            "data/ruby/recipe/ruby_from_stew.json",
            r#"{"type": "minecraft:crafting_shapeless", "category": "misc",
                "ingredients": ["ruby:ruby_stew"], "result": {"id": "ruby:ruby"}}"#,
        ),
        // Carried-over tags name blocks left out and other mods' ids too, and
        // 1.21.1's vanilla tags 26.3 renamed (`concrete_powders`).
        (
            "data/minecraft/tags/block/mineable/pickaxe.json",
            r##"{"values": ["ruby:ruby_block", "ruby:left_out", "othermod:thing",
                {"id": "othermod:optional", "required": false}, "#c:storage_blocks/ruby",
                "#minecraft:concrete_powder"]}"##,
        ),
        (
            "data/c/tags/item/gems/ruby.json",
            r#"{"values": ["ruby:ruby", "othermod:ruby"]}"#,
        ),
        (
            "assets/ruby/lang/en_us.json",
            r#"{"block.ruby.ruby_block": "Block of Ruby"}"#,
        ),
    ];
    for (name, text) in files {
        let path = dir.join(name);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    }
    if pistons {
        for (name, text) in [
            ("z_stone", r#"{"template":"minecraft:stone"}"#),
            (
                "z_stuck",
                r#"{"template":"minecraft:stone","properties":{"push_reaction":"IMMOVEABLE"}}"#,
            ),
        ] {
            fs::write(
                dir.join(format!("data/ruby/horizon/block/{name}.json")),
                text,
            )
            .unwrap();
        }
    }
    let package = horizon_mod_package::Package::read(dir).unwrap();
    ContentMod {
        id: "ruby".into(),
        content: Content::read(dir, &package.manifest).unwrap(),
        jars: Vec::new(),
    }
}

#[test]
fn refuses_unknown_templates_and_vanilla_ids() {
    let Some(base) = prepared() else {
        return;
    };
    let scratch = std::env::temp_dir().join(format!("horizon-mod-refuse-{}", std::process::id()));
    let _ = fs::remove_dir_all(&scratch);
    let mut m = ruby_mod(&scratch.join("ruby"));
    m.content.blocks[0].template = "minecraft:not_a_block".into();
    let e = build_fixture(
        &base,
        Path::new(""),
        std::slice::from_ref(&m),
        &scratch.join("out"),
    )
    .unwrap_err();
    assert!(e.to_string().contains("is not a block"), "{e}");
    m.content.blocks[0].template = "minecraft:iron_block".into();
    let gem = m
        .content
        .items
        .iter_mut()
        .find(|i| i.id == "ruby:ruby")
        .unwrap();
    gem.block = Some("minecraft:not_a_block".into());
    let e = build_fixture(
        &base,
        Path::new(""),
        std::slice::from_ref(&m),
        &scratch.join("out"),
    )
    .unwrap_err();
    assert!(
        e.to_string()
            .contains("block \"minecraft:not_a_block\" is not a block"),
        "{e}"
    );
    m.content
        .items
        .iter_mut()
        .find(|i| i.id == "ruby:ruby")
        .unwrap()
        .block = Some("ruby:ruby_glass".into());
    let stew = m
        .content
        .items
        .iter_mut()
        .find(|i| i.id == "ruby:ruby_stew");
    stew.unwrap().crafting_remainder = Some("minecraft:bowll".into());
    let e = build_fixture(
        &base,
        Path::new(""),
        std::slice::from_ref(&m),
        &scratch.join("out"),
    )
    .unwrap_err();
    assert!(
        e.to_string()
            .contains(r#"crafting_remainder "minecraft:bowll" is not an item"#),
        "{e}"
    );
    fs::remove_dir_all(&scratch).unwrap();
}

#[test]
fn refuses_more_states_than_a_world_holds() {
    let Some(base) = prepared() else {
        return;
    };
    let scratch = std::env::temp_dir().join(format!("horizon-mod-states-{}", std::process::id()));
    let _ = fs::remove_dir_all(&scratch);
    let mut m = ruby_mod(&scratch.join("ruby"));
    // Redstone wire has 1296 states: 810 copies pass 2^20 with any game.
    let mut wire = m.content.blocks[0].clone();
    wire.template = "minecraft:redstone_wire".into();
    for i in 0..810 {
        let mut b = wire.clone();
        b.id = format!("ruby:wire_{i}");
        m.content.blocks.push(b);
    }
    let e = build_fixture(
        &base,
        Path::new(""),
        std::slice::from_ref(&m),
        &scratch.join("out"),
    )
    .unwrap_err();
    assert!(
        e.to_string()
            .contains("more than the 1048576 a world can hold"),
        "{e}"
    );
    assert!(e.to_string().contains("the mods: ruby "), "{e}");
    fs::remove_dir_all(&scratch).unwrap();
}

#[test]
fn builds_past_sixteen_bit_states() {
    let Some(base) = prepared() else {
        return;
    };
    let scratch = std::env::temp_dir().join(format!("horizon-mod-wide-{}", std::process::id()));
    let _ = fs::remove_dir_all(&scratch);
    let mut m = ruby_mod(&scratch.join("ruby"));
    // 40 redstone wires: 51,840 states, past 65,536 with vanilla's 35,723.
    let mut wire = m.content.blocks[0].clone();
    wire.template = "minecraft:redstone_wire".into();
    for i in 0..40 {
        let mut b = wire.clone();
        b.id = format!("ruby:wire_{i}");
        m.content.blocks.push(b);
    }
    build_fixture(
        &base,
        Path::new(""),
        std::slice::from_ref(&m),
        &scratch.join("out"),
    )
    .unwrap();
    fs::remove_dir_all(&scratch).unwrap();
}

#[test]
fn no_content_keeps_the_base_root() {
    let base = Path::new("/nonexistent/base");
    assert_eq!(
        resource_root_fixture(base, Path::new(""), &[], Path::new("/nonexistent/cache")).unwrap(),
        base
    );
}

/// `horizon:add_to`: only the set, pool and processor list bundles take additions; each is
/// appended after the target's own entries, lower `horizon:priority` first and equal priorities
/// in the order given (mod, then file order); a target nobody defines is skipped.
#[test]
fn additions_append_by_priority_then_order_and_skip_unknown_targets() {
    let pools = "worldgen/template_pools.json";
    let mut additions: Vec<Addition> = [
        r#"{"horizon:add_to": ["mod:pool", "mod:missing"], "elements": ["a"]}"#,
        r#"{"horizon:add_to": "mod:pool", "horizon:priority": 5, "elements": ["b"]}"#,
        r#"{"horizon:add_to": "mod:pool", "elements": ["c"]}"#,
        r#"{"horizon:add_to": "mod:pool", "horizon:priority": 5, "elements": ["d"]}"#,
        r#"{"horizon:add_to": "mod:pool", "horizon:priority": 1000, "elements": ["e"]}"#,
    ]
    .iter()
    .map(|text| Addition::read(pools, text).unwrap().unwrap())
    .collect();
    let mut doc: J = serde_json::from_str(
        &serde_json::json!({"mod:pool": r#"{"elements": ["own"]}"#}).to_string(),
    )
    .unwrap();
    apply_additions(&mut doc, &mut additions).unwrap();
    let Some(J::Str(text)) = doc.get("mod:pool") else {
        panic!("the pool is kept");
    };
    let pool: serde_json::Value = serde_json::from_str(text).unwrap();
    assert_eq!(
        pool["elements"],
        serde_json::json!(["own", "b", "d", "a", "c", "e"])
    );
    assert!(doc.get("mod:missing").is_none());
    let feature = r#"{"horizon:add_to": "mod:pool", "elements": ["a"]}"#;
    assert!(
        Addition::read("worldgen/features.json", feature)
            .unwrap()
            .is_none()
    );
}

/// A content mod folder from `(path, text)` pairs, read as the game reads it.
fn folder_mod(dir: &Path, files: &[(&str, &str)]) -> ContentMod {
    for (name, text) in files {
        let path = dir.join(name);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    }
    let package = horizon_mod_package::Package::read(dir).unwrap();
    ContentMod {
        id: package.manifest.id.clone(),
        content: Content::read(dir, &package.manifest).unwrap(),
        jars: Vec::new(),
    }
}

#[test]
fn content_mod_trims_keep_their_wire_ids_and_resolve_both_draw_paths() {
    use crate::datapack::{DataPack, DataStore};
    use crate::item_render::{ItemRenderer, LayerGeometry, stack_view};
    use crate::trims::{TrimRegistry, TrimTexture};
    use horizon_assets::item_model::{DisplayContext, NoEnv};
    use horizon_assets::resource_source::{Resource, ResourceSource};
    use horizon_core::nbt::Tag;
    use horizon_protocol::{
        buf::{Codec, Reader, Writer},
        item::Slot,
        packets::configuration::RegistryData,
        registry::Dynamic,
    };

    let scratch = tempfile::tempdir().unwrap();
    let base = scratch.path().join("base");
    let registry_report = serde_json::json!({
        "minecraft:item": {"entries": {"minecraft:diamond_chestplate": {"protocol_id": 0}}},
        "minecraft:block": {"entries": {"minecraft:stone": {"protocol_id": 0}}},
        "minecraft:data_component_type": {"entries": {
            "minecraft:trim": {"protocol_id": horizon_protocol::item::component::TRIM}
        }}
    })
    .to_string();
    for (name, text) in [
        ("horizon-resources.json", "{}"),
        (
            "facts.json",
            r#"{"states":[["minecraft:stone"]],"defaults":{"minecraft:stone":0}}"#,
        ),
        (
            "gameplay-facts.json",
            r#"{"states":[{"item":"minecraft:stone"}]}"#,
        ),
        ("registries.json", registry_report.as_str()),
        (
            "items.json",
            r#"{"minecraft:diamond_chestplate":{"minecraft:item_model":"trim_assets:chestplate"}}"#,
        ),
        (
            "assets/minecraft/models/item/generated.json",
            r#"{"parent":"minecraft:builtin/generated"}"#,
        ),
    ] {
        let file = base.join(name);
        fs::create_dir_all(file.parent().unwrap()).unwrap();
        fs::write(file, text).unwrap();
    }
    let folder = scratch.path().join("trimmer");
    let base_color = [180, 180, 180, 255];
    let ruby_color = [230, 6, 42, 255];
    for (name, color) in [
        ("palettes/base", base_color),
        ("palettes/trim/ruby", ruby_color),
        ("trims/entity/humanoid/coast", base_color),
        ("trims/items/chestplate", base_color),
    ] {
        let path = folder.join(format!("assets/trim_assets/textures/{name}.png"));
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        let mut png = png::Encoder::new(fs::File::create(path).unwrap(), 1, 1);
        png.set_color(png::ColorType::Rgba);
        png.set_depth(png::BitDepth::Eight);
        png.write_header()
            .unwrap()
            .write_image_data(&color)
            .unwrap();
    }
    let mods = [folder_mod(
        &folder,
        &[
            ("horizon-mod.toml", &manifest("trimmer", "\"trim_assets\"")),
            (
                "data/trim_assets/trim_material/gems/ruby.json",
                r#"{"palette_id":"trim_assets:trim/ruby","description":"Ruby"}"#,
            ),
            (
                "data/trim_assets/trim_pattern/coast.json",
                r#"{"asset_id":"trim_assets:coast","description":"Coast","decal":false}"#,
            ),
            (
                "data/trim_assets/loot_table/not_a_trim.json",
                r#"{"type":"minecraft:empty","palette_id":"trim_assets:trim/ruby","asset_id":"trim_assets:coast"}"#,
            ),
            (
                "assets/trim_assets/textures/trims/entity/humanoid/coast.png.mcmeta",
                r#"{"palette":{"base_palette":"trim_assets:base"}}"#,
            ),
            (
                "assets/minecraft/atlases/items.json",
                r#"{"sources":[{"type":"minecraft:paletted_permutations","textures":["trim_assets:trims/items/chestplate"],"palette_key":"trim_assets:base","permutations":{"ruby":"trim_assets:trim/ruby"}}]}"#,
            ),
            (
                "assets/trim_assets/items/chestplate.json",
                r#"{"model":{"type":"minecraft:select","property":"minecraft:trim_material","cases":[{"when":"trim_assets:gems/ruby","model":{"type":"minecraft:model","model":"trim_assets:item/ruby_chestplate"}}],"fallback":{"type":"minecraft:empty"}}}"#,
            ),
            (
                "assets/trim_assets/models/item/ruby_chestplate.json",
                r#"{"parent":"minecraft:item/generated","textures":{"layer0":"trim_assets:trims/items/chestplate_ruby"}}"#,
            ),
        ],
    )];
    let cache = scratch.path().join("cache");
    let prepared = resource_root_fixture(&base, Path::new(""), &mods, &cache).unwrap();
    let root = resolved_resources(&base, prepared, Path::new(""), &mods, cache).unwrap();

    let material = "trim_assets:gems/ruby";
    let pattern = "trim_assets:coast";
    let content = DataPack::from_source("horizon-content".into(), root.data_changes().clone());
    let world = DataPack::from_source(
        "world".into(),
        ResourceSource::indexed(BTreeMap::from([(
            "data/trim_assets/trim_material/gems/ruby.json".into(),
            Resource::bytes(
                br#"{"palette_id":"trim_assets:trim/ruby","description":"World Ruby"}"#.to_vec(),
            ),
        )])),
    );
    let files = DataStore::load(&[&content, &world]).files;
    assert_eq!(files["trim_material/trim_assets:gems/ruby"].len(), 2);
    assert!(files.contains_key("loot_table/trim_assets:not_a_trim"));
    let files: Vec<_> = files.into_iter().collect();
    let overlay = horizon_world::loot::PackOverlay::new(&files);
    let item_data =
        crate::test_resources::item_data(root.prepared(), DataLoadOrigin::ClientPreload).unwrap();
    let sync = crate::lan::data::SyncData::load(
        root.prepared(),
        &overlay,
        item_data.defaults(),
        &crate::crafting::ResolvedSources::default(),
    )
    .unwrap();
    let mut client = Dynamic::default();
    for packet in sync.registry_packets(true, &crate::chunk::LevelShapes::VANILLA) {
        let mut bytes = Writer::new();
        RegistryData::write(&packet, &mut bytes);
        client.add(RegistryData::read(&mut Reader::new(&bytes.data)).unwrap());
    }
    let ruby_id = client.id("minecraft:trim_material", material).unwrap();
    assert_eq!(
        client
            .data("minecraft:trim_material", ruby_id)
            .unwrap()
            .get("description"),
        Some(&Tag::String("World Ruby".into())),
    );

    let mut chestplate = crate::items::ItemStack::new("minecraft:diamond_chestplate", 1);
    chestplate.data_mut().trim = Some((material.into(), pattern.into()));
    let wire = crate::lan::guest::stack_to_network(|_| 0, |r, n| sync.id(r, n), &Some(chestplate));
    let mut bytes = Writer::new();
    Slot::write(&wire, &mut bytes);
    let wire = Slot::read(&mut Reader::new(&bytes.data)).unwrap().unwrap();
    let chestplate = crate::item_sync::from_network(&wire, &sync.builtin, &client);
    let (material, pattern) =
        crate::item_data::trim::named(chestplate.data().unwrap().trim.as_ref().unwrap()).unwrap();
    assert_eq!(
        (material, pattern),
        ("trim_assets:gems/ruby", "trim_assets:coast")
    );

    let source = root.source();
    let registry = TrimRegistry::load(source);
    let texture = TrimTexture::resolve(&registry, &[], material, pattern, "humanoid").unwrap();
    assert_eq!(texture.generate(source), Some((1, 1, ruby_color.to_vec())));
    assert!(
        TrimTexture::resolve(
            &registry,
            &[],
            "trim_assets:not_a_trim",
            pattern,
            "humanoid"
        )
        .is_none()
    );

    let renderer = ItemRenderer::load(&root, &item_data).unwrap();
    let icon = renderer.resolve(
        &stack_view(&chestplate),
        DisplayContext::Gui,
        None,
        None,
        0,
        &NoEnv,
    );
    let [layer] = icon.layers.as_slice() else {
        panic!("expected the ruby icon model");
    };
    let LayerGeometry::Quads(model) = &layer.geometry else {
        panic!("expected baked item geometry");
    };
    let sprite = "trim_assets:trims/items/chestplate_ruby";
    assert!(
        model
            .quads
            .iter()
            .any(|quad| quad.material.sprite == sprite)
    );
    let atlases = crate::atlas_sources::atlases(source);
    let origins = crate::atlas_sources::list(
        &atlases["minecraft:items"],
        &crate::atlas_sources::list_textures(source),
        &mut crate::atlas_sources::unasked,
    );
    let pixels = crate::atlas_sources::generate(&origins[sprite], &|texture, dir| {
        let file = crate::atlas_sources::texture_resource(texture, dir);
        crate::hud::decode_bytes(&source.read(&file).ok()?).ok()
    });
    assert_eq!(pixels, Some((1, 1, ruby_color.to_vec())));
}

/// The game mounts a flat package's entries as its checks read them: by the END record's
/// count. One it lists past that count, outside the mod's namespaces, is never loaded.
#[test]
fn a_package_entry_past_its_end_count_is_not_mounted() {
    use std::io::Write as _;
    let scratch = std::env::temp_dir().join(format!("horizon-mod-hidden-{}", std::process::id()));
    let _ = fs::remove_dir_all(&scratch);
    fs::create_dir_all(&scratch).unwrap();
    let path = scratch.join("ruby.hmod");
    let mut zip = zip::ZipWriter::new(fs::File::create(&path).unwrap());
    for (name, text) in [
        ("horizon-mod.toml", manifest("ruby", "")),
        ("assets/ruby/lang/en_us.json", "{}".to_owned()),
        ("data/minecraft/recipe/stone.json", "{}".to_owned()),
    ] {
        zip.start_file(name, zip::write::SimpleFileOptions::default())
            .unwrap();
        zip.write_all(text.as_bytes()).unwrap();
    }
    zip.finish().unwrap();
    let ruby = || {
        let package = horizon_mod_package::Package::read(&path)?;
        Ok::<_, String>(ContentMod {
            id: "ruby".into(),
            content: Content::read(&path, &package.manifest)?,
            jars: Vec::new(),
        })
    };
    // As written, the fence refuses the vanilla recipe.
    assert!(ruby().is_err());
    // The END record now lists the first two entries only.
    let mut bytes = fs::read(&path).unwrap();
    let end = bytes.len() - 22;
    bytes[end + 8..end + 12].copy_from_slice(&[2, 0, 2, 0]);
    fs::write(&path, &bytes).unwrap();
    let mods = [ruby().unwrap()];
    assert!(load_layers(&scratch.join("jars"), &mods).is_err());
    let _ = fs::remove_dir_all(&scratch);
}

fn manifest(id: &str, namespaces: &str) -> String {
    format!(
        "id = \"{id}\"\nname = \"{id}\"\nversion = \"1.0\"\napi = \"0.2\"\ncapabilities = [\"registries\"]\nnamespaces = [{namespaces}]\n"
    )
}

/// A mod whose files sit under namespaces besides its id (Towns and Towers'
/// `kaisyn`): they join the root, and loaders read those namespaces.
#[test]
fn listed_namespaces_join_the_root() {
    let Some(base) = prepared() else {
        return;
    };
    let scratch = std::env::temp_dir().join(format!("horizon-mod-ns-{}", std::process::id()));
    let _ = fs::remove_dir_all(&scratch);
    let toml = manifest("towers", "\"kaisyn\"");
    let m = folder_mod(
        &scratch.join("towers"),
        &[
            ("horizon-mod.toml", &toml),
            (
                "data/kaisyn/worldgen/processor_list/mossy.json",
                r#"{"processors": []}"#,
            ),
            (
                "data/kaisyn/tags/worldgen/biome/has_tower.json",
                r#"{"values": ["minecraft:plains"]}"#,
            ),
            (
                "assets/kaisyn/lang/en_us.json",
                r#"{"block.kaisyn.x": "X"}"#,
            ),
        ],
    );
    let root = scratch.join("root");
    build_fixture(&base, Path::new(""), &[m], &root).unwrap();
    assert_eq!(namespaces(&root), ["kaisyn", "towers"]);
    assert!(tag_namespaces(&root).contains(&"kaisyn".to_owned()));
    let lists: BTreeMap<String, String> =
        serde_json::from_slice(&fs::read(root.join("worldgen/processor_lists.json")).unwrap())
            .unwrap();
    assert!(lists.contains_key("kaisyn:mossy"));
    let tags: BTreeMap<String, String> =
        serde_json::from_slice(&fs::read(root.join("worldgen/biome_tags.json")).unwrap()).unwrap();
    assert!(tags.contains_key("kaisyn:has_tower"));
    let _ = fs::remove_dir_all(&scratch);
}

/// A mod's `assets/minecraft/atlases/blocks.json` adds its sources after vanilla's.
#[test]
fn a_content_root_appends_a_mods_atlas_sources() {
    let Some(base) = prepared() else {
        return;
    };
    let scratch = std::env::temp_dir().join(format!("horizon-mod-atlas-{}", std::process::id()));
    let _ = fs::remove_dir_all(&scratch);
    let m = folder_mod(
        &scratch.join("gauge"),
        &[
            ("horizon-mod.toml", &manifest("gauge", "")),
            (
                "assets/minecraft/atlases/blocks.json",
                r#"{"sources": [{"type": "minecraft:directory", "source": "gauge_liquid", "prefix": "gauge_liquid/"}]}"#,
            ),
        ],
    );
    let root = scratch.join("root");
    build_fixture(&base, Path::new(""), std::slice::from_ref(&m), &root).unwrap();
    let resources = resolved_resources(
        &base,
        root.clone(),
        Path::new(""),
        std::slice::from_ref(&m),
        scratch.join("cache"),
    )
    .unwrap();
    let sources =
        |source: &horizon_assets::resource_source::ResourceSource| -> Vec<serde_json::Value> {
            let text = source.read("assets/minecraft/atlases/blocks.json").unwrap();
            let doc: serde_json::Value = serde_json::from_slice(&text).unwrap();
            doc["sources"].as_array().unwrap().clone()
        };
    let (vanilla, built) = (
        sources(&horizon_assets::resource_source::ResourceSource::directory(
            base.clone(),
        )),
        sources(resources.source()),
    );
    assert_eq!(built.len(), vanilla.len() + 1);
    assert_eq!(built[..vanilla.len()], vanilla[..]);
    assert_eq!(built[vanilla.len()]["source"], "gauge_liquid");
    let _ = fs::remove_dir_all(&scratch);
}

/// Two mods owning one namespace (one's listed namespace is the other's id,
/// or both list it) are refused together, naming both.
#[test]
fn mods_sharing_a_namespace_are_refused() {
    let scratch = std::env::temp_dir().join(format!("horizon-mod-clash-{}", std::process::id()));
    let _ = fs::remove_dir_all(&scratch);
    let towers = folder_mod(
        &scratch.join("towers"),
        &[("horizon-mod.toml", &manifest("towers", "\"kaisyn\""))],
    );
    let kaisyn = folder_mod(
        &scratch.join("kaisyn"),
        &[("horizon-mod.toml", &manifest("kaisyn", ""))],
    );
    let other = folder_mod(
        &scratch.join("other"),
        &[("horizon-mod.toml", &manifest("other", "\"kaisyn\""))],
    );
    // The check runs before the base is read.
    let base = scratch.join("no-base");
    let out = scratch.join("root");
    let e = build_fixture(&base, Path::new(""), &[towers, kaisyn], &out).unwrap_err();
    assert_eq!(
        e.to_string(),
        "mods towers and kaisyn both use the namespace kaisyn; turn one of them off"
    );
    let towers = folder_mod(
        &scratch.join("towers"),
        &[("horizon-mod.toml", &manifest("towers", "\"kaisyn\""))],
    );
    let e = build_fixture(&base, Path::new(""), &[towers, other], &out).unwrap_err();
    assert!(e.to_string().starts_with("mods towers and other"), "{e}");
    let _ = fs::remove_dir_all(&scratch);
}

#[path = "mod_content_tests_tests.rs"]
mod more;

/// A replacing mod's tag leaves vanilla's entries out of the tag file and of
/// the worldgen loader's biome tags, and the root keeps the warning for the
/// starts that reuse it.
#[test]
fn a_replacing_mod_tag_reaches_the_root() {
    let Some(base) = prepared() else {
        return;
    };
    let scratch = std::env::temp_dir().join(format!("horizon-mod-replace-{}", std::process::id()));
    let _ = fs::remove_dir_all(&scratch);
    let file = "data/minecraft/tags/worldgen/biome/has_structure/village_plains.json";
    let adds = folder_mod(
        &scratch.join("adds"),
        &[
            ("horizon-mod.toml", &manifest("adds", "")),
            (file, r#"{"values": ["minecraft:forest"]}"#),
        ],
    );
    let towns = folder_mod(
        &scratch.join("towns"),
        &[
            ("horizon-mod.toml", &manifest("towns", "")),
            (file, r#"{"replace": true, "values": ["minecraft:plains"]}"#),
        ],
    );
    let late = folder_mod(
        &scratch.join("late"),
        &[
            ("horizon-mod.toml", &manifest("late", "")),
            (file, r#"{"values": ["minecraft:savanna"]}"#),
        ],
    );
    let vanilla: serde_json::Value =
        serde_json::from_slice(&fs::read(base.join(file)).unwrap()).unwrap();
    assert!(vanilla["values"].as_array().unwrap().len() > 1, "{vanilla}");
    let root = resource_root_fixture(
        &base,
        Path::new(""),
        &[adds, towns, late],
        &scratch.join("cache"),
    )
    .unwrap();
    let expected = serde_json::json!(["minecraft:plains", "minecraft:savanna"]);
    let tag: serde_json::Value =
        serde_json::from_slice(&fs::read(root.join(file)).unwrap()).unwrap();
    assert_eq!(tag["values"], expected);
    let tags: BTreeMap<String, String> =
        serde_json::from_slice(&fs::read(root.join("worldgen/biome_tags.json")).unwrap()).unwrap();
    let bundled: serde_json::Value =
        serde_json::from_str(&tags["minecraft:has_structure/village_plains"]).unwrap();
    assert_eq!(bundled["values"], expected);
    let warnings = fs::read_to_string(root.join(WARNINGS)).unwrap();
    assert!(
        warnings.starts_with("mod towns replaces data/minecraft/tags/worldgen/biome/has_structure/village_plains.json: vanilla's entries and those of adds are left out"),
        "{warnings}"
    );
    let _ = fs::remove_dir_all(&scratch);
}

/// A block that gives each of its template's states a run moves a template
/// state to the first of its own: the combination every declared property is
/// at its default for, which is the one the id cursor points at first.
#[test]
fn a_fan_out_rename_moves_a_template_state_to_its_first_state() {
    let mut r = Rename::new("minecraft:test", "testmod:test");
    r.states = 10..12;
    r.first = 100;
    r.fanout = 6;
    assert_eq!(
        (r.id(9), r.id(10), r.id(11), r.id(12)),
        (None, Some(100), Some(106), None)
    );
}

/// A base root of one template with two states, and a mod that adds a block
/// to it. `declarations` go in as the block file.
fn block_base(tag: &str, declarations: &[&str]) -> (PathBuf, Vec<ContentMod>) {
    block_base_of(
        tag,
        declarations,
        r#"{"states":[
      ["minecraft:test",false,false,"",{"id":"minecraft:test","properties":{"axis":"x"}}],
      ["minecraft:test",false,false,"",{"id":"minecraft:test","properties":{"axis":"y"}}]],
      "defaults":{"minecraft:test":0}}"#,
    )
}

/// The same over a base root whose `facts.json` is `facts`: the other tables
/// the plan reads are built from its state count, so a template can have one
/// state and no properties of its own (a `stone`) as easily as two.
fn block_base_of(tag: &str, declarations: &[&str], facts: &str) -> (PathBuf, Vec<ContentMod>) {
    let scratch = std::env::temp_dir().join(format!("horizon-mod-{tag}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&scratch);
    let base = scratch.join("base");
    fs::create_dir_all(&base).unwrap();
    fs::write(base.join("facts.json"), facts).unwrap();
    let count = match serde_json::from_str::<J>(facts).unwrap().get("states") {
        Some(J::Arr(rows)) => rows.len(),
        _ => panic!("{tag}: facts.json has no states"),
    };
    let rows = vec![r#"{"item":"minecraft:test"}"#; count].join(",");
    fs::write(
        base.join("gameplay-facts.json"),
        format!(r#"{{"states":[{rows}]}}"#),
    )
    .unwrap();
    fs::write(base.join("items.json"), r#"{"minecraft:test":{}}"#).unwrap();
    fs::write(
        base.join("registries.json"),
        r#"{"minecraft:item":{"entries":{"minecraft:test":{"protocol_id":0}}},"minecraft:block":{"entries":{"minecraft:test":{"protocol_id":0}}}}"#,
    )
    .unwrap();
    let mods: Vec<ContentMod> = declarations
        .iter()
        .enumerate()
        .map(|(i, declaration)| {
            let dir = scratch.join(format!("mod{i}"));
            folder_mod(
                &dir,
                &[
                    ("horizon-mod.toml", &manifest("testmod", "")),
                    ("data/testmod/horizon/block/test.json", *declaration),
                ],
            )
        })
        .collect();
    (base, mods)
}

/// An NBT state row for the two-state `minecraft:test` template, the shape
/// `BlockState::to_nbt` writes.
fn test_state_row(axis: &str) -> Tag {
    Tag::Compound(Compound::from([
        (
            JavaString::from("id"),
            Tag::String(JavaString::from("minecraft:test")),
        ),
        (
            JavaString::from("properties"),
            Tag::Compound(Compound::from([(
                JavaString::from("axis"),
                Tag::String(JavaString::from(axis)),
            )])),
        ),
    ]))
}

/// A base root of one block with three biomes, two biome tags (one nesting
/// the other), three vanilla placed features and entity types: what biome
/// modifiers read.
fn biome_base(tag: &str) -> PathBuf {
    let (base, _) = block_base(tag, &[]);
    let worldgen = base.join("worldgen");
    fs::create_dir_all(&worldgen).unwrap();
    let bundle = |entries: &[(&str, &str)]| -> String {
        let map: BTreeMap<&str, &str> = entries.iter().copied().collect();
        serde_json::to_string(&map).unwrap()
    };
    let files = [
        (
            "biomes.json",
            bundle(&[
                (
                    "minecraft:plains",
                    r#"{"temperature":0.8,"downfall":0.4,"features":[[],["minecraft:lake"],[],[],[],[],["minecraft:ore_coal"]],"attributes":{"minecraft:gameplay/natural_mob_spawns":{"argument":{"spawn_costs":{"minecraft:skeleton":{"energy_budget":0.7,"charge":0.15}},"spawns_by_category":{"monster":[{"type":"minecraft:zombie","count":4,"weight":95},{"type":"minecraft:skeleton","count":4,"weight":100}]}},"modifier":"overlay"}}}"#,
                ),
                (
                    "minecraft:desert",
                    r#"{"temperature":2.0,"downfall":0.0,"features":[["minecraft:fossil"]]}"#,
                ),
                (
                    "minecraft:nether_wastes",
                    r#"{"temperature":2.0,"downfall":0.0,"features":[[],[],[],[],[],[],["minecraft:ore_coal"]]}"#,
                ),
            ]),
        ),
        (
            "biome_tags.json",
            bundle(&[
                (
                    "minecraft:is_overworld",
                    r##"{"values":["#minecraft:is_plains_like","minecraft:desert",{"id":"othermod:x","required":false}]}"##,
                ),
                (
                    "minecraft:is_plains_like",
                    r#"{"values":["minecraft:plains"]}"#,
                ),
            ]),
        ),
        (
            "placed_features.json",
            bundle(&[
                ("minecraft:ore_coal", "{}"),
                ("minecraft:lake", "{}"),
                ("minecraft:fossil", "{}"),
            ]),
        ),
        ("features.json", bundle(&[])),
    ];
    for (name, text) in files {
        fs::write(worldgen.join(name), text).unwrap();
    }
    fs::write(
        base.join("entity-types.json"),
        r#"{"minecraft:zombie":{"category":"monster"},"minecraft:skeleton":{"category":"monster"},"minecraft:stray":{"category":"monster"},"minecraft:rabbit":{"category":"creature"}}"#,
    )
    .unwrap();
    let entity_tags = base.join("data/minecraft/tags/entity_type");
    fs::create_dir_all(&entity_tags).unwrap();
    fs::write(
        entity_tags.join("skeletons.json"),
        r#"{"values":["minecraft:skeleton","minecraft:stray",{"id":"othermod:bone","required":false}]}"#,
    )
    .unwrap();
    base
}

/// A mod adding a zinc ore and its biome modifiers (`(file name, text)`).
fn zinc_mod(dir: &Path, modifiers: &[(&str, &str)]) -> ContentMod {
    let mut files = vec![
        ("horizon-mod.toml".to_owned(), manifest("zinc", "")),
        (
            "data/zinc/worldgen/feature/ore_zinc.json".to_owned(),
            r#"{"type":"minecraft:ore","config":{}}"#.to_owned(),
        ),
        (
            "data/zinc/worldgen/placed_feature/ore_zinc.json".to_owned(),
            r#"{"feature":"zinc:ore_zinc","placement":[]}"#.to_owned(),
        ),
    ];
    for (name, text) in modifiers {
        files.push((
            format!("data/zinc/neoforge/biome_modifier/{name}.json"),
            (*text).to_owned(),
        ));
    }
    let files: Vec<(&str, &str)> = files
        .iter()
        .map(|(a, b)| (a.as_str(), b.as_str()))
        .collect();
    folder_mod(dir, &files)
}

fn biome_features(root: &Path) -> BTreeMap<String, serde_json::Value> {
    let bundle: BTreeMap<String, String> =
        serde_json::from_slice(&fs::read(root.join("worldgen/biomes.json")).unwrap()).unwrap();
    bundle
        .into_iter()
        .map(|(id, text)| {
            let v: serde_json::Value = serde_json::from_str(&text).unwrap();
            (id, v["features"].clone())
        })
        .collect()
}

#[test]
fn a_file_item_whose_remainder_was_refused_takes_only_its_mod_out() {
    use horizon_mod_package::content::Item;
    let item = |id: &str, remainder: Option<&str>| Item {
        id: id.into(),
        template: "minecraft:diamond".into(),
        crafting_remainder: remainder.map(str::to_owned),
        ..Item::default()
    };
    let make = |id: &str, items: Vec<Item>| {
        let mut content = Content::declared(id);
        content.items = items;
        ContentMod {
            id: id.into(),
            content,
            jars: Vec::new(),
        }
    };
    let mut jar = make("jar", vec![item("jar:tool", Some("jar:jar"))]);
    jar.content
        .blocks
        .push(horizon_mod_package::content::Block {
            id: "jar:jar".into(),
            template: "minecraft:glass".into(),
            item: true,
            ..Default::default()
        });
    let mut mods = vec![
        jar,
        make(
            "good",
            vec![
                item("good:tool", Some("good:wrench")),
                item("good:wrench", None),
            ],
        ),
        make("bad", vec![item("bad:tool", Some("bad:wrench"))]),
        make(
            "vanilla",
            vec![item("vanilla:soup", Some("minecraft:bowl"))],
        ),
    ];
    let dropped = drop_dangling_remainders(&mut mods);
    assert_eq!(dropped.len(), 1, "{dropped:?}");
    assert!(dropped[0].contains("bad"), "{dropped:?}");
    let left: Vec<&str> = mods.iter().map(|m| m.id.as_str()).collect();
    // A remainder that is the mod's own block item is kept too (`jar`).
    assert_eq!(left, ["jar", "good", "vanilla"]);
}

#[test]
fn content_wall_pairs_place_each_forms_own_state() {
    use horizon_core::{
        geometry::{Direction, Vec3},
        position::BlockPos,
        random::LegacyRandom,
    };
    use horizon_world::{
        level::{
            Behaviours, LevelAccess, LevelEvent, PlaceContext, PlaceOutcome, PlacementContext,
            Ticks,
        },
        loot::PackOverlay,
        registry::BlockStateId,
    };
    use std::cell::RefCell;

    let Some(base) = prepared() else {
        return;
    };
    let scratch =
        std::env::temp_dir().join(format!("horizon-mod-wall-pairs-{}", std::process::id()));
    let _ = fs::remove_dir_all(&scratch);
    let m = folder_mod(
        &scratch.join("sconce"),
        &[
            ("horizon-mod.toml", &manifest("sconce", "")),
            (
                "data/sconce/horizon/block/floor.json",
                r#"{"template":"minecraft:redstone_torch","wall_block":"sconce:wall"}"#,
            ),
            (
                "data/sconce/horizon/block/wall.json",
                r#"{"template":"minecraft:redstone_wall_torch","item":false}"#,
            ),
            (
                "data/sconce/horizon/block/ceiling.json",
                r#"{"template":"minecraft:lantern","wall_block":"sconce:ceiling_wall","attachment_direction":"up"}"#,
            ),
            (
                "data/sconce/horizon/block/ceiling_wall.json",
                r#"{"template":"minecraft:stone","item":false}"#,
            ),
        ],
    );
    let root = resource_root_fixture(&base, Path::new(""), &[m], &scratch.join("cache")).unwrap();
    let registry = horizon_world::level::data::load_registry(&root).unwrap();
    let facts = BlockFacts::load(&root, &registry).unwrap();
    let b = Behaviours::load(&registry, &root).unwrap();
    let default = |name| registry.default_state(name).unwrap();
    let defaults = horizon_world::item_defaults::read(&root).unwrap();
    let items = Items::load(&root, &registry, &facts, &PackOverlay::NONE, &defaults).unwrap();
    for (wall, owner) in [
        ("sconce:wall", "sconce:floor"),
        ("sconce:ceiling_wall", "sconce:ceiling"),
    ] {
        let fact = facts.get(default(wall));
        assert_eq!(&*fact.item, owner);
        assert_eq!(&*fact.pick_item, owner);
        assert_eq!(items.get(owner).unwrap().block, Some(default(owner)));
        assert!(b.item_binding(wall).is_none());
    }
    assert_eq!(
        b.item_binding("sconce:floor").unwrap().attachment,
        Some(Direction::Down)
    );
    assert_eq!(
        b.item_binding("sconce:ceiling").unwrap().attachment,
        Some(Direction::Up)
    );

    let floor = default("sconce:floor");
    let wall = default("sconce:wall");
    let ceiling = default("sconce:ceiling");
    let ceiling_wall = default("sconce:ceiling_wall");
    let floor_chosen = b.table.set_bool(floor, b.props.lit, false);
    let wall_chosen = b.table.set_bool(
        b.table.set_dir(wall, b.props.facing, Direction::East),
        b.props.lit,
        false,
    );
    let ceiling_chosen = b.table.set_bool(ceiling, b.props.hanging, true);
    assert_ne!(floor_chosen, floor);
    assert_ne!(wall_chosen, wall);
    assert_ne!(ceiling_chosen, ceiling);

    // The same LevelAccess seam used by native block parts: each form may
    // answer with one of its own states, before the common survival check.
    struct Level {
        air: BlockStateId,
        blocks: std::collections::HashMap<BlockPos, BlockStateId>,
        random: LegacyRandom,
        answers: [(BlockStateId, BlockStateId); 3],
        asked: RefCell<Vec<BlockStateId>>,
    }
    impl horizon_world::level::BlockEntityNeighbors for Level {}
    impl LevelAccess for Level {
        fn block_state(&self, pos: BlockPos) -> BlockStateId {
            self.blocks.get(&pos).copied().unwrap_or(self.air)
        }
        fn set_raw(&mut self, pos: BlockPos, state: BlockStateId) -> Option<BlockStateId> {
            Some(self.blocks.insert(pos, state).unwrap_or(self.air))
        }
        fn is_loaded(&self, _: BlockPos) -> bool {
            true
        }
        fn random(&mut self) -> &mut LegacyRandom {
            &mut self.random
        }
        fn game_time(&self) -> i64 {
            0
        }
        fn emit(&mut self, _: LevelEvent) {}
        fn before_state_for_placement(
            &self,
            state: BlockStateId,
            _: &PlacementContext,
            _: horizon_world::fluid::FluidState,
            answer: &mut Option<Option<BlockStateId>>,
        ) {
            self.asked.borrow_mut().push(state);
            if let Some((_, chosen)) = self.answers.iter().find(|(s, _)| *s == state) {
                *answer = Some(Some(*chosen));
            }
        }
    }
    let at = BlockPos::new(0, 70, 0);
    let stone = default("minecraft:stone");
    for (item, clicked, face, pitch, support, expected_wall, expected) in [
        (
            "sconce:floor",
            BlockPos::new(0, 69, 0),
            Direction::Up,
            80.0,
            true,
            wall,
            Some(floor_chosen),
        ),
        (
            "sconce:floor",
            BlockPos::new(-1, 70, 0),
            Direction::East,
            0.0,
            true,
            wall,
            Some(wall_chosen),
        ),
        (
            "sconce:ceiling",
            BlockPos::new(0, 71, 0),
            Direction::Down,
            -80.0,
            true,
            ceiling_wall,
            Some(ceiling_chosen),
        ),
        (
            "sconce:ceiling",
            BlockPos::new(-1, 70, 0),
            Direction::East,
            0.0,
            true,
            ceiling_wall,
            Some(ceiling_wall),
        ),
        ("sconce:floor", at, Direction::Up, 80.0, false, wall, None),
    ] {
        let mut level = Level {
            air: facts.air,
            blocks: Default::default(),
            random: LegacyRandom::new(1),
            answers: [
                (floor, floor_chosen),
                (wall, wall_chosen),
                (ceiling, ceiling_chosen),
            ],
            asked: RefCell::default(),
        };
        if support {
            level.blocks.insert(clicked, stone);
        }
        let ctx = PlaceContext {
            clicked_pos: clicked,
            face,
            hit: Vec3::new(f64::from(clicked.x) + 0.5, f64::from(clicked.y) + 0.5, 0.5),
            inside: false,
            yaw: 0.0,
            pitch,
            sneaking: false,
            item: item.into(),
            can_use_game_master_blocks: false,
        };
        let outcome = b.place_block(&mut level, &mut Ticks::default(), &ctx);
        match expected {
            Some(chosen) => assert!(
                matches!(outcome, PlaceOutcome::Placed { pos, state } if pos == at && state == chosen),
                "{item} on {face:?}"
            ),
            None => assert!(matches!(outcome, PlaceOutcome::Failed)),
        }
        assert_eq!(level.block_state(at), expected.unwrap_or(facts.air));
        assert_eq!(level.asked.borrow().first(), Some(&expected_wall));
    }
    fs::remove_dir_all(scratch).unwrap();
}

/// A small stand-in for the base root: nested folders, an empty file, an empty folder.
fn small_base(base: &Path) {
    for (name, bytes) in [
        ("items.json", &b"{}"[..]),
        ("empty.log", &b""[..]),
        ("assets/minecraft/lang/en_us.json", &b"{\"a\": 1}"[..]),
        (
            "data/minecraft/tags/block/logs.json",
            &b"{\"values\": []}"[..],
        ),
    ] {
        let path = base.join(name);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, bytes).unwrap();
    }
    fs::create_dir_all(base.join("worldgen/empty-folder")).unwrap();
}

/// Every folder (`None`) and file (`Some(bytes)`) under `root`, by relative path.
fn tree(root: &Path) -> BTreeMap<String, Option<Vec<u8>>> {
    fn walk(root: &Path, dir: &Path, out: &mut BTreeMap<String, Option<Vec<u8>>>) {
        for entry in fs::read_dir(dir).unwrap().flatten() {
            let path = entry.path();
            let rel = path
                .strip_prefix(root)
                .unwrap()
                .to_string_lossy()
                .replace('\\', "/");
            if path.is_dir() {
                out.insert(rel, None);
                walk(root, &path, out);
            } else {
                out.insert(rel, Some(fs::read(&path).unwrap()));
            }
        }
    }
    let mut out = BTreeMap::new();
    walk(root, root, &mut out);
    out
}

/// Writes into a file where it is (same data), not by replacing it: what a link shares and a copy does not.
fn edit_in_place(path: &Path, bytes: &[u8]) {
    use std::io::Write;
    let mut file = fs::File::options()
        .write(true)
        .truncate(true)
        .open(path)
        .unwrap();
    file.write_all(bytes).unwrap();
}

/// The overlay looks like the base, and shares its files (a hard link on Windows, a symlink elsewhere) rather than
/// holding copies of them.
#[test]
fn the_overlay_shares_the_base_files() {
    let scratch = std::env::temp_dir().join(format!("horizon-mod-share-{}", std::process::id()));
    let _ = fs::remove_dir_all(&scratch);
    let (base, out) = (scratch.join("base"), scratch.join("root"));
    small_base(&base);
    Overlay::new(&base, &out).unwrap();
    assert_eq!(tree(&out), tree(&base));
    edit_in_place(
        &base.join("assets/minecraft/lang/en_us.json"),
        b"{\"a\": 2}",
    );
    assert_eq!(
        fs::read(out.join("assets/minecraft/lang/en_us.json")).unwrap(),
        b"{\"a\": 2}",
        "the overlay copied the base file instead of linking it"
    );
    let _ = fs::remove_dir_all(&scratch);
}

/// Writing a file of the overlay replaces the name, so the base file it was linked to keeps its bytes and the other
/// files of the overlay still follow the base.
#[test]
fn writing_into_the_overlay_leaves_the_base_alone() {
    let scratch = std::env::temp_dir().join(format!("horizon-mod-write-{}", std::process::id()));
    let _ = fs::remove_dir_all(&scratch);
    let (base, out) = (scratch.join("base"), scratch.join("root"));
    small_base(&base);
    let overlay = Overlay::new(&base, &out).unwrap();
    let before = tree(&base);
    overlay
        .write(
            "data/minecraft/tags/block/logs.json",
            b"{\"values\": [\"mod:log\"]}",
        )
        .unwrap();
    overlay.write("items.json", b"{\"mod\": 1}").unwrap();
    overlay.write("assets/mod/new.json", b"{}").unwrap();
    assert_eq!(tree(&base), before, "a write reached the base");
    assert_eq!(
        fs::read(out.join("data/minecraft/tags/block/logs.json")).unwrap(),
        b"{\"values\": [\"mod:log\"]}"
    );
    assert_eq!(fs::read(out.join("items.json")).unwrap(), b"{\"mod\": 1}");
    edit_in_place(
        &base.join("assets/minecraft/lang/en_us.json"),
        b"{\"a\": 3}",
    );
    assert_eq!(
        fs::read(out.join("assets/minecraft/lang/en_us.json")).unwrap(),
        b"{\"a\": 3}"
    );
    // A rebuild starts by removing the overlay: that removes names, not the base's data.
    fs::remove_dir_all(&out).unwrap();
    assert_eq!(fs::read(base.join("items.json")).unwrap(), b"{}");
    let _ = fs::remove_dir_all(&scratch);
}

/// Where a hard link cannot be made (another volume, a filesystem without links) a file is copied, as it always was
/// on Windows; where it can, the file is linked.
#[test]
fn a_file_is_linked_or_else_copied() {
    let scratch = std::env::temp_dir().join(format!("horizon-mod-linkfile-{}", std::process::id()));
    let _ = fs::remove_dir_all(&scratch);
    fs::create_dir_all(&scratch).unwrap();
    let target = scratch.join("base.json");
    fs::write(&target, b"original").unwrap();

    let linked = scratch.join("linked.json");
    link_file(&target, &linked, |from, to| fs::hard_link(from, to)).unwrap();
    edit_in_place(&target, b"edited");
    assert_eq!(fs::read(&linked).unwrap(), b"edited", "not a link");

    let copied = scratch.join("copied.json");
    fs::write(&target, b"original").unwrap();
    link_file(&target, &copied, |_, _| {
        Err(std::io::Error::other("no links here"))
    })
    .unwrap();
    edit_in_place(&target, b"edited");
    assert_eq!(fs::read(&copied).unwrap(), b"original", "not a copy");

    // A target that is not there is an error whichever way the file is made.
    let missing = link_file(
        &scratch.join("missing.json"),
        &scratch.join("x.json"),
        |from, to| fs::hard_link(from, to),
    );
    assert!(missing.is_err());
    let _ = fs::remove_dir_all(&scratch);
}

/// A symlink in the base is copied through, as before; linked, the overlay's file would be a symlink too.
#[cfg(unix)]
#[test]
fn a_symlink_file_is_copied_through() {
    let scratch = std::env::temp_dir().join(format!("horizon-mod-symfile-{}", std::process::id()));
    let _ = fs::remove_dir_all(&scratch);
    fs::create_dir_all(&scratch).unwrap();
    fs::write(scratch.join("real.json"), b"real").unwrap();
    std::os::unix::fs::symlink("real.json", scratch.join("alias.json")).unwrap();
    let at = scratch.join("copy.json");
    link_file(&scratch.join("alias.json"), &at, |from, to| {
        fs::hard_link(from, to)
    })
    .unwrap();
    assert!(!fs::symlink_metadata(&at).unwrap().file_type().is_symlink());
    assert_eq!(fs::read(&at).unwrap(), b"real");
    let _ = fs::remove_dir_all(&scratch);
}

/// A declared sign text colour is the index into the dye table the signs draw with.
#[test]
fn sign_text_colors_are_the_signs_dye_ids() {
    let names: Vec<_> = crate::signs::DYE_TEXT
        .iter()
        .map(|(name, _)| *name)
        .collect();
    assert_eq!(names, horizon_mod_package::content::DYE_COLORS);
}

/// A content mod of recipes, a tag and a name, for vanilla's items: what
/// switches live (docs/design/mod-hotload.md).
fn glint_mod(dir: &Path) -> ContentMod {
    folder_mod(
        dir,
        &[
            ("horizon-mod.toml", &manifest("glint", "")),
            (
                "data/glint/recipe/diamond_from_dirt.json",
                r#"{"type": "minecraft:crafting_shapeless", "category": "misc",
                    "ingredients": ["minecraft:dirt", "minecraft:dirt"],
                    "result": {"id": "minecraft:diamond"}}"#,
            ),
            (
                "data/c/tags/item/gems/glint.json",
                r#"{"values": ["minecraft:diamond"]}"#,
            ),
            (
                "assets/glint/lang/en_us.json",
                r#"{"glint.hello": "Hello"}"#,
            ),
        ],
    )
}

#[test]
fn only_assets_and_data_switch_live() {
    let scratch = std::env::temp_dir().join(format!("horizon-mod-live-{}", std::process::id()));
    let _ = fs::remove_dir_all(&scratch);
    assert_eq!(
        live_switch(&glint_mod(&scratch.join("glint")).content),
        Ok(())
    );
    let ruby = ruby_mod(&scratch.join("ruby"));
    assert_eq!(
        live_switch(&ruby.content),
        Err("horizon.mods.switch.registries")
    );
    let effect = folder_mod(
        &scratch.join("fx"),
        &[
            ("horizon-mod.toml", &manifest("fx", "")),
            (
                "data/fx/horizon/mob_effect/glow.json",
                r#"{"category": "harmful", "color": 1}"#,
            ),
        ],
    );
    assert_eq!(
        live_switch(&effect.content),
        Err("horizon.mods.switch.registries")
    );
    for (id, file, text) in [
        (
            "ores",
            "data/ores/neoforge/biome_modifier/add.json",
            r#"{"type": "neoforge:none"}"#,
        ),
        (
            "village",
            "data/minecraft/tags/worldgen/biome/has_structure/village_plains.json",
            r#"{"values": []}"#,
        ),
        (
            "feat",
            "data/feat/worldgen/placed_feature/rock.json",
            r#"{"feature": "minecraft:ore_iron", "placement": []}"#,
        ),
    ] {
        let m = folder_mod(
            &scratch.join(id),
            &[("horizon-mod.toml", &manifest(id, "")), (file, text)],
        );
        assert_eq!(
            live_switch(&m.content),
            Err("horizon.mods.switch.worldgen"),
            "{file}"
        );
    }
    fs::remove_dir_all(&scratch).unwrap();
}

#[test]
fn roots_unused_for_a_day_are_removed() {
    let scratch = std::env::temp_dir().join(format!("horizon-mod-prune-{}", std::process::id()));
    let _ = fs::remove_dir_all(&scratch);
    let roots = scratch.join("mod-content");
    let root = |name: &str, age_s: u64| {
        let dir = roots.join(name);
        fs::create_dir_all(&dir).unwrap();
        let stamp = dir.join(STAMP);
        fs::write(&stamp, b"x").unwrap();
        let file = fs::File::options().write(true).open(&stamp).unwrap();
        file.set_modified(std::time::SystemTime::now() - std::time::Duration::from_secs(age_s))
            .unwrap();
        dir
    };
    let current = root("00000000000000aa", 3 * 86400);
    let recent = root("00000000000000bb", 60);
    let stale = root("00000000000000cc", 2 * 86400);
    // Built two days ago but reused a minute ago: its `.used` beside it keeps it (#12403).
    let reused = root("00000000000000dd", 2 * 86400);
    fs::write(used_path(&reused), b"").unwrap();
    fs::write(used_path(&stale), b"").unwrap();
    let file = fs::File::options()
        .write(true)
        .open(used_path(&stale))
        .unwrap();
    file.set_modified(std::time::SystemTime::now() - std::time::Duration::from_secs(2 * 86400))
        .unwrap();
    drop(file);
    // Not a root's name: never touched while the folder has no root of the old layout.
    let other = roots.join("notes");
    fs::create_dir_all(&other).unwrap();
    prune_roots(&roots, &current, KEEP_ROOTS);
    assert!(current.exists() && recent.exists() && other.exists() && reused.exists());
    assert!(!stale.exists() && !used_path(&stale).exists());
    // An older game's single root, built straight in the folder, goes.
    fs::write(roots.join(STAMP), b"old").unwrap();
    fs::create_dir_all(roots.join("assets/minecraft")).unwrap();
    prune_roots(&roots, &current, KEEP_ROOTS);
    assert!(!roots.join(STAMP).exists() && !roots.join("assets").exists());
    assert!(current.exists() && recent.exists());
    fs::remove_dir_all(&scratch).unwrap();
}

// These fixtures accept every listed content package on both sides. Production
// captures the inventory after admission, including active code-only packages.
fn fixture_inventory(mods: &[ContentMod]) -> horizon_mod_package::enabled::EnabledMods {
    horizon_mod_package::enabled::EnabledMods::new(
        mods.iter()
            .map(|package| (package.id.clone(), mod_api::Side::Both)),
    )
}
fn build_fixture(base: &Path, jars: &Path, mods: &[ContentMod], out: &Path) -> Result<Vec<String>> {
    super::build(base, jars, mods, out, &fixture_inventory(mods))
}
fn resource_root_fixture(
    base: &Path,
    jars: &Path,
    mods: &[ContentMod],
    cache: &Path,
) -> Result<PathBuf> {
    super::resource_root(base, jars, mods, cache, &fixture_inventory(mods))
}

#[path = "mod_content_load_conditions_tests.rs"]
mod registered_conditions_tests;
