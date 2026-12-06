//! `DecoratedPotBlock.getAnalogOutputSignal` (`getRedstoneSignalFromBlockEntity`
//! → `getRedstoneSignalFromContainer`): a pot's one slot lives in the chunk's
//! saved block entity, so a comparator beside it has to read that tag.
use super::*;
use crate::game::game_tests::tests::server_game;
use horizon_world::level::LevelAccess;

/// `getRedstoneSignalFromBlockEntity` for the block at `pos`, the path a
/// comparator's `getAnalogOutputSignal` takes.
fn signal(game: &mut Game<'_>, pos: Pos) -> i32 {
    let state = game.world.block(pos.0, pos.1, pos.2);
    game.with_level(|_, level, _| {
        level.block_entity_analog_signal(BlockPos::new(pos.0, pos.1, pos.2), state, Direction::West)
    })
}

#[test]
#[ignore = "daily"]
fn a_pot_feeds_a_comparator_from_its_saved_slot_like_a_chest() {
    let mut resources = None;
    let mut game = server_game(&mut resources);
    game.build_registries();
    game.set_allow_commands(true);
    assert!(game.run_command("fill 0 199 0 15 199 15 stone"));
    let pot = (8, 200, 8);
    let chest = (8, 200, 10);
    assert!(game.run_command("setblock 8 200 8 minecraft:decorated_pot"));
    // Vanilla's signal for one slot (`Mth.lerpDiscrete(count / 64, 0, 15)`); a
    // chest at the same fill fraction in all 27 slots reads the same.
    for (count, expected) in [(64, 15), (32, 8), (1, 1)] {
        assert!(game.run_command(&format!(
            "data merge block 8 200 8 {{item:{{id:\"minecraft:stone\",count:{count}}}}}"
        )));
        let items: Vec<String> = (0..27)
            .map(|slot| format!("{{Slot:{slot}b,id:\"minecraft:stone\",count:{count}}}"))
            .collect();
        assert!(game.run_command(&format!(
            "setblock 8 200 10 minecraft:chest{{Items:[{}]}}",
            items.join(",")
        )));
        assert_eq!(signal(&mut game, pot), expected, "a pot holding {count}");
        assert_eq!(
            signal(&mut game, chest),
            expected,
            "a chest holding {count} in every slot"
        );
    }
    assert!(game.run_command("data remove block 8 200 8 item"));
    assert!(game.run_command("data merge block 8 200 10 {Items:[]}"));
    assert_eq!(signal(&mut game, pot), 0, "an empty pot");
    assert_eq!(signal(&mut game, chest), 0, "an empty chest");
}

