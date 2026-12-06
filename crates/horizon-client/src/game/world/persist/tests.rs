// Test module extracted without changing its logical path.
use super::*;

const MOUNT: [i32; 4] = [1, 2, 3, 4];

#[test]
fn a_saved_team_is_joined_only_when_the_scoreboard_has_it() {
    let mut board = Scoreboard::default();
    board.add_team("red");
    let with_team = |team: &str| {
        let mut t = entity("minecraft:zombie");
        if let Tag::Compound(c) = &mut t {
            c.insert("Team".into(), Tag::String(team.into()));
        }
        t
    };
    let name = "00000001-0002-0003-0004-000000000005";
    assert!(join_saved_team(&mut board, name, &with_team("red")));
    assert_eq!(
        board.players_team(name).map(|t| t.name.as_str()),
        Some("red")
    );
    // A team the scoreboard doesn't have is ignored, and the entity
    // stays on its team.
    assert!(!join_saved_team(&mut board, name, &with_team("blue")));
    assert_eq!(
        board.players_team(name).map(|t| t.name.as_str()),
        Some("red")
    );
    assert!(!join_saved_team(
        &mut board,
        "other",
        &entity("minecraft:zombie")
    ));
    assert!(board.players_team("other").is_none());
}

#[test]
fn only_mobs_and_boats_keep_a_leash_tag() {
    let with_leash = |kind: &str| {
        let mut t = entity(kind);
        if let Tag::Compound(c) = &mut t {
            c.insert("leash".into(), Tag::IntArray(vec![6, 100, 0]));
        }
        t
    };
    let has = |t: &Tag| t.get("leash").is_some();
    for kind in [
        "minecraft:armor_stand",
        "minecraft:minecart",
        "minecraft:tnt",
        "minecraft:item",
    ] {
        let mut t = with_leash(kind);
        drop_unleashable_leash(&mut t, kind, false);
        assert!(!has(&t), "{kind}");
    }
    let mut cow = with_leash("minecraft:cow");
    drop_unleashable_leash(&mut cow, "minecraft:cow", true);
    assert!(has(&cow));
    let mut boat = with_leash("minecraft:oak_boat");
    drop_unleashable_leash(&mut boat, "minecraft:oak_boat", false);
    assert!(has(&boat));
}

fn entity(kind: &str) -> Tag {
    Tag::compound([("id", Tag::String(kind.into()))])
}
fn passengers(tag: &Tag) -> Vec<String> {
    match tag.get("Passengers") {
        Some(Tag::List(l)) => l.iter().filter_map(entity_nbt::kind).collect(),
        _ => Vec::new(),
    }
}

#[test]
fn entity_attachment_boundary_does_not_alias_equal_uuid_passengers() {
    use horizon_mod_runtime::attachments::{
        AttachmentCodec, AttachmentError, AttachmentType, Attachments, Holder,
    };
    let key = AttachmentType {
        namespace: "test",
        name: "counter",
        default: || 0,
        codec: Some(AttachmentCodec {
            encode: |n: &i32| Ok([("count".into(), Tag::Int(*n))].into()),
            decode: |c| match c.get(&"count".into()) {
                Some(Tag::Int(n)) => Ok(*n),
                _ => Err(AttachmentError::Decode),
            },
        }),
        copy_on_death: false,
        sync: false,
    };
    let root_id = [1, 2, 3, 4];
    let child_id = root_id;
    let mut data = Attachments::default();
    key.set(&mut data, Holder::Level, 29).unwrap();
    let maps = [(12, data)].into();
    let mut root = Tag::compound([
        ("UUID", Tag::IntArray(root_id.to_vec())),
        (
            "Passengers",
            Tag::List(vec![Tag::compound([(
                "UUID",
                Tag::IntArray(child_id.to_vec()),
            )])]),
        ),
    ]);
    write_attachments(&mut root, 12, &maps);
    let Some(Tag::List(children)) = root.get("Passengers") else {
        panic!("passenger missing");
    };
    assert!(children[0].get(ATTACHMENTS_KEY).is_none());
    let mut loaded = HashMap::new();
    read_attachments(&root, 12, &mut loaded, false);
    assert_eq!(key.get(loaded.get_mut(&12).unwrap(), Holder::Level), Ok(29));
}

/// `remember_uuid`'s read: a map an `entity_constructing` listener made just now takes the
/// saved values over its own (`Entity.load` after the constructor), a live map that came
/// with the entity keeps its values, and no map at all is the saved one.
#[test]
fn saved_attachments_read_over_a_constructed_map_but_not_a_live_one() {
    use horizon_mod_runtime::attachments::{
        AttachmentCodec, AttachmentError, AttachmentType, Attachments, Holder,
    };
    fn key(name: &'static str) -> AttachmentType<i32> {
        AttachmentType {
            namespace: "test",
            name,
            default: || 0,
            codec: Some(AttachmentCodec {
                encode: |n: &i32| Ok([("count".into(), Tag::Int(*n))].into()),
                decode: |c| match c.get(&"count".into()) {
                    Some(Tag::Int(n)) => Ok(*n),
                    _ => Err(AttachmentError::Decode),
                },
            }),
            copy_on_death: false,
            sync: false,
        }
    }
    let (saved, unsaved) = (key("saved"), key("unsaved"));
    let uuid = [1, 2, 3, 4];
    let mut data = Attachments::default();
    saved.set(&mut data, Holder::Level, 7).unwrap();
    let tag = Tag::compound([
        ("UUID", Tag::IntArray(uuid.to_vec())),
        (ATTACHMENTS_KEY, Tag::Compound(data.to_nbt())),
    ]);
    let listener = || {
        let mut map = Attachments::default();
        saved.set(&mut map, Holder::Level, 41).unwrap();
        unsaved.set(&mut map, Holder::Level, 41).unwrap();
        HashMap::from([(12, map)])
    };

    let mut constructed = listener();
    read_attachments(&tag, 12, &mut constructed, false);
    let map = constructed.get_mut(&12).unwrap();
    assert_eq!(saved.get(map, Holder::Level), Ok(7));
    assert_eq!(unsaved.get(map, Holder::Level), Ok(41));

    let mut live = listener();
    read_attachments(&tag, 12, &mut live, true);
    assert_eq!(saved.get(live.get_mut(&12).unwrap(), Holder::Level), Ok(41));

    let mut none = HashMap::new();
    read_attachments(&tag, 12, &mut none, false);
    let map = none.get_mut(&12).unwrap();
    assert_eq!(saved.get(map, Holder::Level), Ok(7));
    assert_eq!(unsaved.get(map, Holder::Level), Ok(0));
}

/// Entities as a save before every entity held attachments wrote them (a vanilla compound
/// with its `UUID`, and `horizon:attachments` where the mod set one), loaded and saved again:
/// each comes back on the entity with its UUID, and its attachments with it.
#[test]
#[ignore = "daily"]
fn an_older_save_loads_its_entities_attachments_back_onto_them() {
    use super::super::{Audio, Game, Options, Progress, Settings, load_resources};
    let root = std::path::PathBuf::from(std::env::var_os("HORIZON_TEST_RESOURCES").unwrap());
    let settings = Settings::default();
    let loaded = load_resources(
        horizon_assets::resource_source::ResourceRoot::directory(root.clone()),
        Vec::new(),
        None,
        &root,
        &settings,
        std::time::Instant::now(),
        false,
        crate::game::execution_role::ExecutionRole::IntegratedServer,
        &Progress::new(),
        &mut |_, _| unreachable!("no menu handoff"),
    )
    .unwrap();
    let mut options = Options::parse(std::iter::empty()).unwrap().unwrap();
    options.resources = root.clone();
    options.execution_role = crate::game::execution_role::ExecutionRole::IntegratedServer;
    let mut game = Game::new(
        &loaded.resources,
        loaded.pack,
        loaded.gui.unwrap(),
        options,
        settings,
        Audio::silent(&horizon_assets::resource_source::ResourceSource::directory(
            root.to_path_buf(),
        )),
        None,
    )
    .unwrap();
    use horizon_mod_runtime::attachments::{AttachmentCodec, AttachmentError, AttachmentType};
    static MARK: AttachmentType<i32> = AttachmentType {
        namespace: "holdproof",
        name: "mark",
        default: || 0,
        codec: Some(AttachmentCodec {
            encode: |n: &i32| Ok([("n".into(), Tag::Int(*n))].into()),
            decode: |c| match c.get(&"n".into()) {
                Some(Tag::Int(n)) => Ok(*n),
                _ => Err(AttachmentError::Decode),
            },
        }),
        copy_on_death: false,
        sync: false,
    };
    let mark = |n: i32| {
        Tag::compound([(
            "holdproof",
            Tag::compound([(
                "mark",
                Tag::compound([("value", Tag::compound([("n", Tag::Int(n))]))]),
            )]),
        )])
    };
    let pos = |x: f64| Tag::List([x, 70.0, 3.0].map(|v| Tag::Double(v.to_bits())).to_vec());
    let kinds = [
        ("minecraft:zombie", vec![]),
        ("minecraft:arrow", vec![("NoGravity", Tag::Byte(1))]),
        ("minecraft:experience_orb", vec![("Value", Tag::Short(7))]),
        (
            "minecraft:falling_block",
            vec![
                (
                    "BlockState",
                    Tag::compound([("Name", Tag::String("minecraft:sand".into()))]),
                ),
                ("NoGravity", Tag::Byte(1)),
                ("Time", Tag::Int(1)),
            ],
        ),
        ("minecraft:snowball", vec![("NoGravity", Tag::Byte(1))]),
    ];
    let mut tags = Vec::new();
    let mut uuids = Vec::new();
    for (i, (kind, extra)) in kinds.iter().enumerate() {
        let n = i as i32 + 1;
        let uuid = [n, 2 * n, 3 * n, 4 * n];
        uuids.push((*kind, uuid, 1000 + n));
        let mut fields: Vec<(&str, Tag)> = vec![
            ("id", Tag::String((*kind).into())),
            ("Pos", pos(1.0 + i as f64)),
            ("UUID", Tag::IntArray(uuid.to_vec())),
            (ATTACHMENTS_KEY, mark(1000 + n)),
        ];
        fields.extend(extra.iter().cloned());
        tags.push(Tag::compound(fields));
    }
    // The level is a server's, whose attachments a mod reaches.
    game.options.dedicated = Some(Vec::new());
    game.world.queue_entity_nbt((0, 0), tags);
    game.spawn_loaded_entities();
    let saved = game.entity_chunks(&HashSet::from([(0, 0)]), false);
    let saved: Vec<&Tag> = saved.iter().flat_map(|(_, tags)| tags).collect();
    for &(kind, uuid, n) in &uuids {
        let id = game
            .persist
            .uuids
            .iter()
            .find(|(_, u)| **u == uuid)
            .map(|(id, _)| *id);
        let id = id.unwrap_or_else(|| panic!("{kind}: loaded without its UUID"));
        let map = game.attachment_map_quiet(
            mod_api::Holder::Entity(id),
            mod_api::AttachmentAccess::Existing,
        );
        let map = map.unwrap_or_else(|e| panic!("{kind}: not a holder: {e:?}"));
        assert_eq!(
            MARK.get(map, mod_api::Holder::Level),
            Ok(n),
            "{kind}: attachments not loaded"
        );
        let tag = saved.iter().find(|t| entity_nbt::uuid(t) == Some(uuid));
        let tag = tag.unwrap_or_else(|| panic!("{kind}: saved without its UUID"));
        assert_eq!(
            tag.get(ATTACHMENTS_KEY),
            Some(&mark(n)),
            "{kind}: attachments not saved back"
        );
        println!("{kind}: id {id}, UUID kept, attachments loaded and saved back");
    }
    // Pruning drops the attachments of an entity that left the level and keeps every
    // live one's, whatever list it lives in.
    let (_, zombie, _) = uuids[0];
    let zombie_id = game
        .persist
        .uuids
        .iter()
        .find(|(_, u)| **u == zombie)
        .map(|(id, _)| *id);
    game.mobs.retain(|mob| Some(mob.id) != zombie_id);
    game.prune_entity_attachments();
    for (kind, uuid, _) in uuids {
        let kept = game
            .persist
            .uuids
            .iter()
            .any(|(id, u)| *u == uuid && game.entity_attachments.contains_key(id));
        assert_eq!(kept, uuid != zombie, "{kind}: pruned wrongly");
    }
}

#[test]
fn a_lone_rider_saves_the_horse() {
    let horse = 7;
    assert_eq!(parent_vehicle_root(horse, &[], |_| None), Some(horse));
    let tag = root_vehicle_tag(MOUNT, entity("minecraft:horse"));
    assert_eq!(tag.get("Attach"), Some(&Tag::IntArray(MOUNT.to_vec())));
    let saved = tag.get("Entity").and_then(entity_nbt::kind);
    assert_eq!(saved.as_deref(), Some("minecraft:horse"));
    assert_eq!(vehicle_tree(horse, &[]), vec![horse]);
}

#[test]
fn two_players_on_one_boat_save_nothing() {
    let boat = 3;
    assert_eq!(parent_vehicle_root(boat, &[boat], |_| None), None);
    // A player on a mob in the same boat shares its tree too.
    let pig = 4;
    let of = |id| (id == pig).then_some(boat);
    assert_eq!(parent_vehicle_root(boat, &[pig], of), None);
    assert_eq!(parent_vehicle_root(boat, &[9], of), Some(boat));
}

#[test]
fn a_mob_in_a_boat_rides_under_the_boat() {
    let (boat, pig) = (3, 4);
    let of = |id| (id == pig).then_some(boat);
    assert_eq!(parent_vehicle_root(pig, &[], of), Some(boat));
    assert_eq!(vehicle_tree(boat, &[(pig, Some(boat))]), vec![boat, pig]);
    let mut tag = entity("minecraft:oak_boat");
    add_passengers(&mut tag, vec![entity("minecraft:pig")]);
    assert_eq!(passengers(&tag), ["minecraft:pig"]);
}

#[test]
fn a_cart_saves_and_takes_its_mob() {
    let (cart, zombie, chicken) = (5, 6, 8);
    // A chicken on a zombie in the cart: the cart is the root.
    let mounts = [(zombie, Some(cart)), (chicken, Some(zombie)), (9, None)];
    let of = |id| mounts.iter().find(|m| m.0 == id).and_then(|m| m.1);
    assert_eq!(parent_vehicle_root(chicken, &[], of), Some(cart));
    assert_eq!(vehicle_tree(cart, &mounts), vec![cart, zombie, chicken]);
    let mut tag = entity("minecraft:minecart");
    add_passengers(&mut tag, vec![entity("minecraft:zombie")]);
    assert_eq!(passengers(&tag), ["minecraft:zombie"]);
    // No rider leaves no empty list.
    let mut tag = entity("minecraft:minecart");
    add_passengers(&mut tag, Vec::new());
    assert!(tag.get("Passengers").is_none());
}

/// A portal arrival or a `/summon` is told as a fresh add, and the mark
/// never reaches the entity's kept or saved compound.
#[test]
fn a_fresh_add_is_told_apart_from_a_load_and_unmarked() {
    let mut loaded = Tag::Compound(Default::default());
    assert!(!take_fresh(&mut loaded));
    let mut fresh = Tag::Compound(Default::default());
    mark_fresh(&mut fresh);
    assert!(take_fresh(&mut fresh));
    assert!(!take_fresh(&mut fresh));
    assert_eq!(fresh, Tag::Compound(Default::default()));
}

#[test]
#[ignore = "daily"]
fn comparator_and_hopper_live_state_survives_chunk_reload() {
    use super::super::{Audio, Options, Progress, Settings, load_resources};
    use horizon_client::{containers::BlockEntity, items::ItemStack, save};
    fn cooldown(game: &Game<'_>) -> i32 {
        match game
            .block_entity_nbt([3, 64, 3])
            .unwrap()
            .get("TransferCooldown")
        {
            Some(Tag::Int(value)) => *value,
            _ => -1,
        }
    }
    let root = std::path::PathBuf::from(std::env::var_os("HORIZON_TEST_RESOURCES").unwrap());
    let settings = Settings::default();
    let loaded = load_resources(
        horizon_assets::resource_source::ResourceRoot::directory(root.clone()),
        Vec::new(),
        None,
        &root,
        &settings,
        std::time::Instant::now(),
        false,
        crate::game::execution_role::ExecutionRole::IntegratedServer,
        &Progress::new(),
        &mut |_, _| unreachable!("no menu handoff"),
    )
    .unwrap();
    let mut options = Options::parse(std::iter::empty()).unwrap().unwrap();
    options.resources = root.clone();
    options.headless = true;
    options.execution_role = crate::game::execution_role::ExecutionRole::IntegratedServer;
    let mut game = Game::new(
        &loaded.resources,
        loaded.pack,
        loaded.gui.unwrap(),
        options,
        settings,
        Audio::silent(&horizon_assets::resource_source::ResourceSource::directory(
            root.clone(),
        )),
        None,
    )
    .unwrap();
    let comparator = BlockPos::new(1, 64, 1);
    let hopper = (3, 64, 3);
    let barrel = (3, 63, 3);
    let mut chunk = Chunk::empty(0, 0);
    for (p, name) in [
        ((1, 64, 1), "minecraft:comparator"),
        (hopper, "minecraft:hopper"),
        (barrel, "minecraft:barrel"),
        ((1, 64, 0), "minecraft:redstone_block"),
        ((1, 63, 1), "minecraft:stone"),
    ] {
        chunk.set(
            p.0,
            p.1,
            p.2,
            game.pack.assets.registry.default_state(name).unwrap().0,
        );
    }
    let raw = |id: &str, p: (i32, i32, i32), key: &str, value: i32| {
        Tag::compound([
            ("id", Tag::String(id.into())),
            ("x", Tag::Int(p.0)),
            ("y", Tag::Int(p.1)),
            ("z", Tag::Int(p.2)),
            (key, Tag::Int(value)),
            (
                "components",
                Tag::compound([(
                    "minecraft:custom_data",
                    Tag::compound([("mark", Tag::String("preserved".into()))]),
                )]),
            ),
        ])
    };
    let mut extras = ChunkExtras::default();
    extras
        .block_entities
        .push(raw("minecraft:comparator", (1, 64, 1), "OutputSignal", 3));
    extras.block_entity_sources.push((
        hopper,
        raw("minecraft:hopper", hopper, "TransferCooldown", 22),
    ));
    chunk.saved = Some(Arc::new(extras));
    game.world.chunks.insert((0, 0), Arc::new(chunk));
    game.world.block_entities.insert(
        hopper,
        BlockEntity::Chest(vec![Some(ItemStack::new("minecraft:stone", 64)); 5]),
    );
    game.world
        .block_entities
        .insert(barrel, BlockEntity::Chest(vec![None; 27]));
    let mut trace = Vec::new();
    for (index, value) in [
        None,
        Some(Tag::Byte(-1)),
        Some(Tag::Short(23)),
        Some(Tag::Int(i32::MIN)),
        Some(Tag::Long(4_294_967_297)),
        Some(Tag::Float((-1.5f32).to_bits())),
        Some(Tag::Double(15.75f64.to_bits())),
        Some(Tag::String("wrong".into())),
    ]
    .into_iter()
    .enumerate()
    {
        let mut extra = ChunkExtras::default();
        let mut c = raw("minecraft:comparator", (1, 64, 1), "OutputSignal", 0);
        let mut h = raw("minecraft:hopper", hopper, "TransferCooldown", -1);
        for (tag, field) in [(&mut c, "OutputSignal"), (&mut h, "TransferCooldown")] {
            if let Tag::Compound(map) = tag {
                match &value {
                    Some(v) => {
                        map.insert(field.into(), v.clone());
                    }
                    None => {
                        map.remove(&field.into());
                    }
                }
            }
        }
        extra.block_entities.push(c);
        extra.block_entity_sources.push((hopper, h));
        let old = Arc::make_mut(game.world.chunks.get_mut(&(0, 0)).unwrap())
            .saved
            .replace(Arc::new(extra));
        game.register_chunk_ticks((0, 0));
        trace.push(format!(
            "integer {index} {} {}",
            game.block_ticks
                .comparator_outputs
                .get(&comparator)
                .copied()
                .unwrap_or(0),
            cooldown(&game)
        ));
        Arc::make_mut(game.world.chunks.get_mut(&(0, 0)).unwrap()).saved = old;
    }
    game.sync_tick_chunks();
    assert_eq!(
        game.block_ticks
            .comparator_outputs
            .get(&comparator)
            .copied()
            .unwrap_or(0),
        3,
        "restored comparator output"
    );
    assert_eq!(cooldown(&game), 22);
    // A real circuit update and transfer change both values since load.
    game.with_level(|b, level, ticks| b.scheduled_block_tick(level, ticks, comparator));
    assert_eq!(game.block_ticks.comparator_outputs[&comparator], 15);
    game.build_registries();
    game.set_allow_commands(true);
    assert!(game.run_command_quietly("data merge block 3 64 3 {TransferCooldown:0}"));
    for _ in 0..5 {
        game.world.game_time += 1;
        game.tick_hopper(hopper);
    }
    assert_eq!(cooldown(&game), 4);
    game.world
        .block_entities
        .insert(barrel, BlockEntity::Chest(vec![None; 27]));
    let batch = game.with_entities(game.world.chunks.values());
    let encoded = save::encode(&batch[0], game.pack.assets.registry, world_biomes!(game));
    // Streaming removes the resident chunk before preparing its save.
    let resident = game.world.chunks.remove(&(0, 0)).unwrap();
    let unloaded = game.with_entities([&resident]);
    assert_eq!(
        save::encode(&unloaded[0], game.pack.assets.registry, world_biomes!(game)).tag,
        encoded.tag
    );
    game.world.chunks.insert((0, 0), resident);
    let Some(Tag::List(tags)) = encoded.tag.get("block_entities") else {
        panic!("missing entities")
    };
    for (id, key, expected) in [
        ("minecraft:comparator", "OutputSignal", 15),
        ("minecraft:hopper", "TransferCooldown", 4),
    ] {
        let tag = tags
            .iter()
            .find(|t| text(t.get("id")).as_deref() == Some(id))
            .unwrap();
        assert_eq!(tag.get(key), Some(&Tag::Int(expected)), "{id} live save");
        assert_eq!(
            text(
                tag.get("components")
                    .unwrap()
                    .get("minecraft:custom_data")
                    .unwrap()
                    .get("mark")
            )
            .as_deref(),
            Some("preserved")
        );
    }
    // Snapshotting must not rewrite either the source chunk or its raw NBT.
    assert_eq!(
        game.world.chunks[&(0, 0)]
            .saved
            .as_ref()
            .unwrap()
            .block_entity_sources[0]
            .1
            .get("TransferCooldown"),
        Some(&Tag::Int(22))
    );
    let restored = save::decode(&encoded, game.pack.assets.registry, world_biomes!(game)).unwrap();
    game.world.block_entities.clear();
    for (p, entity) in &restored.block_entities {
        game.world.block_entities.insert(*p, entity.clone());
    }
    game.world.chunks.insert((0, 0), Arc::new(restored));
    game.hoppers.clear();
    game.block_ticks = horizon_world::level::Ticks::new(0);
    game.tick_chunks.clear();
    // Frozen: data must already show the saved values before any tick.
    assert_eq!(
        game.block_entity_nbt([1, 64, 1])
            .unwrap()
            .get("OutputSignal"),
        Some(&Tag::Int(15))
    );
    assert_eq!(
        game.block_entity_nbt([3, 64, 3])
            .unwrap()
            .get("TransferCooldown"),
        Some(&Tag::Int(4))
    );
    game.sync_tick_chunks();
    println!("persistence state 15 {} 0", cooldown(&game));
    trace.push("state 15 4 0".to_owned());
    for tick in 1..=6 {
        game.world.game_time += 1;
        game.tick_hopper(hopper);
        let BlockEntity::Chest(items) = game.world.block_entities.get(&barrel).unwrap() else {
            panic!("barrel")
        };
        let count: u32 = items.iter().flatten().map(|s| s.count).sum();
        assert_eq!(count, u32::from(tick >= 4), "transfer tick {tick}");
        let line = format!("tick {tick} {} {count}", cooldown(&game));
        println!("persistence {line}");
        trace.push(line);
    }
    if let Some(path) = std::env::var_os("HORIZON_PERSISTENCE_ORACLE") {
        assert_eq!(
            trace.join("\n"),
            std::fs::read_to_string(path).unwrap().trim()
        );
    }
    game.world.chunks.clear();
    game.sync_tick_chunks();
    assert!(!game.hoppers.contains_key(&hopper));
    assert!(
        !game
            .block_ticks
            .comparator_outputs
            .contains_key(&comparator)
    );
}
