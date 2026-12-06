//! Ordinary effect blends through the public handle and the client's packet/countdown paths.
use super::super::{Game, execution_role::ExecutionRole, native_entity_refs::tests::with_game};
use horizon_client::motion::PlayerMotion;
use horizon_core::geometry::Vec3;
use horizon_protocol::{
    connection::Pipe,
    packets::play::{self, Clientbound as C},
};
use mod_api::LivingRef;
use mod_platform::__private::part_tests::effect_key;

fn with_client(test: impl FnOnce(&mut Game<'_>, LivingRef, i32)) {
    with_game(|game| {
        game.options.execution_role = ExecutionRole::Client;
        game.options.dedicated = None;
        let (client, _server) = Pipe::pair();
        game.connect_local(client, "BlendLifecycleTest").unwrap();
        let remote = game.remote.as_mut().unwrap();
        remote.logged_in = true;
        remote.entity_id = 7;
        remote.profile = 42;
        let speed = remote
            .builtin
            .get("minecraft:mob_effect")
            .unwrap()
            .id("minecraft:speed")
            .unwrap();
        game.player = Some(PlayerMotion::new(game.motion, Vec3::ZERO).unwrap());
        let living = game.living(game.entity(7).unwrap()).unwrap();
        test(game, living, speed);
    });
}

fn update(game: &mut Game<'_>, effect: i32, duration: i32, flags: i8) {
    game.handle_packet(C::UpdateMobEffect(play::UpdateMobEffect {
        id: 7,
        effect,
        amplifier: 0,
        duration,
        flags,
    }))
    .unwrap();
}

fn remove(game: &mut Game<'_>, effect: i32) {
    game.handle_packet(C::RemoveMobEffect(play::RemoveMobEffect { id: 7, effect }))
        .unwrap();
}

fn assert_blend(game: &Game<'_>, living: LivingRef, expected: [f32; 6]) {
    // Vanilla Mth.lerp does not clamp partial ticks, even outside a frame.
    for (partial, expected) in [-1.0, 0.0, 0.25, 0.5, 1.0, 2.0].into_iter().zip(expected) {
        assert_eq!(
            living.effect_blend_factor(game, effect_key("minecraft:speed"), partial),
            Some(expected),
            "partial tick {partial}"
        );
    }
    assert!(
        living
            .effect_blend_factor(game, effect_key("speed"), f32::NAN)
            .unwrap()
            .is_nan()
    );
}

#[test]
#[ignore = "daily"]
fn ordinary_effect_blends_follow_the_client_lifecycle() {
    with_client(|game, living, speed| {
        assert_eq!(
            living.effect_blend_factor(game, effect_key("speed"), f32::NAN),
            Some(0.0)
        );
        // Independent expected factors from vanilla 26.3 BlendState: its
        // constructor starts at (0, 0); tickClient counts down before blending.
        for duration in [3, -1] {
            update(game, speed, duration, 10);
            assert_blend(game, living, [0.0; 6]);
            // Repeated reads before ticking cannot start or advance a blend.
            assert_blend(game, living, [0.0; 6]);
            game.tick_client_effects();
            assert_blend(game, living, [-1.0, 0.0, 0.25, 0.5, 1.0, 2.0]);
            game.tick_client_effects();
            assert_blend(game, living, [1.0; 6]);
            if duration == 3 {
                game.tick_client_effects();
                assert_eq!(
                    living.effect(game, effect_key("speed")).unwrap().duration,
                    0
                );
                assert_blend(game, living, [2.0, 1.0, 0.75, 0.5, 0.0, -1.0]);
                game.tick_client_effects();
                assert_blend(game, living, [0.0; 6]);
            }
            remove(game, speed);
            assert_eq!(
                living.effect_blend_factor(game, effect_key("speed"), 0.5),
                Some(0.0)
            );
        }
        // A duration of one expires before its first blend tick can rise.
        for duration in [0, 1] {
            update(game, speed, duration, 10);
            assert_blend(game, living, [0.0; 6]);
            game.tick_client_effects();
            assert_blend(game, living, [0.0; 6]);
            remove(game, speed);
        }
    });
}
