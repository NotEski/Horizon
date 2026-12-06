//! `Mob.convertTo` with `ConversionType.SINGLE`: one mob turns into another
//! of a different type in its place, keeping what the old one had. [`common`]
//! is also what a cube mob's split children get (`SPLIT_ON_DEATH`).
use super::Mob;
use horizon_core::random::RandomSource;

/// `ConversionParams` of a `SINGLE` conversion.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Params {
    /// `keepEquipment`: the worn and held items move to the new mob, with
    /// their drop chances.
    pub keep_equipment: bool,
    /// `preserveCanPickUpLoot`.
    pub preserve_can_pick_up_loot: bool,
}
impl Params {
    /// `ConversionParams.single(mob, true, true)`, what `ConversionTracker`
    /// uses (zombie to drowned, husk to zombie, skeleton to stray).
    pub const KEEP_ALL: Self = Self {
        keep_equipment: true,
        preserve_can_pick_up_loot: true,
    };
    /// `ConversionParams.single(mob, false, false)`: the old mob's gear stays
    /// behind and the new mob keeps its own `canPickUpLoot` (`MushroomCow.shear`,
    /// `Villager.thunderHit`).
    pub const NONE: Self = Self {
        keep_equipment: false,
        preserve_can_pick_up_loot: false,
    };
}

/// `ConversionParams.AfterConversion`: what the converting mob does once the
/// new one exists (`MobEvent::Convert`'s `after`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum After {
    /// No step: `Mob.convertTo` with a bare `ConversionParams.single`.
    #[default]
    None,
    /// `AbstractPiglin.finishConversion` and `Hoglin.finishConversion`: the
    /// new mob is nauseous for 10 seconds.
    Nausea,
    /// `Pig.thunderHit`: `populateDefaultEquipmentSlots` off the pig's own
    /// random, then `setPersistenceRequired`.
    ZombifiedPiglinGear,
    /// `Villager.thunderHit`: `finalizeSpawn(CONVERSION)`, then
    /// `setPersistenceRequired`.
    Witch,
    /// `Tadpole.ageUp`: `finalizeSpawn(CONVERSION)`, then
    /// `setPersistenceRequired`.
    Finalize,
}

impl After {
    /// Whether the caller already asked `LivingConversionEvent.Pre`: the
    /// lightning picks its outcome from the answer, so `convert_to` must not
    /// ask again.
    pub fn pre_checked(self) -> bool {
        matches!(self, Self::ZombifiedPiglinGear | Self::Witch)
    }
}

/// `Pig.thunderHit`'s completion after `single`: choose the converted pig's
/// weapon from the source pig's RNG and prevent the result from despawning.
pub fn pig_thunder_hit(from: &mut Mob, to: &mut Mob) {
    let spear = from.random.next_int_bound(20).unwrap_or(1) == 0;
    to.extra.set_main_hand(Some(if spear {
        "minecraft:golden_spear".into()
    } else {
        "minecraft:golden_sword".into()
    }));
    to.persistent = true;
}

/// `ConversionType.SINGLE.convert` and `ConversionType.convertCommon`: `to`
/// is a fresh mob (`EntityType.create(level, CONVERSION)`, no spawn
/// finalization) that takes `from`'s place, motion, ride, lead, equipment,
/// effects, age, name and flags. Its health stays its own type's.
pub fn single(from: &Mob, to: &mut Mob, params: Params) {
    // copyPosition, setDeltaMovement and the old mob's vehicle.
    to.position = from.position;
    to.previous = from.position;
    to.yaw = from.yaw;
    to.previous_yaw = from.yaw;
    to.head_yaw = from.head_yaw;
    to.previous_head_yaw = from.head_yaw;
    to.head_pitch = from.head_pitch;
    to.previous_head_pitch = from.head_pitch;
    to.velocity = from.velocity;
    to.extra.mount = from.extra.mount;
    to.extra.passenger = from.extra.passenger;
    if params.keep_equipment {
        // Every slot, copyAndClear, and setDropChance from the old mob.
        for slot in horizon_items::equipment::MAINHAND..=horizon_items::equipment::BODY {
            to.extra
                .set_slot_stack(slot, from.extra.slot_stack(slot).cloned());
        }
        to.extra.gear = from.extra.gear.clone();
        to.extra.drop_chances = from.extra.drop_chances.clone();
    }
    to.fall_distance = from.fall_distance;
    to.extra.fall_flying = from.extra.fall_flying;
    to.ai.last_hurt_by_player = from.ai.last_hurt_by_player;
    to.hurt_time = from.hurt_time;
    to.body_yaw = from.body_yaw;
    to.previous_body_yaw = from.body_yaw;
    to.on_ground = from.on_ground;
    to.extra.leash = from.extra.leash;
    to.extra.leash_pending = from.extra.leash_pending;
    to.extra.leash_player = from.extra.leash_player;
    common(from, to, params.preserve_can_pick_up_loot);
    // A zombie that turns into another zombie keeps canBreakDoors.
    if super::doors::is_zombie(from.species()) && super::doors::is_zombie(to.species()) {
        super::doors::set_can_break_doors(to, from.extra.can_break_doors);
    }
}

/// `ConversionType.convertCommon`, what every conversion carries over (`SINGLE` and `SPLIT_ON_DEATH`):
/// absorption, effects, babyhood and age, the flags, the custom name. `preserve_can_pick_up_loot`
/// is the params' `preserveCanPickUpLoot`.
pub fn common(from: &Mob, to: &mut Mob, preserve_can_pick_up_loot: bool) {
    // convertCommon, in its order: the absorption first, then the effects. setAbsorptionAmount clamps to
    // the fresh mob's max_absorption.
    let maximum = *to
        .kind
        .attributes
        .get("minecraft:max_absorption")
        .unwrap_or(&0.0) as f32;
    to.absorption = from.absorption.clamp(0.0, maximum);
    // addEffect for each: Absorption's onEffectStarted raises it again.
    for effect in &from.extra.effects {
        to.add_effect(effect.id, effect.duration, effect.amplifier);
        // `new MobEffectInstance(effect)` copies its icon flag too.
        if let Some(copy) = to.extra.effects.iter_mut().find(|e| e.id == effect.id) {
            copy.show_icon = effect.show_icon;
        }
    }
    to.extra.hidden_effects = from.extra.hidden_effects.clone();
    to.extra.effect_chains = from.extra.effect_chains.clone();
    to.extra.ambient_effects = from.extra.ambient_effects.clone();
    if to
        .extra
        .effects
        .iter()
        .any(|e| e.id == "minecraft:health_boost")
    {
        super::finalize::health_boost_changed(to);
    }
    if from.is_baby() {
        super::finalize::set_baby(to, true);
    }
    // An ageable pair keeps the exact age, an adult's breeding cooldown too.
    if super::finalize::ageable(from.species()) && super::finalize::ageable(to.species()) {
        super::finalize::set_age(to, from.extra.age, None);
        to.extra.forced_age = from.extra.forced_age;
        to.extra.forced_age_timer = from.extra.forced_age_timer;
    }
    if preserve_can_pick_up_loot {
        to.extra.pick_up_loot = from.extra.pick_up_loot;
    }
    to.extra.left_handed = from.extra.left_handed;
    to.no_ai = from.no_ai;
    to.persistent |= from.persistent;
    to.name_visible = from.name_visible;
    to.invulnerable_flag = from.invulnerable_flag;
    // setInvulnerableTime(getInvulnerableTime()); the hurt cooldown is not copied.
    to.invulnerable_time = from.invulnerable_time;
    to.no_gravity = from.no_gravity;
    to.silent = from.silent;
    // COMPONENTS_TO_COPY: the custom name.
    to.custom_name = from.custom_name.clone();
    to.custom_name_text = from.custom_name_text.clone();
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mobs::world::with_test_world;
    use horizon_core::geometry::Vec3;
    use std::sync::Arc;

    #[test]
    #[ignore = "daily"]
    fn absorption_is_clamped_then_restarted_by_a_copied_absorption_effect() {
        assert!(
            with_test_world(&[], |_, types| {
                let mob = |id, kind: &str| {
                    Mob::new(id, Arc::new(types.types[kind].clone()), Vec3::ZERO, 0.0)
                };
                let mut s = mob(1, "minecraft:skeleton");
                s.absorption = 3.5;
                let mut plain = mob(2, "minecraft:stray");
                single(&s, &mut plain, Params::KEEP_ALL);
                assert_eq!(plain.absorption, 0.0);
                // AbsorptionMobEffect.onEffectStarted: 4 per level, amplifier 1.
                s.extra.effects.push(crate::mobs::StoredEffect::new(
                    "minecraft:absorption",
                    600,
                    1,
                ));
                let mut boosted = mob(3, "minecraft:stray");
                single(&s, &mut boosted, Params::KEEP_ALL);
                assert_eq!(boosted.absorption, 8.0);
                assert_eq!(
                    boosted.extra.effects,
                    vec![crate::mobs::StoredEffect::new(
                        "minecraft:absorption",
                        600,
                        1
                    )]
                );
            }),
            "vanilla data is missing"
        );
    }
}
