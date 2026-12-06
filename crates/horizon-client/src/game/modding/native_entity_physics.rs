//! An entity's `Entity.noPhysics` for native server mods, through an
//! `EntityRef` (docs/modding/src/how-to/native-mods.md, "Entity and level
//! handles"): whether its moves pass through blocks. Offered only for the
//! kinds whose flag has one value between ticks; an item recomputes its own
//! inside its tick, so it reads None, as do the other kinds, a stale handle
//! and a client. The write is refused for the three kinds whose own tick
//! rewrites the flag; the ender dragon, an area-effect cloud, an ominous item
//! spawner and a shulker bullet take it, starting from the true value their
//! constructors set.
use super::{Game, commands::Target};
use horizon_client::mobs::Species;
use horizon_client::projectiles::{Projectile, ProjectileKind};
use mod_api::EntityRef;

impl Game<'_> {
    /// `Entity.noPhysics`: a player's is whether it spectates (`Player.tick`
    /// sets it from `isSpectator`); a mob's is the flag a mod wrote, false
    /// until then (a vex sets it only for the length of its own tick); an
    /// arrow's or a trident's is its `AbstractArrow.noPhysics`, set once a
    /// loyal trident turns back. The ender dragon, an area-effect cloud, an
    /// ominous item spawner and a shulker bullet set it in their constructors
    /// and never clear it, so theirs is the value a mod wrote, or that
    /// constructor default (`true`) until then. An armor stand's is recomputed
    /// on load, so it keeps a written value only until then; a kind Horizon
    /// does not simulate keeps it in its saved compound.
    pub(super) fn entity_no_physics(&self, entity: EntityRef) -> Option<bool> {
        match self.native_entity_target(entity)? {
            Target::Player => Some(self.player.as_ref()?.spectator),
            Target::Guest(conn) => Some(self.command_guest(conn)?.motion.as_deref()?.spectator),
            Target::Mob(id) => Some(self.mobs.iter().find(|m| m.id == id)?.no_physics),
            Target::Dragon(id) | Target::Cloud(id) | Target::Spawner(id) => {
                Some(self.stored_no_physics(id))
            }
            Target::Projectile(id) => {
                let p = self.creatures.projectiles.iter().find(|p| p.id == id)?;
                match (&p.kind, &p.arrow) {
                    (ProjectileKind::ShulkerBullet { .. }, _) => Some(self.stored_no_physics(id)),
                    (_, Some(arrow)) => Some(arrow.no_physics),
                    _ => None,
                }
            }
            Target::Trident(id) => Some(self.tridents.iter().find(|t| t.id == id)?.no_physics),
            Target::Stand(id) => {
                let stand = self.armor_stands.iter().find(|s| s.id == id)?;
                Some(stand.no_physics.unwrap_or(stand.marker || stand.no_gravity))
            }
            Target::Other(id) => Some(
                self.persist
                    .raw
                    .get(&id)
                    .is_some_and(|tag| horizon_client::entity_nbt::flag(tag, "NoPhysics")),
            ),
            _ => None,
        }
    }

    /// `Entity.noPhysics` for a kind that keeps no field of its own: the value
    /// a mod wrote, or the kind's constructor default (`true` for the dragon,
    /// an area-effect cloud, an ominous item spawner and a shulker bullet).
    fn stored_no_physics(&self, id: u32) -> bool {
        self.persist.no_physics.get(&id).copied().unwrap_or(true)
    }

    /// `Entity.noPhysics` for a native server mod: the value
    /// `entity_no_physics` reads. Server-only; a player, an item entity and a
    /// vex rewrite the flag every tick (`Player.tick`, `ItemEntity.tick`,
    /// `Vex.tick`), so they are refused by kind, and so is a client's write.
    /// An arrow's or a trident's write carries the synced flag clients read.
    /// An armor stand recomputes the flag on load, so its write is not
    /// persisted; an unsimulated kind keeps it in its saved compound. The
    /// dragon, an area-effect cloud, an ominous item spawner and a shulker
    /// bullet take the write, which replaces their constructor's `true`.
    pub(super) fn entity_set_no_physics(&mut self, entity: EntityRef, no_physics: bool) -> bool {
        if !self.is_logical_server() {
            return false;
        }
        match self.native_entity_target(entity) {
            Some(Target::Mob(id)) => {
                let Some(mob) = self.mobs.iter_mut().find(|m| m.id == id) else {
                    return false;
                };
                if mob.species() == Species::Vex {
                    return false;
                }
                mob.no_physics = no_physics;
                true
            }
            Some(Target::Dragon(id) | Target::Cloud(id) | Target::Spawner(id)) => {
                self.persist.no_physics.insert(id, no_physics);
                true
            }
            Some(Target::Projectile(id)) => {
                let Some(index) = self.creatures.projectiles.iter().position(|p| p.id == id) else {
                    return false;
                };
                if matches!(
                    self.creatures.projectiles[index].kind,
                    ProjectileKind::ShulkerBullet { .. }
                ) {
                    self.persist.no_physics.insert(id, no_physics);
                    return true;
                }
                self.creatures
                    .projectiles
                    .update(index, |p| p.set_no_physics(no_physics))
            }
            Some(Target::Trident(id)) => {
                self.tridents
                    .iter_mut()
                    .find(|t| t.id == id)
                    .is_some_and(|t| {
                        t.set_no_physics(no_physics);
                        true
                    })
            }
            Some(Target::Stand(id)) => self
                .armor_stands
                .iter_mut()
                .find(|s| s.id == id)
                .is_some_and(|s| {
                    s.no_physics = Some(no_physics);
                    true
                }),
            Some(Target::Other(id)) => {
                if !self.others.iter().any(|o| o.id == id) {
                    return false;
                }
                use horizon_core::nbt::Tag;
                let mut compound = match self.persist.raw.get(&id) {
                    Some(Tag::Compound(map)) => map.clone(),
                    _ => std::collections::BTreeMap::new(),
                };
                if no_physics {
                    compound.insert("NoPhysics".into(), Tag::Byte(1));
                } else {
                    compound.remove(&horizon_core::nbt::JavaString::from("NoPhysics"));
                }
                self.persist.raw.insert(id, Tag::Compound(compound));
                true
            }
            _ => false,
        }
    }

    /// `/kill` and the native discard drop a projectile from its list: the
    /// `noPhysics` write stored for a shulker bullet leaves with it.
    pub(super) fn remove_projectile(&mut self, id: u32) {
        self.creatures.projectiles.retain(|p| p.id != id);
        self.forget_entity(id);
    }

    /// A player's blow takes a projectile out at `i` (`hit_shulker_bullet`):
    /// the `noPhysics` write stored for a shulker bullet leaves with it.
    pub(super) fn remove_projectile_at(&mut self, i: usize) -> Projectile {
        let p = self.creatures.projectiles.remove(i);
        self.forget_entity(p.id);
        p
    }

    /// A command drops an ominous item spawner: its stored `noPhysics` write
    /// leaves with it.
    pub(super) fn remove_ominous_spawner(&mut self, id: u32) {
        self.ominous_spawners.retain(|s| s.id != id);
        self.forget_entity(id);
    }

    /// A command drops one breath cloud: its stored `noPhysics` write leaves
    /// with it.
    pub(super) fn remove_breath_cloud(&mut self, id: u32) {
        self.breath_clouds.retain(|c| c.id != id);
        self.forget_entity(id);
    }

    /// Drop every breath cloud the predicate rejects and forget each one's
    /// stored `noPhysics` write (the dragon's flame going).
    pub(super) fn retain_breath_clouds(
        &mut self,
        mut keep: impl FnMut(&super::dragon::Breath) -> bool,
    ) {
        let mut gone = Vec::new();
        self.breath_clouds.retain(|c| {
            let kept = keep(c);
            if !kept {
                gone.push(c.id);
            }
            kept
        });
        for id in gone {
            self.forget_entity(id);
        }
    }

    /// A breath cloud expiring inside a `retain_mut`: forget its stored
    /// `noPhysics` write and refuse it, in one call.
    pub(super) fn forget_expired_cloud(&mut self, id: u32) -> bool {
        self.forget_entity(id);
        false
    }

    /// An ominous item spawner finishing inside a `retain_mut`: forget its
    /// stored `noPhysics` write and refuse it, in one call.
    pub(super) fn forget_finished_spawner(&mut self, id: u32) -> bool {
        self.forget_entity(id);
        false
    }
}

#[cfg(test)]
mod tests {
    

}
