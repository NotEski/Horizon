//! A living entity's active effects for native server mods, through a
//! `LivingRef` (docs/modding/src/how-to/native-mods.md, "Entity and level handles"): vanilla's
//! `activeEffects` read whole, and `addEffect`, `removeEffect`,
//! `removeAllEffects` and `hasEffect` by the game's own paths, so an effect
//! a mod gives lands as a potion's or `/effect`'s does, through
//! `canBeAffected` and the added-effect hooks. Reads return `None`, writes
//! false, for a stale handle or on a client; armor stands and the dragon
//! keep no effects, as `/effect` skips them. `effect` and `effects` also read
//! on a client, for the local player, from the effects the server sent it, and
//! `effect_blend_factor` reads only there, from the fades the client ticks.
use super::Game;
use super::commands::Target;
use horizon_client::effects::{EffectInstance, PlayerEffects};
use horizon_client::mobs::Mob;
use horizon_items::items::ItemStack;
use mod_api::{ActiveEffect, EffectKey, LivingRef};

/// A player's effect as the API's load-owned key and instance data.
pub(super) fn active_effect(e: &EffectInstance) -> ActiveEffect {
    ActiveEffect::from(mod_api::__private::built::ActiveEffect {
        id: mod_api::__private::effect_key_by_index(
            e.registry_index.expect("active effect registry index"),
        )
        .expect("effects resolved at load"),
        duration: e.duration,
        amplifier: e.amplifier,
        ambient: e.ambient,
        visible: e.visible,
        show_icon: e.show_icon,
    })
}

/// A mob's stored effect as the API's: ambient and particle flags remain in their own lists.
pub(super) fn mob_effect(m: &Mob, e: &horizon_client::mobs::StoredEffect) -> ActiveEffect {
    ActiveEffect::from(mod_api::__private::built::ActiveEffect {
        id: mod_api::__private::effect_key_by_index(
            e.registry_index.expect("active effect registry index"),
        )
        .expect("effects resolved at load"),
        duration: e.duration,
        amplifier: e.amplifier,
        ambient: m.extra.ambient_effects.contains(&e.id),
        visible: !m.extra.hidden_effects.contains(&e.id),
        show_icon: e.show_icon,
    })
}

impl Game<'_> {
    /// Apply one loaded consumable effect without consuming the item.
    pub(super) fn living_apply_consume_effect(
        &mut self,
        living: LivingRef,
        stack: &ItemStack,
        index: usize,
    ) -> Option<bool> {
        let target = self.native_living_target(living)?;
        let effect = self
            .items()
            .get(&stack.item)?
            .consumable
            .as_ref()?
            .effects
            .get(index)?
            .clone();
        match target {
            t @ (Target::Player | Target::Guest(_)) => self
                .for_player(t, |g| g.apply_consume_effect(stack, &effect, None))
                .flatten(),
            Target::Mob(_) => self.apply_consume_effect(stack, &effect, Some(living)),
            _ => None,
        }
    }

    /// Where a player's or a guest's effects are: the acting player's own
    /// are the game's (swapped in by `enter_guest`; a player handle names
    /// the acting player, and a game without a hub keeps its single
    /// player's the same way), any other guest's are their hub record's.
    /// None for another kind.
    fn native_living_player_effects(&self, t: Target) -> Option<&PlayerEffects> {
        match t {
            Target::Player => Some(&self.potions.effects),
            Target::Guest(conn) if self.lan_acting == Some(conn) => Some(&self.potions.effects),
            Target::Guest(conn) => Some(&self.lan.as_ref()?.hub.guest(conn)?.effects),
            _ => None,
        }
    }

    /// `LivingEntity.addEffect(instance)`: gives the living entity the
    /// effect by the game's own path. A player's or a guest's goes through
    /// `add_player_effect` (so `MobEffectInstance.update`'s rules, the
    /// attribute modifiers, absorption and the added-effect hooks of a
    /// content mod's effect all apply); a mob's goes past `canBeAffected`
    /// (a spider shrugs off poison) into its effects with the same hooks.
    /// The amplifier is cut to 0..=255 and the duration is -1 (infinite) or
    /// ticks. False before effect resolution, for a duration below -1, an armor
    /// stand, the dragon, a stale handle or a client, or when the active
    /// instance did not change, as in vanilla's `addEffect`.
    pub(super) fn living_add_effect(&mut self, living: LivingRef, effect: &ActiveEffect) -> bool {
        let Some(def) = mod_api::__private::effect_index(effect.id)
            .and_then(horizon_client_core::potions::effect_by_index)
        else {
            return false;
        };
        if effect.duration < -1 {
            return false;
        }
        let amplifier = effect.amplifier.clamp(0, 255);
        let mut instance = EffectInstance::from_def(def, effect.duration, amplifier);
        instance.ambient = effect.ambient;
        instance.visible = effect.visible;
        instance.show_icon = effect.show_icon;
        match self.native_living_target(living) {
            Some(t @ (Target::Player | Target::Guest(_))) => self
                .for_player(t, |g| g.add_player_effect_by(instance, "plugin"))
                .unwrap_or(false),
            Some(Target::Mob(id)) => {
                let Some(m) = self.mobs.iter().find(|m| m.id == id && !m.removed) else {
                    return false;
                };
                let kind = m.kind.id.clone();
                let name =
                    mod_api::__private::effect_key_id(effect.id).expect("resolved effect name");
                let new = !m
                    .extra
                    .effects
                    .iter()
                    .any(|e| e.registry_index == Some(def.index));
                // `LivingEntity.addEffect` refuses what the mob cannot be
                // affected by, the `mob_effect_applicable` hook asked first.
                if !self.can_be_affected_resolved(Some(id as i32), &kind, name, Some(effect.id)) {
                    return false;
                }
                let Some(m) = self.mobs.iter_mut().find(|m| m.id == id && !m.removed) else {
                    return false;
                };
                let ticks = instance.duration;
                let changed = m.add_effect_instance(name, instance);
                self.mod_effect_added_resolved(effect.id, Some(id as i32), amplifier, new);
                self.effect_added_detail(name, Some(id as i32), amplifier, ticks, new, "plugin");
                changed
            }
            _ => false,
        }
    }

    /// The entity's instance of `effect` (`LivingEntity.getEffect`): its id
    /// namespaced as the registry has it, the ticks left (-1 infinite), the
    /// amplifier and the flags. The effect is a registration-slot key resolved at load.
    /// None when it has the effect not, before effect resolution, or for an armor
    /// stand, the dragon, a stale handle or a client.
    pub(super) fn living_effect(
        &self,
        living: LivingRef,
        effect: EffectKey,
    ) -> Option<ActiveEffect> {
        let def = mod_api::__private::effect_index(effect)
            .and_then(horizon_client_core::potions::effect_by_index)?;
        match self.native_living_read_target(living)? {
            t @ (Target::Player | Target::Guest(_)) => self
                .native_living_player_effects(t)?
                .get_registered(def.index)
                .map(active_effect),
            Target::Mob(id) => {
                let m = self.mobs.iter().find(|m| m.id == id && !m.removed)?;
                let e = m
                    .extra
                    .effects
                    .iter()
                    .find(|e| e.registry_index == Some(def.index))?;
                Some(mob_effect(m, e))
            }
            _ => None,
        }
    }

    /// The entity's active effects (`LivingEntity.getActiveEffects`), in the
    /// order their store keeps them, in `Some` even when it has none. None
    /// for an armor stand, the dragon, a stale handle or a client.
    pub(super) fn living_effects(&self, living: LivingRef) -> Option<Vec<ActiveEffect>> {
        match self.native_living_read_target(living)? {
            t @ (Target::Player | Target::Guest(_)) => self
                .native_living_player_effects(t)
                .map(|effects| effects.list.iter().map(active_effect).collect()),
            Target::Mob(id) => self
                .mobs
                .iter()
                .find(|m| m.id == id && !m.removed)
                .map(|m| m.extra.effects.iter().map(|e| mob_effect(m, e)).collect()),
            _ => None,
        }
    }

    /// Whether the entity has `effect` (`LivingEntity.hasEffect`), using its resolved key.
    /// False before effect resolution, for an armor stand, the dragon or a stale handle;
    /// on a client, for any entity but the local player, whose copy of what the server
    /// sent it is read.
    pub(super) fn living_potion_affected(&self, living: LivingRef, effect: EffectKey) -> bool {
        let Some(def) = mod_api::__private::effect_index(effect)
            .and_then(horizon_client_core::potions::effect_by_index)
        else {
            return false;
        };
        match self.native_living_read_target(living) {
            Some(t @ (Target::Player | Target::Guest(_))) => self
                .native_living_player_effects(t)
                .is_some_and(|effects| effects.get_registered(def.index).is_some()),
            Some(Target::Mob(id)) => self
                .mobs
                .iter()
                .find(|m| m.id == id && !m.removed)
                .is_some_and(|m| {
                    m.extra
                        .effects
                        .iter()
                        .any(|e| e.registry_index == Some(def.index))
                }),
            _ => false,
        }
    }

    /// `LivingEntity.getEffectBlendFactor(effect, partialTick)` on a client:
    /// how far the effect has faded in, from 0 to 1, between the last tick
    /// and the next at `partial`. Darkness fades in and out over 22 ticks and
    /// nausea in over 150 and out over 20 (`MobEffect.setBlendDuration`), the
    /// fades the fog, lightmap and screen spin draw. Other effects start at
    /// 0 after a blended add and interpolate to their post-countdown target
    /// during each client tick: 1 while active, 0 once expired. An unblended
    /// add starts at its target immediately; an update preserves the old blend.
    /// `partial` is not clamped. The registration-slot key is resolved at load.
    /// 0 when the entity lacks the effect. None before effect resolution, for a stale
    /// handle, or an entity other than the local player: the client keeps no
    /// other entity's effects.
    pub(super) fn living_effect_blend_factor(
        &self,
        living: LivingRef,
        effect: EffectKey,
        partial: f32,
    ) -> Option<f32> {
        let def = mod_api::__private::effect_index(effect)
            .and_then(horizon_client_core::potions::effect_by_index)?;
        let Target::Player = self.native_living_read_target(living)? else {
            return None;
        };
        let Some(e) = self.potions.effects.get_registered(def.index) else {
            return Some(0.0);
        };
        Some(match def.id {
            "darkness" => self.darkness_blend(partial),
            "nausea" => self.nausea_blend(partial),
            _ => {
                let (previous, current) = e.client_blend;
                let previous = u8::from(previous) as f32;
                let current = u8::from(current) as f32;
                previous + partial * (current - previous)
            }
        })
    }

    /// `LivingEntity.removeEffect(effect)` the way its running out goes
    /// (`LivingEntity.tickEffects` drops it): what the effect gave the
    /// player goes with it — the attribute modifiers recompute
    /// (`apply_effect_status`) and absorption's hearts leave — and a mob's
    /// hidden and ambient lists drop it too, with absorption's hearts
    /// leaving the same way its expiry takes them. False (and nothing
    /// changes) when the entity has the effect not, before effect resolution, or for
    /// an armor stand, the dragon, a stale handle or a client.
    pub(super) fn living_remove_effect(&mut self, living: LivingRef, effect: EffectKey) -> bool {
        let Some(def) = mod_api::__private::effect_index(effect)
            .and_then(horizon_client_core::potions::effect_by_index)
        else {
            return false;
        };
        match self.native_living_target(living) {
            Some(t @ (Target::Player | Target::Guest(_))) => self
                .for_player(t, |g| g.remove_player_effects(Some(def.index)))
                .unwrap_or(false),
            Some(Target::Mob(id)) => {
                let Some(amplifier) = self
                    .mobs
                    .iter()
                    .find(|m| m.id == id && !m.removed)
                    .and_then(|m| {
                        m.extra
                            .effects
                            .iter()
                            .find(|e| e.registry_index == Some(def.index))
                            .map(|e| e.amplifier)
                    })
                else {
                    return false;
                };
                // `MobEffectEvent.Remove`: refusing the removal keeps it.
                let mut cancel = false;
                self.native_mob_effect_remove(living, effect, amplifier, &mut cancel);
                if cancel {
                    return false;
                }
                self.mobs
                    .iter_mut()
                    .find(|m| m.id == id && !m.removed)
                    .is_some_and(|m| m.retain_effects(|e| e.registry_index != Some(def.index)))
            }
            _ => false,
        }
    }

    /// `LivingEntity.removeAllEffects()` the way their running out goes:
    /// every effect's attribute modifiers and absorption hearts leave with
    /// them. False when the entity has none, or for an armor stand, the
    /// dragon, a stale handle or a client.
    pub(super) fn living_remove_all_effects(&mut self, living: LivingRef) -> bool {
        match self.native_living_target(living) {
            Some(t @ (Target::Player | Target::Guest(_))) => self
                .for_player(t, |g| g.remove_player_effects(None))
                .unwrap_or(false),
            Some(Target::Mob(id)) => {
                let held: Vec<(usize, i32)> = self
                    .mobs
                    .iter()
                    .find(|m| m.id == id && !m.removed)
                    .map(|m| {
                        m.extra
                            .effects
                            .iter()
                            .filter_map(|e| e.registry_index.map(|index| (index, e.amplifier)))
                            .collect()
                    })
                    .unwrap_or_default();
                // `MobEffectEvent.Remove` per effect: a refused removal
                // keeps that effect.
                let keep: Vec<usize> = held
                    .iter()
                    .filter(|(name, amplifier)| {
                        let mut cancel = false;
                        if let Some(key) = mod_api::__private::effect_key_by_index(*name) {
                            self.native_mob_effect_remove(living, key, *amplifier, &mut cancel);
                        }
                        cancel
                    })
                    .map(|(name, _)| *name)
                    .collect();
                // The refused removals keep their effects; the rest go.
                self.mobs.iter_mut().find(|m| m.id == id && !m.removed).is_some_and(|m| {
                    m.retain_effects(|e| {
                        e.registry_index.is_some_and(|index| keep.contains(&index))
                    })
                })
            }
            _ => false,
        }
    }
}

#[cfg(test)]
mod tests {
    
    
    
    

}
