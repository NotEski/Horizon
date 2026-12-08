//! `block_changed_by`: the cause each source names, and the old block entity a rollback restores
//! through `edit_blocks` and `block_entity_replace_data`, against real LAN guests.

use super::native_guest_turn_tests::with_guests;
use horizon_client::chunk::Chunk;
use horizon_core::nbt::Compound;
use mod_api::{BlockChangeCause, Hooks, ModEntry};
use std::sync::{Arc, Mutex};

type Heard = Arc<Mutex<Vec<([i32; 3], BlockChangeCause, Option<Compound>)>>>;

struct Log(Heard);

#[mod_api::__subscriptions]
impl Hooks for Log {
    fn block_changed_by(
        &self,
        _: &dyn mod_api::LevelHost,
        event: &mut mod_api::BlockChangedByEvent<'_>,
    ) {
        self.0.lock().unwrap().push((
            [event.pos.x, event.pos.y, event.pos.z],
            event.cause.clone(),
            event.old_block_entity.clone(),
        ));
    }
}

fn logging(heard: &Heard) -> mod_api::Mods {
    vec![ModEntry::new("blocklog", Box::new(Log(heard.clone())))].into()
}

/// The causes heard at `pos`, in order.
fn causes(heard: &Heard, pos: [i32; 3]) -> Vec<BlockChangeCause> {
    heard
        .lock()
        .unwrap()
        .iter()
        .filter(|(at, _, _)| *at == pos)
        .map(|(_, cause, _)| cause.clone())
        .collect()
}

fn open(game: &mut super::Game<'_>) {
    game.build_registries();
    game.set_allow_commands(true);
    game.options.dedicated = Some(Vec::new());
    game.world
        .chunks
        .insert((0, 0), Arc::new(Chunk::empty(0, 0)));
    super::Game::sync_block_change_causes();
}

#[test]
#[ignore = "daily"]
fn block_changed_by_names_the_player_the_command_the_explosion_and_the_mod() {
    use super::mod_api_host::LevelTicks;
    use crate::game::api_values::TryIntoApi;
    use mod_api::{BlockUpdateFlags, LevelWriteHost};
    let heard = Heard::default();
    mod_platform::testing::with_mods(logging(&heard), || {
        with_guests(|game| {
            open(game);
            let stone = game
                .pack
                .assets
                .registry
                .default_state("minecraft:stone")
                .unwrap();
            let api_stone = stone.try_into_api().unwrap();
            // A guest's action.
            game.as_guest(12, |g| {
                g.with_level(|_, level, ticks| {
                    LevelWriteHost::set_block(
                        &mut LevelTicks { level, ticks },
                        [3, 64, 0],
                        api_stone,
                        BlockUpdateFlags::NEIGHBORS,
                    )
                })
            })
            .unwrap();
            assert_eq!(
                causes(&heard, [3, 64, 0]),
                [BlockChangeCause::Player { uuid: 12 }]
            );
            // A command.
            assert!(game.run_command("setblock 4 64 0 stone"));
            assert_eq!(causes(&heard, [4, 64, 0]), [BlockChangeCause::Command]);
            // A blast with no entity behind it.
            game.server_explode(
                [4.5, 64.5, 0.5],
                2.0,
                super::explosion::BlockInteraction::Destroy,
                false,
            )
            .unwrap();
            assert!(
                causes(&heard, [4, 64, 0]).contains(&BlockChangeCause::Explosion {
                    kind: None,
                    uuid: None
                }),
                "{:?}",
                causes(&heard, [4, 64, 0])
            );
            // A mod's edit, which `block_changed` doesn't hear.
            let dimension = game.dim.id().to_owned();
            let edit = mod_api::BlockEdit {
                palette: vec![api_stone],
                filters: Vec::new(),
                runs: vec![mod_api::BlockRun {
                    x: 6,
                    z: 0,
                    y: 64,
                    height: 1,
                    surface: None,
                    block: 0,
                    only: None,
                }],
            };
            assert_eq!(game.edit_blocks(&dimension, &edit), Ok(1));
            assert!(matches!(
                causes(&heard, [6, 64, 0]).as_slice(),
                [BlockChangeCause::Mod { .. }]
            ));
        });
    });
}

#[test]
#[ignore = "daily"]
fn a_rollback_restores_a_chest_and_a_sign_from_what_block_changed_by_kept() {
    use crate::game::api_values::TryIntoApi;
    let heard = Heard::default();
    mod_platform::testing::with_mods(logging(&heard), || {
        with_guests(|game| {
            open(game);
            assert!(game.run_command(
                "setblock 1 64 0 chest{Items:[{Slot:0b,id:\"minecraft:apple\",count:20}]}"
            ));
            assert!(game.run_command(
                "setblock 2 64 0 oak_sign{front_text:{messages:[\"Keep out\",\"\",\"\",\"\"]}}"
            ));
            let level = game.level(game.dim.id()).unwrap();
            let before = |game: &mut super::Game<'_>, pos| {
                let entity = game.block_entity(level, pos).unwrap();
                game.block_entity_data(entity).unwrap()
            };
            let (chest, sign) = (before(game, [1, 64, 0]), before(game, [2, 64, 0]));
            assert!(chest.contains_key(&"Items".into()), "{chest:?}");
            // A grief: both go, and the log keeps what they held.
            assert!(game.run_command("fill 1 64 0 2 64 0 air"));
            let kept = |pos| {
                heard
                    .lock()
                    .unwrap()
                    .iter()
                    .rev()
                    .find(|(at, cause, _)| *at == pos && *cause == BlockChangeCause::Command)
                    .and_then(|(_, _, entity)| entity.clone())
                    .unwrap()
            };
            let (kept_chest, kept_sign) = (kept([1, 64, 0]), kept([2, 64, 0]));
            assert_eq!((&kept_chest, &kept_sign), (&chest, &sign));
            // The rollback: the blocks back in one edit, then their data.
            let registry = game.pack.assets.registry;
            let state = |name: &str| {
                registry
                    .default_state(name)
                    .unwrap()
                    .try_into_api()
                    .unwrap()
            };
            let edit = mod_api::BlockEdit {
                palette: vec![state("minecraft:chest"), state("minecraft:oak_sign")],
                filters: Vec::new(),
                runs: [(1, 0), (2, 1)]
                    .map(|(x, block)| mod_api::BlockRun {
                        x,
                        z: 0,
                        y: 64,
                        height: 1,
                        surface: None,
                        block,
                        only: None,
                    })
                    .to_vec(),
            };
            let dimension = game.dim.id().to_owned();
            assert_eq!(game.edit_blocks(&dimension, &edit), Ok(2));
            for (pos, data) in [([1, 64, 0], kept_chest), ([2, 64, 0], kept_sign)] {
                let entity = game.block_entity(level, pos).unwrap();
                game.block_entity_replace_data(entity, data).unwrap();
            }
            assert_eq!(before(game, [1, 64, 0]), chest);
            assert_eq!(before(game, [2, 64, 0]), sign);
        });
    });
}
