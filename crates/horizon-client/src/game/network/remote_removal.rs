//! Removing entities a server dropped (`RemoveEntities`), out of remote.rs,
//! which may not grow.
use super::Game;

impl Game<'_> {
    pub(super) fn remove_entity(&mut self, id: i32) {
        self.remove_entities(&[id]);
    }

    /// `ClientboundRemoveEntitiesPacket`: a packet's ids go together, the big
    /// entity lists filtered once (#13007), each id's own cleanup in order.
    pub(super) fn remove_entities(&mut self, ids: &[i32]) {
        let removed: horizon_client::fast_hash::FxHashSet<u32> =
            ids.iter().map(|&id| id as u32).collect();
        let mut vehicles = horizon_client::fast_hash::FxHashSet::default();
        let mut include = |id| {
            if removed.contains(&id) {
                vehicles.insert(id);
            }
        };
        if let Some(r) = &self.remote {
            for &id in r.passenger_vehicles.values() {
                include(id);
            }
        }
        // Shared/server riding paths can also set these links without a
        // SetPassengers entry. Preserve their cleanup, scanning once per packet.
        for m in &self.mobs {
            if let Some(id) = m.extra.mount {
                include(id);
            }
            if m.extra.rider.is_some() {
                include(m.id);
            }
        }
        for id in self
            .text_displays
            .values()
            .filter_map(|d| d.vehicle)
            .chain(self.armor_stands.iter().filter_map(|a| a.vehicle))
            .chain(self.interactions.values().filter_map(|i| i.vehicle))
            .chain(
                self.boats
                    .iter()
                    .filter(|b| b.paddle_controller)
                    .map(|b| b.id),
            )
            .chain(self.riding)
        {
            include(id);
        }
        // Snapshot before removing passenger keys: a removed passenger can
        // precede its vehicle, whose other seat state still needs clearing.
        for &id in ids {
            self.detach_remote_tracking_entity(id);
            self.audio.remove_sound_entity(id as u32);
            // Entity.setRemoved detaches every passenger, even when no empty
            // SetPassengers packet preceded the vehicle's removal. Otherwise
            // mobs and other players keep their passenger pose after it is gone.
            if vehicles.contains(&(id as u32)) {
                self.remote_set_passengers(id, &[]);
            }
            // Before the crystals go: the dragon's beam index follows them.
            self.remove_remote_dragon(id);
            self.crystals.retain(|c| c.id != id as u32);
            self.remove_remote_object(id as u32);
            self.remove_remote_small_projectiles(id as u32);
            self.persist.uuids.remove(&(id as u32));
            if let Some(r) = self.remote.as_mut() {
                r.glowing.remove(&id);
                r.entities.remove(&id);
                r.passenger_vehicles.remove(&(id as u32));
                r.lerps.remove(&id);
                r.cart_lerps.remove(&id);
                r.stepped.remove(&id);
                r.head_lerps.remove(&id);
                r.pending_items.remove(&id);
            }
        }
        let keep = |id: u32| {
            if ids.len() > 1 {
                !removed.contains(&id)
            } else {
                ids.first().is_none_or(|&removed| id != removed as u32)
            }
        };
        self.mobs.retain(|m| keep(m.id));
        self.orbs.retain(|o| keep(o.id));
        self.dropped.retain(|d| keep(d.id));
        self.falling.retain(|f| keep(f.id));
        self.tnts.retain(|t| keep(t.id));
        let mut camera_removed = false;
        if let Some(r) = self.remote.as_mut() {
            r.passenger_vehicles.retain(|_, v| keep(*v));
            if r.camera.is_some_and(|id| removed.contains(&(id as u32))) {
                r.camera = None;
                camera_removed = true;
            }
        }
        if camera_removed {
            // Minecraft.setCameraEntity returns to the local player when the
            // spectated entity leaves, including clearing its post chain.
            self.check_entity_post_effect(true);
        }
    }
}

#[cfg(test)]
mod tests {

}
