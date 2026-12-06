//! `LivingEntity.FallFlying` on a mob: read and written by the entity tag,
//! and checked by `updateFallFlying` in every `aiStep`, with or without AI.
//! The expected flags are vanilla 26.3's, measured on loaded husks summoned
//! with `FallFlying:1b` (tools/test_mob_glide_state_parity.py).
use super::*;
use std::sync::Arc;

fn husk(types: &crate::mobs::MobTypes, no_ai: bool, chest_damage: Option<u32>) -> Mob {
    let kind = Arc::new(types.types["minecraft:husk"].clone());
    let mut m = Mob::new(1, kind, Vec3::new(8.5, 300.0, 8.5), 0.0);
    m.no_ai = no_ai;
    m.persistent = true;
    m.random.set_seed(1);
    m.extra.fall_flying = true;
    if let Some(damage) = chest_damage {
        let mut stack = crate::items::ItemStack::new("minecraft:elytra", 1);
        stack.damage = damage;
        crate::mobs::finalize::set_item_stack(&mut m, crate::mobs::finalize::CHEST, stack);
    }
    m
}

/// `Util.getRandom(slotsWithGliders, this.random)`: a wear tick takes exactly
/// one `nextInt(size)` from the mob's own random and picks that slot; the
/// other glide ticks, and a refused glide, draw nothing.
#[test]
#[ignore = "daily"]
fn the_wear_draws_once_from_the_mobs_own_random() {
    use horizon_core::equipment_slot::EquipmentSlot;
    let ran = crate::mobs::world::with_built_test_world(
        &[],
        |_, _| {},
        |w, types| {
            let mut two = husk(types, true, Some(0));
            crate::mobs::finalize::set_item_stack(
                &mut two,
                crate::mobs::finalize::HEAD,
                crate::items::ItemStack::new("minecraft:elytra", 1),
            );
            // A head elytra is not in its `equippable` slot: only the chest glides.
            for (ticks, seed, wears) in [
                (19, 7, true),
                (39, 7, true),
                (9, 7, false),
                (18, 7, false),
                (20, 7, false),
            ] {
                let mut m = husk(types, true, Some(0));
                m.extra.fall_fly_ticks = ticks;
                m.random.set_seed(seed);
                let mut expected = m.random.clone();
                let mut events = Vec::new();
                update_fall_flying(&mut m, w, &mut events);
                let glides = (ticks + 1) % 10 == 0;
                if wears {
                    assert_eq!(expected.next_int_bound(1), Ok(0));
                }
                assert_eq!(events.len(), usize::from(wears) + usize::from(glides));
                assert_eq!(m.random.next_long(), expected.next_long(), "count {ticks}");
            }
            two.extra.fall_fly_ticks = 19;
            let mut expected = two.random.clone();
            let mut events = Vec::new();
            update_fall_flying(&mut two, w, &mut events);
            assert!(matches!(
                events[..],
                [
                    MobEvent::GliderWear {
                        slot: EquipmentSlot::Chest,
                        ..
                    },
                    MobEvent::GameEvent { .. }
                ]
            ));
            let _ = expected.next_int_bound(1);
            assert_eq!(two.random.next_long(), expected.next_long());
            let mut refused = husk(types, true, None);
            refused.extra.fall_fly_ticks = 19;
            let mut expected = refused.random.clone();
            let mut events = Vec::new();
            update_fall_flying(&mut refused, w, &mut events);
            assert!(events.is_empty() && !refused.extra.fall_flying);
            assert_eq!(
                refused.random.next_long(),
                expected.next_long(),
                "no draw when refused"
            );
        },
    );
    assert!(ran, "the prepared resources were not found");
}
