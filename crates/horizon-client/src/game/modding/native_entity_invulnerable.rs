//! An entity's invulnerability for native server mods, through an
//! `EntityRef` (docs/modding/src/how-to/native-mods.md, "Entity and level handles"): the
//! `Invulnerable` flag (`Entity.permanentlyInvulnerable`) and
//! `LivingEntity.damageCooldownTime`, the ticks after a hit in which a
//! weaker one does only the difference. Horizon has no counterpart yet of
//! 26.3's own `Entity.invulnerableTime` timer, so neither is offered. Reads
//! return None and writes false for a stale handle, on a client, and for a
//! kind Horizon keeps no such state for.
use super::{Game, commands::Target};
use horizon_client::mobs::Damage;
use mod_api::EntityRef;

impl Game<'_> {
    /// Whether a named causing entity is a creative player.
    pub(in crate::game) fn creative_damage_source_id(&self, id: i32) -> bool {
        id != 0
            && ((id == self.own_entity_id() && self.creative)
                || self.lan.as_ref().is_some_and(|host| {
                    host.hub
                        .guests
                        .iter()
                        .any(|g| g.entity_id == id && g.creative())
                }))
    }
    /// Ask listeners about a nonliving entity damage source.
    pub(in crate::game) fn native_nonliving_invulnerable(
        &mut self,
        id: u32,
        kind: &str,
        source: horizon_client::health::HurtSource<'_>,
        vanilla: bool,
    ) -> bool {
        crate::game::entity::damage_level_of!(self, scoped).invulnerability_check(
            horizon_client::health::Hurting::Entity(id as i32, kind, source),
            vanilla,
        )
    }
    /// A player's body, where it is kept now.
    pub(super) fn native_player_body(
        &self,
        t: Target,
    ) -> Option<&horizon_client::motion::PlayerMotion> {
        match t {
            Target::Player => self.player.as_ref(),
            Target::Guest(conn) => self.lan.as_ref()?.hub.guest(conn)?.motion.as_deref(),
            _ => None,
        }
    }
    fn native_player_body_mut(
        &mut self,
        t: Target,
    ) -> Option<&mut horizon_client::motion::PlayerMotion> {
        match t {
            Target::Player => self.player.as_mut(),
            Target::Guest(conn) => self.lan.as_mut()?.hub.guests.motion_mut(conn),
            _ => None,
        }
    }

    /// `Entity.isPermanentlyInvulnerable`: the `Invulnerable` flag, which
    /// only damage that bypasses invulnerability (the void, `/kill`) or a
    /// creative player gets past. Mobs keep it on themselves (saved with
    /// them), players on their body (arismoko/horizon#916, not saved: Horizon's player save
    /// keeps no such field yet), the other kinds in the saved `Invulnerable`
    /// tag of their entity data (arismoko/horizon#916) — the tag the item damage path
    /// already refuses by.
    pub(super) fn entity_permanently_invulnerable(&self, entity: EntityRef) -> Option<bool> {
        match self.native_entity_target(entity)? {
            Target::Mob(id) => Some(self.mobs.iter().find(|m| m.id == id)?.invulnerable_flag),
            t @ (Target::Player | Target::Guest(_)) => {
                Some(self.native_player_body(t)?.health.permanently_invulnerable)
            }
            t => Some(self.saved_invulnerable_flag(t)?),
        }
    }
    /// `Entity.setInvulnerable`: the write side of
    /// [`entity_permanently_invulnerable`](Self::entity_permanently_invulnerable):
    /// a mob's flag (saved with it), a player's body, the saved tag for the
    /// other kinds. False where the entity is gone.
    pub(super) fn entity_set_invulnerable(
        &mut self,
        entity: EntityRef,
        invulnerable: bool,
    ) -> bool {
        match self.native_entity_target(entity) {
            Some(Target::Mob(id)) => match self.mobs.iter_mut().find(|m| m.id == id) {
                Some(m) => {
                    m.invulnerable_flag = invulnerable;
                    true
                }
                None => false,
            },
            Some(t @ (Target::Player | Target::Guest(_))) => {
                self.native_player_body_mut(t).is_some_and(|p| {
                    p.health.permanently_invulnerable = invulnerable;
                    true
                })
            }
            Some(t) => self.set_saved_invulnerable_flag(t, invulnerable),
            None => false,
        }
    }

    /// The saved `Invulnerable` tag of a non-mob entity's data (arismoko/horizon#916):
    /// `false` where its entity data has none. None for a kind that keeps
    /// none (a frame, a painting, a fang).
    fn saved_invulnerable_flag(&self, t: Target) -> Option<bool> {
        let id = match t {
            Target::Stand(id) | Target::Dragon(id) | Target::Item(id) => id,
            _ => return None,
        };
        Some(self.saved_invulnerability(id).0)
    }
    /// Writes the `Invulnerable` tag into a non-mob entity's saved data
    /// (arismoko/horizon#916), the compound its own save builds on.
    fn set_saved_invulnerable_flag(&mut self, t: Target, invulnerable: bool) -> bool {
        use horizon_core::nbt::Tag;
        let id = match t {
            Target::Stand(id) | Target::Dragon(id) | Target::Item(id) => id,
            _ => return false,
        };
        let mut compound = match self.persist.raw.get(&id) {
            Some(Tag::Compound(map)) => map.clone(),
            _ => std::collections::BTreeMap::new(),
        };
        compound.insert("Invulnerable".into(), Tag::Byte(i8::from(invulnerable)));
        self.persist.raw.insert(id, Tag::Compound(compound));
        true
    }

    /// `Entity.invulnerableTime` (arismoko/horizon#916): the entity-level invulnerability
    /// window, its own field on a mob and a player — never the living damage
    /// cooldown — and the saved `invulnerable_time` tag for the other kinds.
    /// Counted down by the base tick; `isTemporarilyInvulnerable` is it above
    /// zero. None for a stale handle or a kind that keeps none.
    pub(super) fn entity_invulnerable_time(&self, entity: EntityRef) -> Option<i32> {
        match self.native_entity_target(entity)? {
            Target::Mob(id) => Some(self.mobs.iter().find(|m| m.id == id)?.invulnerable_time),
            t @ (Target::Player | Target::Guest(_)) => {
                Some(self.native_player_body(t)?.health.invulnerable_time)
            }
            t => self.saved_invulnerable_time(t),
        }
    }
    /// `Entity.setInvulnerableTime` (arismoko/horizon#916): the write side of
    /// [`native_entity_invulnerable_time`](Self::native_entity_invulnerable_time).
    /// False where the entity is gone or keeps no such field.
    pub(super) fn entity_set_invulnerable_time(&mut self, entity: EntityRef, ticks: i32) -> bool {
        let ticks = ticks.max(0);
        match self.native_entity_target(entity) {
            Some(Target::Mob(id)) => match self.mobs.iter_mut().find(|m| m.id == id) {
                Some(m) => {
                    m.invulnerable_time = ticks;
                    true
                }
                None => false,
            },
            Some(t @ (Target::Player | Target::Guest(_))) => {
                self.native_player_body_mut(t).is_some_and(|p| {
                    p.health.invulnerable_time = ticks;
                    true
                })
            }
            Some(t) => self.set_saved_invulnerable_time(t, ticks),
            None => false,
        }
    }

    /// A non-mob kind's saved invulnerability (arismoko/horizon#916), the one parse of its
    /// entity data: the `Invulnerable` flag and the `invulnerable_time`
    /// window. `(false, 0)` where its data has neither.
    fn saved_invulnerability(&self, id: u32) -> (bool, i32) {
        use horizon_core::nbt::{JavaString, Tag};
        use std::sync::LazyLock;
        // The two keys, built once: a `JavaString` is UTF-16 in a `Vec`, and building one per
        // lookup allocated twice for every armor stand, item and dragon, every tick.
        static FLAG: LazyLock<JavaString> = LazyLock::new(|| "Invulnerable".into());
        static WINDOW: LazyLock<JavaString> = LazyLock::new(|| "invulnerable_time".into());
        match self.persist.raw.get(&id) {
            Some(Tag::Compound(map)) => (
                matches!(map.get(&*FLAG), Some(Tag::Byte(1))),
                match map.get(&*WINDOW) {
                    Some(Tag::Int(ticks)) => *ticks,
                    _ => 0,
                },
            ),
            _ => (false, 0),
        }
    }
    /// The saved `invulnerable_time` tag of a non-mob entity's data (arismoko/horizon#916):
    /// 0 where its entity data has none. None for a kind that keeps none.
    fn saved_invulnerable_time(&self, t: Target) -> Option<i32> {
        let id = match t {
            Target::Stand(id) | Target::Dragon(id) | Target::Item(id) => id,
            _ => return None,
        };
        Some(self.saved_invulnerability(id).1)
    }
    /// `Entity.isInvulnerableToBase` over a non-mob kind's saved flag and
    /// window (arismoko/horizon#916) — the one place that refusal is decided: past only for
    /// `#bypasses_invulnerability` damage and a creative player's hit
    /// (`isCreativePlayer`). False where the saved state has neither.
    pub(in crate::game) fn saved_refuses_damage(
        &self,
        id: u32,
        damage_type: &str,
        creative_source: bool,
    ) -> bool {
        let (flag, window) = self.saved_invulnerability(id);
        if !flag && window <= 0 {
            return false;
        }
        let registry = &self.health_resources.damage;
        let bypass = registry
            .id(damage_type)
            .is_some_and(|kind| registry.in_tag(kind, "minecraft:bypasses_invulnerability"));
        !(bypass || creative_source)
    }
    /// `DamageSource.isCreativePlayer` (arismoko/horizon#916): the causing player's creative
    /// mode, the host's own or a guest's; false for anything else. The one
    /// decision every invulnerability gate shares with `/damage`'s and the
    /// dragon's.
    pub(in crate::game) fn creative_source_of(&self, cause: Option<Target>) -> bool {
        match cause {
            Some(Target::Player) => self.creative,
            Some(Target::Guest(conn)) => self.command_guest(conn).is_some_and(|g| g.creative()),
            _ => false,
        }
    }
    /// Writes the `invulnerable_time` tag into a non-mob entity's saved data
    /// (arismoko/horizon#916).
    fn set_saved_invulnerable_time(&mut self, t: Target, ticks: i32) -> bool {
        use horizon_core::nbt::Tag;
        let id = match t {
            Target::Stand(id) | Target::Dragon(id) | Target::Item(id) => id,
            _ => return false,
        };
        let mut compound = match self.persist.raw.get(&id) {
            Some(Tag::Compound(map)) => map.clone(),
            _ => std::collections::BTreeMap::new(),
        };
        compound.insert("invulnerable_time".into(), Tag::Int(ticks.max(0)));
        self.persist.raw.insert(id, Tag::Compound(compound));
        true
    }
    /// `Entity.baseTick`'s countdown of a non-mob kind's saved
    /// `invulnerable_time` (arismoko/horizon#916): one less each tick while it runs, so the
    /// window an entity carries in its saved data closes like a mob's and a
    /// player's do.
    pub(in crate::game) fn tick_saved_invulnerable_time(&mut self, id: u32) {
        use horizon_core::nbt::Tag;
        let ticks = self.saved_invulnerability(id).1;
        if ticks <= 0 {
            return;
        }
        let ticks = ticks - 1;
        let mut compound = match self.persist.raw.get(&id) {
            Some(Tag::Compound(map)) => map.clone(),
            _ => std::collections::BTreeMap::new(),
        };
        compound.insert("invulnerable_time".into(), Tag::Int(ticks));
        self.persist.raw.insert(id, Tag::Compound(compound));
    }

    /// `Entity.hurtServer` of `amount` from a source of `damage_type`
    /// (`minecraft:generic`'s shape), `direct` the entity that dealt it (a
    /// shot arrow) and `causing` the one responsible for it (its shooter):
    /// the engine's own hurt paths take it — the damage type, the attacker,
    /// armor, the cooldown and every hurt hook kept, the damage event the
    /// hit already broadcasts — by kind: the player's and mobs' for the
    /// living, the item, dragon and crystal branches for the damageable
    /// rest. True when the damage was taken. None for a stale handle, false
    /// for a kind that cannot be hurt or an unregistered damage type. Stale
    /// direct/causing handles are treated as absent sources.
    pub(super) fn entity_hurt(
        &mut self,
        entity: EntityRef,
        damage_type: &str,
        amount: f32,
        direct: Option<EntityRef>,
        causing: Option<EntityRef>,
    ) -> Option<bool> {
        let target = self.native_entity_target(entity)?;
        let direct = direct.and_then(|e| self.native_entity_target(e));
        let causing = causing.and_then(|e| self.native_entity_target(e));
        // `DamageSource(type, cause, at)`: the source position the knockback
        // pushes away from is the direct entity's.
        let from = direct.and_then(|t| self.target_position(t));
        Some(self.hurt_target(target, amount, damage_type, direct, causing, from))
    }

    /// `Entity.isInvulnerableTo` for a source of `damage_type`: arismoko/horizon#842's own
    /// decision, the guard every mob damage hook runs after — dead or
    /// removed, fire immunity, or the `Invulnerable` flag nothing but
    /// `#bypasses_invulnerability` gets past. None for a stale handle or a
    /// kind with no such decision (the player's paths answer their refusals
    /// at hurt time).
    pub(super) fn entity_invulnerable_to_damage(
        &self,
        entity: EntityRef,
        damage_type: &str,
    ) -> Option<bool> {
        let Target::Mob(id) = self.native_entity_target(entity)? else {
            return None;
        };
        let m = self.mobs.iter().find(|m| m.id == id)?;
        Some(self.mob_query_invulnerable(m, damage_type))
    }

    /// `Entity.isInvulnerableTo` asked of `mob` outside a hit, for a source of `damage_type`:
    /// the vanilla answer, which `entity_invulnerability_check` listeners may change.
    pub(in crate::game) fn mob_query_invulnerable(
        &self,
        mob: &horizon_client::mobs::Mob,
        damage_type: &str,
    ) -> bool {
        let source = Damage::of(Self::damage_kind(
            &self.health_resources.damage,
            damage_type,
        ));
        // LivingEntity.isInvulnerableTo's EnchantmentHelper.isImmuneToDamage. A query only
        // reads the level, so a requirement's draw comes from a copy of its random.
        let vanilla = mob.refuses_damage(&source)
            || mob.immune_by_enchantment(
                world_items!(self),
                &source,
                &horizon_client::health::NO_ATTACK,
                &mut self.world.random.clone(),
            );
        horizon_client::health::query_invulnerability(
            &self.world,
            self.pack.assets.registry,
            Some(world_items!(self)),
            Some(&self.pack.block_registries),
            &self.damage_hooks,
            horizon_client::health::Hurting::Mob(mob, &source),
            vanilla,
        )
    }

    /// `isInvulnerableToBase` of a non-living entity the acting player strikes in melee
    /// (`player_attack`), asked of listeners.
    pub(in crate::game) fn native_player_hit_invulnerable(&mut self, id: u32, kind: &str) -> bool {
        let attacker = self.own_entity_id();
        let source = horizon_client::health::HurtSource {
            damage_type: "minecraft:player_attack",
            causing: attacker,
            direct: attacker,
            position: None,
        };
        let vanilla = self.saved_refuses_damage(id, "minecraft:player_attack", self.creative);
        self.native_nonliving_invulnerable(id, kind, source, vanilla)
    }

    /// Whether `source`'s damage may hit `entity` through their teams
    /// (`Player.canHarmPlayer`, `Team.allowFriendlyFire`,
    /// `DamageSource.doTeamsAllowDamage`): allies without friendly fire
    /// cannot. Entities without a team always can. None for a stale handle.
    pub(super) fn entity_entities_team_damage_allowed(
        &self,
        entity: EntityRef,
        source: EntityRef,
    ) -> Option<bool> {
        let own = self.native_target_team(self.native_entity_target(entity)?)?;
        let their = self.native_target_team(self.native_entity_target(source)?)?;
        Some(horizon_client::scoreboard::teams_allow_damage(own, their))
    }

    /// The team an entity is on: a mob's own or its tamed owner's, the
    /// acting player's, a guest's by name.
    pub(super) fn native_target_team(
        &self,
        t: Target,
    ) -> Option<Option<&horizon_client_core::scoreboard::Team>> {
        Some(match t {
            Target::Player => self.player_team(),
            Target::Guest(conn) => self
                .score
                .board
                .players_team(&self.command_guest(conn)?.name),
            Target::Mob(id) => self.mob_team(id),
            _ => None,
        })
    }

    /// `Entity.isInvulnerableToPiercingWeapon` (`isInvulnerable`): the
    /// `Entity.isInvulnerable()`: the `Invulnerable` flag or the window
    /// `Entity.invulnerableTime` keeps open — a mob's own fields, a player's
    /// health, the saved tags for the other kinds (arismoko/horizon#916). None for a stale
    /// handle.
    pub(super) fn entity_invulnerable_to_piercing_weapon(&self, entity: EntityRef) -> Option<bool> {
        match self.native_entity_target(entity)? {
            Target::Mob(id) => Some(self.mobs.iter().find(|m| m.id == id)?.is_invulnerable()),
            t @ (Target::Player | Target::Guest(_)) => {
                let p = self.native_player_body(t)?;
                Some(p.health.permanently_invulnerable || p.health.invulnerable_time > 0)
            }
            t => {
                let id = match t {
                    Target::Stand(id) | Target::Dragon(id) | Target::Item(id) => id,
                    _ => return None,
                };
                let (flag, window) = self.saved_invulnerability(id);
                Some(flag || window > 0)
            }
        }
    }

    /// `LivingEntity.damageCooldownTime`: 20 after a hit, counting down;
    /// while it is above 10 a hit does only what it deals beyond the last
    /// one. Mobs and players.
    pub(super) fn entity_damage_cooldown_time(&self, entity: EntityRef) -> Option<i32> {
        match self.native_entity_target(entity)? {
            Target::Mob(id) => Some(self.mobs.iter().find(|m| m.id == id)?.invulnerable),
            t => Some(self.native_player_body(t)?.health.hurt.cooldown),
        }
    }
    /// Sets `LivingEntity.damageCooldownTime`, as mods do to let rapid hits
    /// through (0). Mobs and players.
    pub(super) fn entity_set_damage_cooldown_time(
        &mut self,
        entity: EntityRef,
        ticks: i32,
    ) -> bool {
        let Some(t) = self.native_entity_target(entity) else {
            return false;
        };
        match t {
            Target::Mob(id) => match self.mobs.iter_mut().find(|m| m.id == id) {
                Some(m) => {
                    m.invulnerable = ticks;
                    true
                }
                None => false,
            },
            t => match self.native_player_body_mut(t) {
                Some(p) => {
                    p.health.hurt.cooldown = ticks;
                    true
                }
                None => false,
            },
        }
    }
}

#[cfg(test)]
mod tests {
    
    
    
    




}
