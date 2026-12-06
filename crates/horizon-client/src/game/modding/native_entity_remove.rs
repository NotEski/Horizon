//! Removing an entity for native server mods, through an `EntityRef`
//! (docs/modding/src/how-to/native-mods.md, "Entity and level handles", #7387): `Entity.discard`
//! and `Entity.remove` with a reason. Nothing dies and nothing drops loot.
//! `Entity.spawnAtLocation` drops an item at one.
//! Outside a mod block-entity tick, `Entity.setRemoved` tells the world at the call:
//! the handle and selectors stop finding it, passengers get off and mods hear it leave.
//! Inside a transaction the handle stops finding it at the call, and the rest waits for the root
//! commit (`transactions/entities.rs`); an abort leaves it as it was.
//! Dropped-item removal inside that tick is instead staged with its final snapshot;
//! scoped reads hide it immediately, while the leave notification waits for publication. A mob's list entry is marked at once too; the other
//! kinds stay in their lists until the level's next sweep of departed
//! entities, a few times per tick, so a hook that removes one never shifts the
//! lists the game is walking. A vehicle with a chest spills it at that sweep, as vanilla's `remove` does.
use super::{Game, commands::Target};
use horizon_client::items::ItemStack;
use horizon_core::{geometry::Vec3, position::BlockPos};
use mod_api::{EntityRef, RemovalReason};

impl Game<'_> {
    /// Removes the entity with no death and no loot (`Entity.discard`): a
    /// chest boat or a minecart with a chest still drops what it holds, and
    /// a boat its lead, as vanilla's `remove` does. False for a player, a dragon part,
    /// or a stale handle.
    pub(super) fn entity_discard(&mut self, entity: EntityRef) -> bool {
        self.entity_remove(entity, RemovalReason::Discarded)
    }
    /// Removes the entity for `reason` (`Entity.remove`): `Discarded`, as
    /// `discard`, or `Killed`, which also runs a mob's effects that act on
    /// removal (Oozing's slimes, Weaving's cobwebs, Wind Charged's burst),
    /// still with no death and no loot. False for a player, a dragon part, or a stale
    /// handle.
    pub(super) fn entity_remove(&mut self, entity: EntityRef, reason: RemovalReason) -> bool {
        let killed = reason == RemovalReason::Killed;
        match self.native_entity_target(entity) {
            // A part leaves the level with its dragon, never alone.
            None | Some(Target::Player | Target::Guest(_) | Target::DragonPart(_)) => false,
            Some(Target::Item(id)) if self.block_entity_tick_key.is_some() => {
                self.stage_tick_item(id, None).unwrap_or(false)
            }
            Some(t) if self.journal_removal(entity, t, killed) => true,
            Some(Target::Mob(id)) => {
                self.remove_mob_now(id, killed);
                true
            }
            Some(t) => {
                self.remove_target_now(entity, t);
                true
            }
        }
    }
    /// `Entity.setRemoved` of `t`, which `entity` names and is no mob, player or dragon part.
    pub(in crate::game) fn remove_target_now(&mut self, entity: EntityRef, t: Target) {
        // Read before the entity counts as removed: its handle stops resolving.
        let vehicle_y = match t {
            Target::Boat(id) => self.boats.iter().find(|b| b.id == id).map(|b| b.position.y),
            Target::Cart(id) => self.carts.iter().find(|c| c.id == id).map(|c| c.position.y),
            _ => None,
        };
        let passengers: Vec<_> = self
            .entity_passengers(entity)
            .unwrap_or_default()
            .into_iter()
            .filter(|passenger| {
                vehicle_y.is_none()
                    || !matches!(self.native_entity_target(*passenger), Some(Target::Mob(_)))
            })
            .collect();
        // `Entity.setRemoved`: the reason first, so the hooks below see
        // it removed; then the passengers get off and the level is told.
        // Only players and mobs ride, so this kind has no vehicle to leave.
        self.persist.removals.push(t);
        self.retire_vehicle_registration(t);
        if vehicle_y.is_some() {
            self.persist.notified_vehicle_removals.insert(entity.id());
        }
        for passenger in passengers {
            self.entity_stop_riding(passenger);
        }
        if let Some(y) = vehicle_y {
            // Notify actual Mob edges here, including rejected objects.
            // A reentrant physical sweep must not notify them again.
            self.dismount_destroyed_vehicle_mobs(entity.id(), y);
            self.score_destroyed_vehicle_once(entity.id());
        }
        self.native_entity_left(entity.id());
    }
    /// Drops `stack` at the entity's feet, `y_offset` above
    /// (`Entity.spawnAtLocation`), or 0.15 out along a frame or painting's
    /// horizontal facing (`HangingEntity.spawnAtLocation`), moving as a new item does, with the
    /// default pickup delay: the item entity. None for an empty stack or an
    /// unknown item, a stale handle, a player in another level, or an item a
    /// mod kept out.
    pub(super) fn entity_spawn_at_location(
        &mut self,
        entity: EntityRef,
        stack: ItemStack,
        y_offset: f32,
    ) -> Option<EntityRef> {
        if self.entity_ids_exhausted() {
            return None;
        }
        if !self.stack_spawns(&stack) {
            return None;
        }
        let target = self.native_entity_target(entity)?;
        if let Target::Guest(conn) = target
            && self.command_guest(conn)?.dimension != self.dim.id()
        {
            return None;
        }
        let at = self.target_position(target)?;
        let [x, y, z] = match target {
            Target::Frame(id) => {
                let frame = self.item_frames.iter().find(|frame| frame.id == id)?;
                super::frames::hanging_drop_position(at, frame.step())
            }
            Target::Painting(id) => {
                let painting = self.paintings.iter().find(|painting| painting.id == id)?;
                super::frames::hanging_drop_position(at, painting.step())
            }
            _ => at,
        };
        // Found by its id: the hooks the spawn runs may add entities after it.
        let (id, _) = self.spawn_at_location(Vec3::new(x, y, z), f64::from(y_offset), stack)?;
        self.dropped
            .iter()
            .rev()
            .any(|d| d.id == id)
            .then(|| EntityRef::new(entity.epoch(), id))
    }
    /// A mob leaves the level: its effects act first when it was killed.
    fn remove_mob_now(&mut self, id: u32, killed: bool) {
        if !self.mobs.iter().any(|m| m.id == id && !m.removed) {
            return;
        }
        if killed {
            self.mob_removal_effects(id);
        }
        if let Some(m) = self.mobs.iter_mut().find(|m| m.id == id) {
            m.removed = true;
        }
        self.native_entity_left(id);
    }
    /// What a killed mob's effects do on removal (Oozing's slimes, Weaving's cobwebs, Wind
    /// Charged's burst).
    pub(in crate::game) fn mob_removal_effects(&mut self, id: u32) {
        let Some(i) = self.mobs.iter().position(|m| m.id == id) else {
            return;
        };
        if !self.mobs[i].extra.effects.is_empty() {
            let m = &self.mobs[i];
            let names: Vec<&'static str> = m
                .extra
                .effects
                .iter()
                .map(|e| e.id.trim_start_matches("minecraft:"))
                .collect();
            let (bounds, mut random) = (m.bounds(), m.random.clone());
            self.effects_on_death(&names, bounds, false, Some(id), Some(&mut random));
            if let Some(m) = self.mobs.iter_mut().find(|m| m.id == id) {
                m.random = random;
            }
        }
    }
    /// `AbstractMinecartContainer.remove` and `AbstractChestBoat.remove`: a
    /// chest or hopper minecart or a chest boat spills what it holds
    /// (`Containers.dropContents`) for every destroying reason.
    fn spill_vehicle(&mut self, t: Target) {
        let id = match t {
            Target::Cart(id) | Target::Boat(id) => id,
            _ => return,
        };
        // What an open menu edited goes back to the vehicle first.
        self.release_vehicle_container(id);
        let take = |at, items: &mut Vec<_>| {
            if items.iter().all(Option::is_none) {
                None
            } else {
                Some((at, std::mem::take(items)))
            }
        };
        let held = match t {
            Target::Cart(_) => self
                .carts
                .iter()
                .position(|c| c.id == id)
                .and_then(|i| self.carts.update(i, |c| take(c.position, &mut c.items))),
            _ => self
                .boats
                .iter()
                .position(|b| b.id == id)
                .and_then(|i| self.boats.update(i, |b| take(b.position, &mut b.items))),
        };
        let Some((at, items)) = held else {
            return;
        };
        let at = BlockPos {
            x: at.x.floor() as i32,
            y: at.y.floor() as i32,
            z: at.z.floor() as i32,
        };
        self.with_level(|_, level, _| level.drop_lost_contents(at, items));
        self.flush_spill();
    }
    /// Takes out the entities mods removed since the last sweep.
    pub(super) fn native_removals_flush(&mut self) {
        if self.persist.removals.is_empty() {
            return;
        }
        // Keep every deferred vehicle logically removed while callbacks in
        // this sweep can inspect the remaining physical owning slots.
        let pending = std::mem::take(&mut self.persist.removals);
        let mut already_marked = Vec::new();
        for &target in &pending {
            if matches!(target, Target::Boat(_) | Target::Cart(_))
                && !self.persist.destroying_vehicles.insert(target)
            {
                already_marked.push(target);
            }
        }
        for t in pending {
            match t {
                Target::Crystal(id) => self.crystals.retain(|c| c.id != id),
                Target::Dragon(id) => {
                    if self.dragon.as_ref().is_some_and(|d| d.id == id) {
                        self.discard_resident_dragon();
                    }
                }
                Target::Boat(id) | Target::Cart(id) => {
                    let marked = !already_marked.contains(&t);
                    self.spill_vehicle(t);
                    // Actual native removals already notified the edges. A
                    // raw deferred entry still needs its own guarded pass.
                    if marked && !self.persist.notified_vehicle_removals.contains(&id) {
                        self.persist.destroying_vehicles.remove(&t);
                    }
                    self.kill_vehicle_object(t);
                    self.score_destroyed_vehicle_once(id);
                    if marked {
                        self.persist.destroying_vehicles.remove(&t);
                    }
                    self.native_entity_left(id);
                }
                Target::Player | Target::Guest(_) | Target::Mob(_) => {}
                // The remaining kinds `/kill` already removes with no death.
                t => self.kill_target_in_level(t),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    

}
