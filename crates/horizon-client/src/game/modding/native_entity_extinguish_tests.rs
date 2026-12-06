//! Observable fire state, sounds and ordered random draws through typed handles.
#![cfg(test)]
use crate::game::native_entity_refs::tests::with_game;
use horizon_client::mobs::{Mob, MobEvent};
use horizon_core::{
    geometry::Vec3,
    random::{LegacyRandom, RandomSource},
};
use std::sync::Arc;

// java.util.Random(1234): first floats .6465821266174316, .2597898840904236,
// then .9513576626777649. Java float arithmetic gives pitch bits 0x3fe09a90.
const FIRST: f32 = 0.6465821;
const THIRD: f32 = 0.95135766;
const PITCH: u32 = 0x3fe09a90;

#[test]
#[ignore = "daily"]
fn extinguish_fire_uses_mob_kind_immunity_and_own_random_unlike_silent_clear() {
    with_game(|game| {
        let kind = game.res.mob_types().get("minecraft:cow").unwrap().clone();
        game.mobs
            .push(Mob::new(21, kind, Vec3::new(3.0, 64.0, 5.0), 0.0));
        let entity = game.entity(21).unwrap();
        for (ticks, immune) in [(72, false), (0, false), (-12, false), (72, true)] {
            let mob = &mut game.mobs[0];
            Arc::make_mut(&mut mob.kind).flags.fire_immune = immune;
            mob.fire_ticks = ticks;
            mob.random = horizon_core::random::EntityRandom::own(LegacyRandom::new(1234));
            mob.outbox.clear();
            assert!(entity.extinguish_fire(game));
            let mob = &mut game.mobs[0];
            assert_eq!(mob.fire_ticks, ticks.min(0));
            if ticks > 0 && !immune {
                assert_eq!(mob.outbox.len(), 1);
                let MobEvent::Sound(event, at, volume, pitch) = &mob.outbox[0] else {
                    panic!("expected extinguish sound");
                };
                assert_eq!(*event, "entity.generic.extinguish_fire");
                assert_eq!(*at, [3.0, 64.0, 5.0]);
                assert_eq!(*volume, 0.7);
                assert_eq!(pitch.to_bits(), PITCH);
                assert_eq!(mob.random.next_float(), THIRD);
            } else {
                assert!(mob.outbox.is_empty());
                assert_eq!(mob.random.next_float(), FIRST);
            }
        }
        let mob = &mut game.mobs[0];
        Arc::make_mut(&mut mob.kind).flags.fire_immune = false;
        mob.fire_ticks = 72;
        mob.random = horizon_core::random::EntityRandom::own(LegacyRandom::new(1234));
        mob.outbox.clear();
        assert!(entity.clear_fire(game));
        assert_eq!(game.mobs[0].fire_ticks, 0);
        assert!(game.mobs[0].outbox.is_empty());
        assert_eq!(game.mobs[0].random.next_float(), FIRST);
        game.mobs.clear();
        assert!(!entity.extinguish_fire(game));
    });
}
