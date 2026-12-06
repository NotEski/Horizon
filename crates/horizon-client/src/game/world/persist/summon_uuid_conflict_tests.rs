// Test module extracted without changing its logical path.
use super::*;
use crate::game::commands::Target;
use horizon_client::motion::PlayerMotion;

const PIG: &str = "NoAI:1b,NoGravity:1b,PersistenceRequired:1b,Silent:1b";

fn pig(tag: &str, n: i32, riders: &str) -> String {
    format!("{{id:\"minecraft:pig\",UUID:[I;160,0,0,{n}],Tags:[\"{tag}\"],{PIG}{riders}}}")
}
fn riders(list: &[String]) -> String {
    format!(",Passengers:[{}]", list.join(","))
}
fn summon(game: &mut Game<'_>, tag: &str, n: i32, children: &str) -> bool {
    let body = pig(tag, n, children);
    let body = body.trim_start_matches("{id:\"minecraft:pig\",");
    game.run_command(&format!("summon minecraft:pig 4.5 200 4.5 {{{body}"))
}
/// The entities in the level that carry `uuid`.
fn live(game: &Game<'_>, n: i32) -> Vec<u32> {
    let mut ids: Vec<u32> = game
        .persist
        .uuids
        .iter()
        .filter(|(_, u)| **u == [160, 0, 0, n])
        .filter(|(id, _)| game.level_entity(**id as i32).is_some())
        .map(|(id, _)| *id)
        .collect();
    ids.sort_unstable();
    ids
}
fn mob_tagged(game: &Game<'_>, tag: &str) -> Vec<u32> {
    game.mobs
        .iter()
        .filter(|m| game.tags_of(Target::Mob(m.id)).iter().any(|t| t == tag))
        .map(|m| m.id)
        .collect()
}
fn mount(game: &Game<'_>, id: u32) -> Option<u32> {
    game.mobs.iter().find(|m| m.id == id).unwrap().extra.mount
}
/// The first tag and the UUID of each saved passenger of mob `id`, in order.
fn saved_riders(game: &mut Game<'_>, id: u32) -> Vec<(String, Option<Tag>)> {
    let saved = game.command_target_nbt(Target::Mob(id)).expect("saved mob");
    let Some(Tag::List(list)) = saved.get("Passengers") else {
        return Vec::new();
    };
    list.iter()
        .map(|p| {
            let tag = match p.get("Tags") {
                Some(Tag::List(t)) => match t.first() {
                    Some(Tag::String(s)) => s.to_string().unwrap_or_default(),
                    _ => String::new(),
                },
                _ => String::new(),
            };
            (tag, p.get("UUID").cloned())
        })
        .collect()
}
fn uuid(n: i32) -> Option<Tag> {
    Some(Tag::IntArray(vec![160, 0, 0, n]))
}

/// A game with a loaded, force-loaded chunk 0 0, a live pig holding UUID
/// 100 and a live armor stand holding UUID 150.
fn with_game(test: impl FnOnce(&mut Game<'_>, u32)) {
    crate::game::native_entity_refs::tests::with_game(|game| {
        game.options.game_dir = Some(
            std::path::PathBuf::from(std::env::var_os("HORIZON_HOME").unwrap())
                .join(format!("h160-{:?}", std::thread::current().id())),
        );
        game.build_registries();
        game.set_allow_commands(true);
        game.world
            .chunks
            .insert((0, 0), Arc::new(Chunk::empty(0, 0)));
        game.block_ticks
            .add_empty_chunk(ChunkPos::new(0, 0))
            .unwrap();
        assert!(game.run_command("forceload add 0 0"));
        game.player = Some(PlayerMotion::new(game.motion, Vec3::new(2.5, 200.0, 2.5)).unwrap());
        game.creative = true;
        // Setup controls: the live actors the later trees name.
        assert!(summon(game, "h160_existing", 100, ""));
        assert!(game.run_command(
            "summon minecraft:armor_stand 1.5 200 3.5 {UUID:[I;160,0,0,150],Tags:[\"h160_stand\"],NoGravity:1b}"
        ));
        let existing = live(game, 100);
        assert_eq!(existing.len(), 1);
        assert_eq!(live(game, 150).len(), 1);
        test(game, existing[0]);
    });
}

/// Official 26.3 observations from tools/observe_summon_uuid.py: the
/// unique grandchild is resident, but its rejected vehicle disconnects it
/// from level ticking. Saving retains the object graph, not a stale NBT copy.
#[test]
#[ignore = "daily"]
fn a_resident_below_an_offlevel_passenger_round_trips_and_resumes_after_dismount() {
    with_game(|game, _| {
        crate::game::native_entity_refs::tests::prepare_entity_ticking_neighborhood(
            game,
            ChunkPos::new(0, 0),
        );
        let baby = |tag: &str, n: i32, passengers: &str| {
            pig(tag, n, passengers).replace("NoAI:1b", "Age:-1000,NoAI:1b")
        };
        let leaf = baby("h160_grandchild", 202, "");
        let child = baby("h160_rejected", 200, &riders(&[leaf]));
        let root = baby("h160_tick_root", 200, &riders(&[child]));
        assert!(game.run_command(&format!("summon minecraft:pig 4.5 200 4.5 {root}")));
        assert!(mob_tagged(game, "h160_rejected").is_empty());
        assert_eq!(live(game, 200).len(), 1);
        assert_eq!(live(game, 202).len(), 1);
        for _ in 0..5 {
            game.tick_world(true).unwrap();
        }
        let root = mob_tagged(game, "h160_tick_root")[0];
        let grandchild = mob_tagged(game, "h160_grandchild")[0];
        assert_eq!(
            game.command_target_nbt(Target::Mob(root))
                .unwrap()
                .get("Age"),
            Some(&Tag::Int(-995))
        );
        assert_eq!(
            game.command_target_nbt(Target::Mob(grandchild))
                .unwrap()
                .get("Age"),
            Some(&Tag::Int(-1000))
        );
        let vehicle = mount(game, grandchild).expect("off-level vehicle remains attached");
        assert!(game.level_entity(vehicle as i32).is_none());

        // The real chunk write/read path must reconstruct resident descendants
        // without accidentally admitting their rejected parent.
        let chunks = game.entity_chunks(&HashSet::from([(0, 0)]), true);
        assert!(game.mobs.is_empty());
        for (key, tags) in chunks {
            game.world.queue_entity_nbt(key, tags);
        }
        game.spawn_loaded_entities();
        assert!(mob_tagged(game, "h160_rejected").is_empty());
        assert_eq!(live(game, 200).len(), 1);
        assert_eq!(live(game, 202).len(), 1);
        assert!(
            game.run_command("data merge entity @e[tag=h160_grandchild,limit=1] {Health:7.0f}")
        );
        let root = mob_tagged(game, "h160_tick_root")[0];
        let saved = game.command_target_nbt(Target::Mob(root)).unwrap();
        let Some(Tag::List(children)) = saved.get("Passengers") else {
            panic!("rejected passenger was lost")
        };
        assert_eq!(children.len(), 1);
        assert_eq!(children[0].get("UUID"), uuid(200).as_ref());
        let Some(Tag::List(grandchildren)) = children[0].get("Passengers") else {
            panic!("resident descendant was lost")
        };
        assert_eq!(grandchildren.len(), 1);
        assert_eq!(
            grandchildren[0].get("Health"),
            Some(&Tag::Float(7.0f32.to_bits()))
        );
        assert_eq!(grandchildren[0].get("Age"), Some(&Tag::Int(-1000)));

        assert!(game.run_command("ride @e[tag=h160_grandchild,limit=1] dismount"));
        for _ in 0..5 {
            game.tick_world(true).unwrap();
        }
        let grandchild = mob_tagged(game, "h160_grandchild")[0];
        assert_eq!(mount(game, grandchild), None);
        assert_eq!(
            game.command_target_nbt(Target::Mob(grandchild))
                .unwrap()
                .get("Age"),
            Some(&Tag::Int(-995))
        );
        let saved = game.command_target_nbt(Target::Mob(root)).unwrap();
        let Some(Tag::List(children)) = saved.get("Passengers") else {
            panic!("rejected passenger was lost on dismount")
        };
        assert!(children[0].get("Passengers").is_none());
    });
}

/// Official 26.3 retains the removed root long enough to dismount its
/// rejected child at max(child.y, root.y), then seats the frozen grandchild.
#[test]
#[ignore = "daily"]
fn removed_root_retains_its_geometry_until_offlevel_passengers_dismount() {
    with_game(|game, _| {
        crate::game::native_entity_refs::tests::prepare_entity_ticking_neighborhood(
            game,
            ChunkPos::new(0, 0),
        );
        game.options.execution_role = crate::game::execution_role::ExecutionRole::IntegratedServer;
        let baby = |tag: &str, n: i32, passengers: &str| {
            pig(tag, n, passengers).replace("NoAI:1b", "Age:-1000,NoAI:1b")
        };
        let leaf = baby("raised_grandchild", 232, "");
        let child = baby("raised_rejected", 230, &riders(&[leaf]));
        let root = baby("raised_root", 230, &riders(&[child]));
        assert!(game.run_command(&format!("summon minecraft:pig 4.5 200 4.5 {root}")));
        for _ in 0..5 {
            game.tick_world(true).unwrap();
        }
        let chunks = game.entity_chunks(&HashSet::from([(0, 0)]), true);
        for (key, tags) in chunks {
            game.world.queue_entity_nbt(key, tags);
        }
        game.spawn_loaded_entities();
        assert!(
            game.run_command(
                "data merge entity @e[tag=raised_root,limit=1] {Pos:[4.5d,210.0d,4.5d]}"
            )
        );
        let leaf = mob_tagged(game, "raised_grandchild")[0];
        assert_eq!(game.mob_object(leaf).unwrap().position.y, 200.0);
        assert!(game.run_command("kill @e[tag=raised_root]"));
        for _ in 0..25 {
            game.tick_world(true).unwrap();
        }
        assert!(mob_tagged(game, "raised_root").is_empty());
        assert_eq!(game.mob_object(leaf).unwrap().position.y, 210.5);
        assert_eq!(
            game.command_target_nbt(Target::Mob(leaf))
                .unwrap()
                .get("Age"),
            Some(&Tag::Int(-1000))
        );
        let chunks = game.entity_chunks(&HashSet::from([(0, 0)]), true);
        for (key, tags) in chunks {
            game.world.queue_entity_nbt(key, tags);
        }
        game.spawn_loaded_entities();
        assert!(mob_tagged(game, "raised_grandchild").is_empty());
        assert!(game.persist.off_level.is_empty());
    });
}

/// Official 26.3 teleports passengers before their copied vehicle. The
/// previously rejected child takes the UUID, so the copied root is off-level.
#[test]
#[ignore = "daily"]
fn dimension_travel_admits_the_duplicate_child_before_the_copied_root() {
    with_game(|game, _| {
        game.options.execution_role = crate::game::execution_role::ExecutionRole::IntegratedServer;
        game.world_root = game.save.root.clone();
        game.enter_level(super::super::Dim::Nether).unwrap();
        assert_eq!(game.dim, super::super::Dim::Nether);
        game.world
            .chunks
            .insert((0, 0), Arc::new(Chunk::empty(0, 0)));
        game.block_ticks
            .add_empty_chunk(ChunkPos::new(0, 0))
            .unwrap();
        assert!(game.run_command("forceload add 0 0"));
        game.enter_level(super::super::Dim::Overworld).unwrap();
        assert_eq!(game.dim, super::super::Dim::Overworld);
        let baby = |tag: &str, n: i32, passengers: &str| {
            pig(tag, n, passengers).replace("NoAI:1b", "Age:-1000,NoAI:1b")
        };
        let grandchild = baby("h160_travel_grandchild", 222, "");
        let child = baby("h160_travel_rejected", 220, &riders(&[grandchild]));
        let root = baby("h160_travel_root", 220, &riders(&[child]));
        assert!(game.run_command(&format!("summon minecraft:pig 4.5 200 4.5 {root}")));
        for _ in 0..5 {
            game.tick_world(true).unwrap();
        }

        let root_id = mob_tagged(game, "h160_travel_root")[0];
        assert!(
            game.teleport_vehicle_across(
                crate::game::commands::Target::Mob(root_id),
                super::super::Dim::Nether,
                [4.5, 200.0, 4.5],
                None,
                false,
                crate::game::vehicle_teleport::TeleportMotion::Stop,
            )
            .unwrap()
        );
        assert!(mob_tagged(game, "h160_travel_root").is_empty());
        assert!(mob_tagged(game, "h160_travel_rejected").is_empty());
        assert!(mob_tagged(game, "h160_travel_grandchild").is_empty());
        game.enter_level(super::super::Dim::Nether).unwrap();
        assert!(mob_tagged(game, "h160_travel_root").is_empty());
        let child = mob_tagged(game, "h160_travel_rejected");
        let grandchild = mob_tagged(game, "h160_travel_grandchild");
        assert_eq!(child.len(), 1);
        assert_eq!(grandchild.len(), 1);
        assert_eq!(live(game, 220), child);
        assert_eq!(mount(game, grandchild[0]), Some(child[0]));
        let copied_root = mount(game, child[0]).expect("copied root object remains attached");
        assert!(game.level_entity(copied_root as i32).is_none());
        for _ in 0..5 {
            game.tick_world(true).unwrap();
        }
        for id in [child[0], grandchild[0]] {
            assert_eq!(
                game.command_target_nbt(Target::Mob(id)).unwrap().get("Age"),
                Some(&Tag::Int(-1000))
            );
        }
        // A ghost root is not independently saved by the level. Its resident
        // descendants must not be promoted to chunk roots on unload/reload.
        let chunks = game.entity_chunks(&HashSet::from([(0, 0)]), true);
        for (key, tags) in chunks {
            game.world.queue_entity_nbt(key, tags);
        }
        game.spawn_loaded_entities();
        assert!(mob_tagged(game, "h160_travel_rejected").is_empty());
        assert!(mob_tagged(game, "h160_travel_grandchild").is_empty());
        assert!(game.persist.off_level.is_empty());
    });
}

/// `ServerLevel.tryAddFreshEntityWithPassengers` / `PersistentEntitySectionManager.addEntity`:
/// vanilla adds a tree's members in order and skips one whose UUID an earlier member took;
/// that one still rides its vehicle and saves under its Passengers (#11807).
#[test]
#[ignore = "daily"]
fn summon_skips_a_uuid_taken_earlier_in_the_same_tree() {
    with_game(|game, _| {
        let mut failures = Vec::new();
        let pigs = game.mobs.len();
        if !summon(
            game,
            "h160_same_uuid",
            102,
            &riders(&[pig("h160_same_uuid_child", 102, "")]),
        ) {
            failures.push("same_uuid: summon failed".into());
        }
        let same = mob_tagged(game, "h160_same_uuid");
        if live(game, 102) != same || same.len() != 1 {
            failures.push(format!(
                "same_uuid: live 102 {:?} root {same:?}",
                live(game, 102)
            ));
        }
        if !mob_tagged(game, "h160_same_uuid_child").is_empty() {
            failures.push("same_uuid: child joined".into());
        }
        if let [root] = same[..]
            && saved_riders(game, root) != vec![("h160_same_uuid_child".into(), uuid(102))]
        {
            failures.push(format!(
                "same_uuid: saved riders {:?}",
                saved_riders(game, root)
            ));
        }

        let siblings = riders(&[
            pig("h160_sibling_a", 104, ""),
            pig("h160_sibling_b", 104, ""),
        ]);
        if !summon(game, "h160_sibling", 103, &siblings) {
            failures.push("sibling: summon failed".into());
        }
        let root = mob_tagged(game, "h160_sibling");
        let a = mob_tagged(game, "h160_sibling_a");
        if live(game, 104) != a || a.len() != 1 || root.len() != 1 {
            failures.push(format!("sibling: live 104 {:?} a {a:?}", live(game, 104)));
        } else if mount(game, a[0]) != Some(root[0]) {
            failures.push("sibling: a does not ride the root".into());
        }
        if !mob_tagged(game, "h160_sibling_b").is_empty() {
            failures.push("sibling: b joined".into());
        }
        if let [root] = root[..] {
            let saved = saved_riders(game, root);
            let expected = vec![
                ("h160_sibling_a".to_string(), uuid(104)),
                ("h160_sibling_b".to_string(), uuid(104)),
            ];
            if saved != expected {
                failures.push(format!("sibling: saved riders {saved:?}"));
            }
        }

        let leaf = riders(&[pig("h160_leaf_root_leaf", 130, "")]);
        let child = riders(&[pig("h160_leaf_root_child", 131, &leaf)]);
        if !summon(game, "h160_leaf_root", 130, &child) {
            failures.push("leaf_root: summon failed".into());
        }
        let child = mob_tagged(game, "h160_leaf_root_child");
        if !mob_tagged(game, "h160_leaf_root_leaf").is_empty() || child.len() != 1 {
            failures.push("leaf_root: leaf joined or child missing".into());
        } else if saved_riders(game, child[0]) != vec![("h160_leaf_root_leaf".into(), uuid(130))] {
            failures.push(format!(
                "leaf_root: saved riders {:?}",
                saved_riders(game, child[0])
            ));
        }
        if game.mobs.len() != pigs + 5 {
            failures.push(format!(
                "internal: mob count {} expected {}",
                game.mobs.len(),
                pigs + 5
            ));
        }
        assert!(
            failures.is_empty(),
            "summon in-tree UUID admission: {failures:#?}"
        );
    });
}

