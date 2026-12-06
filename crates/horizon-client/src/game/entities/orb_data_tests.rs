//! `/data merge entity <orb> {Age:42s}`: `EntityDataAccessor.setData` keeps
//! the UUID around `Entity.load`, and `ExperienceOrb.readAdditionalSaveData`
//! reads the new `Age` into the same live orb
//! (tools/test_orb_data_parity.py measures the same on vanilla 26.3).
use super::*;
use horizon_core::nbt::{Tag, parse_snbt};
use std::sync::Arc;

fn game(test: impl FnOnce(&mut Game<'_>)) {
    crate::game::native_entity_refs::tests::with_game(|game| {
        game.build_registries();
        game.set_allow_commands(true);
        game.world
            .chunks
            .insert((0, 0), Arc::new(horizon_client::chunk::Chunk::empty(0, 0)));
        test(game);
    });
}

/// Runs `command`: whether it succeeded and what it said first.
fn run(game: &mut Game<'_>, command: &str) -> (bool, Option<String>) {
    game.chat_capture = Some(Vec::new());
    let ok = game.run_command(command);
    let said = game.chat_capture.take().unwrap_or_default();
    (ok, said.first().map(horizon_client::text::Text::plain))
}

/// Loads an orb from `snbt` with the UUID `[9, 0, 0, n]`; returns its id.
fn load(game: &mut Game<'_>, snbt: &str, n: i32) -> u32 {
    game.load_orb(parse_snbt(snbt).unwrap().0, Some([9, 0, 0, n]));
    game.orbs.last().unwrap().id
}

/// #16909: an orb and an arrow summoned with `PortalCooldown:250` save it back
/// as 250 (`Entity.saveWithoutId` writes the live countdown).
#[test]
#[ignore = "daily"]
fn a_summoned_portal_cooldown_is_saved_for_an_orb_and_an_arrow() {
    game(|game| {
        let orb = load(
            game,
            "{Pos:[4.5d,100d,4.5d],Value:1s,Age:0s,Health:5s,Count:1,PortalCooldown:250}",
            3,
        );
        let tag = game.command_target_nbt(commands::Target::Orb(orb)).unwrap();
        assert_eq!(tag.get("PortalCooldown"), Some(&Tag::Int(250)));
        let tag = parse_snbt(
            "{Pos:[4.5d,100d,4.5d],Motion:[0d,0d,0d],Rotation:[0f,0f],PortalCooldown:250}",
        )
        .unwrap()
        .0;
        game.load_listed("minecraft:arrow", Some([9, 0, 0, 4]), None, tag)
            .unwrap();
        let arrow = game.next_entity;
        let tag = game
            .command_target_nbt(commands::Target::Projectile(arrow))
            .unwrap();
        assert_eq!(tag.get("PortalCooldown"), Some(&Tag::Int(250)));
        // A merged cooldown survives the read path, which writes the live value.
        assert!(
            run(
                game,
                "data merge entity 00000009-0000-0000-0000-000000000004 {PortalCooldown:120}"
            )
            .0
        );
        let tag = game
            .command_target_nbt(commands::Target::Projectile(arrow))
            .unwrap();
        assert_eq!(tag.get("PortalCooldown"), Some(&Tag::Int(120)));
        // The chunk save writes the live cooldown for both as well.
        let keys = std::collections::HashSet::from([(0, 0)]);
        let index = game.orbs.iter().position(|o| o.id == orb).unwrap();
        let (_, saved) = game.save_orb(index, &keys).unwrap();
        assert_eq!(saved.get("PortalCooldown"), Some(&Tag::Int(250)));
        let index = game
            .creatures
            .projectiles
            .iter()
            .position(|p| p.id == arrow)
            .unwrap();
        let (_, saved) = game.save_projectile(index, &keys).unwrap();
        assert_eq!(saved.get("PortalCooldown"), Some(&Tag::Int(120)));
    });
}
