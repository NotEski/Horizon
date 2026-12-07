#![cfg(test)]
//! `block_changed_by` is told right after `block_changed` for a write made while a player
//! acts, and only then.
use crate::game::native_entity_refs::tests::with_game;
use horizon_core::position::BlockPos;
use mod_api::{BlockChangedEvent, Hooks, LevelHost};
use std::sync::{Arc, Mutex};

#[derive(Default)]
struct Mod {
    /// Every notice in the order heard: `None` for `block_changed`, the player for `block_changed_by`.
    heard: Arc<Mutex<Vec<(Option<u128>, [i32; 3])>>>,
}
#[mod_api::__subscriptions]
impl Hooks for Mod {
    fn block_changed(&self, _: &dyn LevelHost, event: &mut BlockChangedEvent) {
        let pos = [event.pos.x, event.pos.y, event.pos.z];
        self.heard.lock().unwrap().push((None, pos));
    }
    fn block_changed_by(&self, _: &dyn LevelHost, event: &mut mod_api::BlockChangedByEvent) {
        let pos = [event.pos.x, event.pos.y, event.pos.z];
        self.heard.lock().unwrap().push((Some(event.player), pos));
    }
}

#[test]
#[ignore = "daily"]
fn block_changed_by_names_the_acting_player_and_is_silent_without_one() {
    let heard = Arc::new(Mutex::new(Vec::new()));
    let mods: mod_api::Mods = vec![mod_api::ModEntry::new(
        "changed_by",
        Box::new(Mod {
            heard: heard.clone(),
        }),
    )]
    .into();
    mod_platform::testing::with_mods(mods, || {
        with_game(|game| {
            game.options.dedicated = Some(Vec::new());
            game.world
                .chunks
                .insert((0, 0), Arc::new(horizon_client::chunk::Chunk::empty(0, 0)));
            let stone = game
                .pack
                .assets
                .registry
                .default_state("minecraft:stone")
                .unwrap();
            let dirt = game
                .pack
                .assets
                .registry
                .default_state("minecraft:dirt")
                .unwrap();
            // Nobody acts: only `block_changed`.
            game.with_level(|b, level, ticks| {
                b.set_block(level, ticks, BlockPos::new(2, 64, 0), stone, 3);
            });
            assert_eq!(*heard.lock().unwrap(), vec![(None, [2, 64, 0])]);
            heard.lock().unwrap().clear();
            // A guest acts: `block_changed`, then `block_changed_by` with the guest's uuid.
            game.lan_acting_uuid = Some(42);
            game.with_level(|b, level, ticks| {
                b.set_block(level, ticks, BlockPos::new(2, 64, 0), dirt, 3);
            });
            assert_eq!(
                *heard.lock().unwrap(),
                vec![(None, [2, 64, 0]), (Some(42), [2, 64, 0])]
            );
        })
    });
}
