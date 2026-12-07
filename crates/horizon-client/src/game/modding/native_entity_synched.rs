//! A mod setting what a mob keeps in its own fields and synched data: its pose
//! (`entity_set_pose`, read back by `entity_pose`) and the flags of a fox, panda, allay, vex and
//! polar bear (`entity_set_synched_state`). Both write the field the species' own AI writes, so
//! its next tick and the clients' next sync read the new value.
use super::{Game, commands::Target};
use horizon_client::mobs::{Mob, Species, fox, panda, polar_bear, sniffer, villager};
use mod_api::{EntityRef, Pose, SnifferState, SpellcasterSpell, SynchedState, SynchedValue};

/// `Pose.id`, the number `Entity.DATA_POSE` carries.
fn pose_id(pose: Pose) -> u8 {
    match pose {
        Pose::Standing => 0,
        Pose::FallFlying => 1,
        Pose::Sleeping => 2,
        Pose::Swimming => 3,
        Pose::SpinAttack => 4,
        Pose::Crouching => 5,
        Pose::LongJumping => 6,
        Pose::Dying => 7,
        Pose::Croaking => 8,
        Pose::UsingTongue => 9,
        Pose::Sitting => 10,
        Pose::Roaring => 11,
        Pose::Sniffing => 12,
        Pose::Emerging => 13,
        Pose::Digging => 14,
        Pose::Sliding => 15,
        Pose::Shooting => 16,
        Pose::Inhaling => 17,
    }
}

/// Writes `state` on `m`; false when the mob is not the kind the state belongs to.
fn write_state(m: &mut Mob, state: SynchedState, on: bool) -> bool {
    let (species, fox_bit, panda_bit) = match state {
        SynchedState::FoxSitting => (Species::Fox, fox::SITTING, 0),
        SynchedState::FoxCrouching => (Species::Fox, fox::CROUCHING, 0),
        SynchedState::FoxInterested => (Species::Fox, fox::INTERESTED, 0),
        SynchedState::FoxPouncing => (Species::Fox, fox::POUNCING, 0),
        SynchedState::FoxSleeping => (Species::Fox, fox::SLEEPING, 0),
        SynchedState::FoxFaceplanted => (Species::Fox, fox::FACEPLANTED, 0),
        SynchedState::PandaSneezing => (Species::Panda, 0, panda::FLAG_SNEEZE),
        SynchedState::PandaRolling => (Species::Panda, 0, panda::FLAG_ROLL),
        SynchedState::PandaSitting => (Species::Panda, 0, panda::FLAG_SIT),
        SynchedState::PandaOnBack => (Species::Panda, 0, panda::FLAG_ON_BACK),
        SynchedState::AllayDancing => (Species::Allay, 0, 0),
        SynchedState::VexCharging => (Species::Vex, 0, 0),
        SynchedState::PolarBearStanding => (Species::PolarBear, 0, 0),
        SynchedState::AxolotlPlayingDead => (Species::Axolotl, 0, 0),
        SynchedState::CatLying => (Species::Cat, 0, 0),
        SynchedState::PandaEating => (Species::Panda, 0, 0),
        SynchedState::PiglinDancing => (Species::Piglin, 0, 0),
        SynchedState::EndermanCreepy => (Species::Enderman, 0, 0),
        SynchedState::WolfInterested => (Species::Wolf, 0, 0),
        // A state added later that this match does not know yet.
        _ => return false,
    };
    if m.species() != species {
        return false;
    }
    match state {
        SynchedState::AllayDancing | SynchedState::VexCharging => m.extra.flag = on,
        SynchedState::PolarBearStanding => polar_bear::set_standing(m, on),
        SynchedState::CatLying | SynchedState::EndermanCreepy | SynchedState::WolfInterested => {
            m.extra.flag = on;
        }
        SynchedState::AxolotlPlayingDead => m.extra.axolotl.playing_dead = on,
        SynchedState::PandaEating => panda::set_eat(m, i32::from(on)),
        // `Piglin.setIsDancing`: `scratch[0]` dances, `scratch[1]` counts the celebration out.
        SynchedState::PiglinDancing => {
            m.extra.scratch[0] = i32::from(on);
            if !on {
                m.extra.scratch[1] = 0;
            }
        }
        _ if panda_bit != 0 => panda::set_flag(m, panda_bit, on),
        _ => fox::set_flag(m, fox_bit, on),
    }
    true
}

/// Writes `value` on `m`; false when the mob is not the kind the value belongs to.
fn write_value(m: &mut Mob, value: SynchedValue) -> bool {
    match value {
        SynchedValue::SnifferState(state) if m.species() == Species::Sniffer => {
            sniffer::set_state(
                m,
                match state {
                    SnifferState::Idling => sniffer::IDLING,
                    SnifferState::FeelingHappy => sniffer::FEELING_HAPPY,
                    SnifferState::Scenting => sniffer::SCENTING,
                    SnifferState::Sniffing => sniffer::SNIFFING,
                    SnifferState::Searching => sniffer::SEARCHING,
                    SnifferState::Digging => sniffer::DIGGING,
                    SnifferState::Rising => sniffer::RISING,
                    _ => return false,
                },
            );
            true
        }
        SynchedValue::SpellcasterSpell(spell)
            if matches!(m.species(), Species::Evoker | Species::Illusioner) =>
        {
            // `IllagerSpell.id`: 0 none, 1 summon vex, 2 fangs, 3 wololo, 4 disappear, 5 blindness.
            m.extra.variant2 = match spell {
                SpellcasterSpell::None => 0,
                SpellcasterSpell::SummonVex => 1,
                SpellcasterSpell::Fangs => 2,
                SpellcasterSpell::Wololo => 3,
                SpellcasterSpell::Disappear => 4,
                SpellcasterSpell::Blindness => 5,
                _ => return false,
            };
            true
        }
        SynchedValue::VillagerUnhappyTicks(ticks)
            if ticks >= 0
                && matches!(m.species(), Species::Villager | Species::WanderingTrader) =>
        {
            villager::set_unhappy_ticks(m, ticks);
            true
        }
        _ => false,
    }
}

impl Game<'_> {
    /// Sets one value a mob keeps in its synched data. False for another kind than the value's, a
    /// negative counter, any other entity and a stale handle.
    pub(super) fn entity_set_synched_value(
        &mut self,
        entity: EntityRef,
        value: SynchedValue,
    ) -> bool {
        self.native_mob_state_mut(entity, |m| write_value(m, value))
    }

    /// `Entity.setPose` for a mod: taken by the mobs that keep their pose in a field of their own.
    /// False for a player, a mob whose pose follows from its state, any other kind and a stale
    /// handle.
    pub(super) fn entity_set_pose(&mut self, entity: EntityRef, pose: Pose) -> bool {
        self.native_mob_state_mut(entity, |m| {
            horizon_client::mobs::sync::assign_pose(m, pose_id(pose))
        })
    }

    /// Sets one flag a mob keeps in its synched data. False for another kind than the state's, any
    /// other entity and a stale handle.
    pub(super) fn entity_set_synched_state(
        &mut self,
        entity: EntityRef,
        state: SynchedState,
        on: bool,
    ) -> bool {
        self.native_mob_state_mut(entity, |m| write_state(m, state, on))
    }

    /// Runs `write` on the mob a handle names; true when the mob was there and `write` took it.
    /// A written mob is synced to its clients on the next pass.
    fn native_mob_state_mut(
        &mut self,
        entity: EntityRef,
        write: impl FnOnce(&mut Mob) -> bool,
    ) -> bool {
        let Some(Target::Mob(id)) = self.native_entity_target(entity) else {
            return false;
        };
        let Some(mob) = self.mobs.iter_mut().find(|m| m.id == id) else {
            return false;
        };
        let taken = write(mob);
        if taken {
            mob.needs_sync = true;
        }
        taken
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use horizon_core::geometry::Vec3;

    /// A server game with one mob of `kind` as entity 40.
    fn with_mob(kind: &str, test: impl FnOnce(&mut Game<'_>, EntityRef)) {
        super::super::native_entity_refs::tests::with_game(|game| {
            game.options.dedicated = Some(Vec::new());
            let kind = game.res.mob_types().get(kind).unwrap().clone();
            game.mobs.push(Mob::new(40, kind, Vec3::ZERO, 0.0));
            let entity = game.entity(40).unwrap();
            test(game, entity);
        });
    }

    /// `Pose.id` agrees with the names `entity_pose` reads back.
    #[test]
    fn pose_ids_follow_the_names_the_read_answers() {
        use super::super::native_entity_state::POSES;
        for (pose, name) in [
            (Pose::Standing, "standing"),
            (Pose::Crouching, "crouching"),
            (Pose::Roaring, "roaring"),
            (Pose::Digging, "digging"),
            (Pose::Inhaling, "inhaling"),
            (Pose::Sliding, "sliding"),
        ] {
            assert_eq!(POSES[usize::from(pose_id(pose))], name);
        }
        for id in 0..18 {
            assert_eq!(pose_id(Pose::from_id(id)), id as u8);
        }
    }

    #[test]
    #[ignore = "daily"]
    fn a_warden_takes_a_pose_and_a_zombie_refuses_one() {
        with_mob("minecraft:warden", |game, warden| {
            assert!(game.entity_set_pose(warden, Pose::Roaring));
            assert_eq!(game.entity_pose(warden), Some("roaring"));
            assert!(game.entity_set_pose(warden, Pose::Standing));
            assert_eq!(game.entity_pose(warden), Some("standing"));
        });
        with_mob("minecraft:zombie", |game, zombie| {
            assert!(!game.entity_set_pose(zombie, Pose::Sitting));
            assert_eq!(game.entity_pose(zombie), Some("standing"));
        });
    }

    #[test]
    #[ignore = "daily"]
    fn a_fox_takes_its_flags_and_a_panda_refuses_them() {
        with_mob("minecraft:fox", |game, fox| {
            assert!(game.entity_set_synched_state(fox, SynchedState::FoxSitting, true));
            assert!(game.entity_set_synched_state(fox, SynchedState::FoxInterested, true));
            let m = &game.mobs[0];
            assert!(fox::flag(m, fox::SITTING) && fox::flag(m, fox::INTERESTED));
            assert!(!fox::flag(m, fox::SLEEPING));
            assert!(game.entity_set_synched_state(fox, SynchedState::FoxSitting, false));
            assert!(!fox::flag(&game.mobs[0], fox::SITTING));
            assert!(fox::flag(&game.mobs[0], fox::INTERESTED));
            assert!(!game.entity_set_synched_state(fox, SynchedState::PandaRolling, true));
            assert!(!game.entity_set_synched_state(fox, SynchedState::VexCharging, true));
        });
    }

    #[test]
    #[ignore = "daily"]
    fn a_panda_a_vex_an_allay_and_a_polar_bear_take_theirs() {
        with_mob("minecraft:panda", |game, panda| {
            assert!(game.entity_set_synched_state(panda, SynchedState::PandaSneezing, true));
            assert!(game.entity_set_synched_state(panda, SynchedState::PandaRolling, true));
            assert_eq!(
                panda::get(&game.mobs[0]).unwrap().flags,
                panda::FLAG_SNEEZE | panda::FLAG_ROLL
            );
            assert!(game.entity_set_synched_state(panda, SynchedState::PandaRolling, false));
            assert_eq!(panda::get(&game.mobs[0]).unwrap().flags, panda::FLAG_SNEEZE);
            assert!(!game.entity_set_synched_state(panda, SynchedState::FoxSitting, true));
        });
        for (kind, state) in [
            ("minecraft:vex", SynchedState::VexCharging),
            ("minecraft:allay", SynchedState::AllayDancing),
            ("minecraft:polar_bear", SynchedState::PolarBearStanding),
        ] {
            with_mob(kind, |game, entity| {
                assert!(game.entity_set_synched_state(entity, state, true));
                assert!(game.mobs[0].extra.flag);
                assert!(game.entity_set_synched_state(entity, state, false));
                assert!(!game.mobs[0].extra.flag);
            });
        }
    }

    #[test]
    #[ignore = "daily"]
    fn the_leftover_flags_land_in_their_species_fields() {
        for (kind, state) in [
            ("minecraft:cat", SynchedState::CatLying),
            ("minecraft:enderman", SynchedState::EndermanCreepy),
            ("minecraft:wolf", SynchedState::WolfInterested),
        ] {
            with_mob(kind, |game, entity| {
                assert!(game.entity_set_synched_state(entity, state, true));
                assert!(game.mobs[0].extra.flag);
                assert!(game.entity_set_synched_state(entity, state, false));
                assert!(!game.mobs[0].extra.flag);
                assert!(!game.entity_set_synched_state(entity, SynchedState::FoxSitting, true));
            });
        }
        with_mob("minecraft:axolotl", |game, entity| {
            assert!(game.entity_set_synched_state(entity, SynchedState::AxolotlPlayingDead, true));
            assert!(game.mobs[0].extra.axolotl.playing_dead);
            assert!(!game.entity_set_synched_state(entity, SynchedState::CatLying, true));
        });
        with_mob("minecraft:panda", |game, entity| {
            assert!(game.entity_set_synched_state(entity, SynchedState::PandaEating, true));
            assert!(game.entity_set_synched_state(entity, SynchedState::PandaEating, false));
        });
        with_mob("minecraft:piglin", |game, entity| {
            assert!(game.entity_set_synched_state(entity, SynchedState::PiglinDancing, true));
            assert_eq!(game.mobs[0].extra.scratch[0], 1);
            assert!(game.entity_set_synched_state(entity, SynchedState::PiglinDancing, false));
            assert_eq!(game.mobs[0].extra.scratch[0], 0);
        });
        with_mob("minecraft:piglin_brute", |game, entity| {
            assert!(!game.entity_set_synched_state(entity, SynchedState::PiglinDancing, true));
        });
    }

    #[test]
    #[ignore = "daily"]
    fn a_sniffer_a_caster_and_a_villager_take_their_values() {
        with_mob("minecraft:sniffer", |game, entity| {
            let digging = SynchedValue::SnifferState(SnifferState::Digging);
            assert!(game.entity_set_synched_value(entity, digging));
            assert_eq!(sniffer::state(&game.mobs[0]), sniffer::DIGGING);
            assert!(!game.entity_set_synched_value(entity, SynchedValue::VillagerUnhappyTicks(5)));
        });
        with_mob("minecraft:evoker", |game, entity| {
            let wololo = SynchedValue::SpellcasterSpell(SpellcasterSpell::Wololo);
            assert!(game.entity_set_synched_value(entity, wololo));
            assert_eq!(game.mobs[0].extra.variant2, 3);
            let none = SynchedValue::SpellcasterSpell(SpellcasterSpell::None);
            assert!(game.entity_set_synched_value(entity, none));
            assert_eq!(game.mobs[0].extra.variant2, 0);
        });
        with_mob("minecraft:villager", |game, entity| {
            assert!(game.entity_set_synched_value(entity, SynchedValue::VillagerUnhappyTicks(40)));
            assert_eq!(game.mobs[0].extra.ints[0], 40);
            assert!(!game.entity_set_synched_value(entity, SynchedValue::VillagerUnhappyTicks(-1)));
            assert!(!game.entity_set_synched_value(
                entity,
                SynchedValue::SpellcasterSpell(SpellcasterSpell::Fangs)
            ));
        });
    }
}
