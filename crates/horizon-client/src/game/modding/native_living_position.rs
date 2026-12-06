//! `LivingRef` line of sight, random teleport and the box of a pose (arismoko/horizon#944):
//! the engine's own clip and `randomTeleport` paths, for players and mobs
//! alike.
use super::{Game, commands::Target};
use horizon_core::geometry::Vec3;
use mod_api::{EntityRef, LivingRef, Pose};

impl Game<'_> {
    /// `LivingEntity.hasLineOfSight(Entity)`: whether nothing that collides
    /// (`ClipContext.Block.COLLIDER`, fluids ignored) lies between the
    /// living entity's eyes and `target`'s eye height, within 128 blocks.
    /// False for a target in another level. None for a stale or unavailable
    /// living entity or target, one outside the level in place, or on a
    /// client.
    pub(super) fn living_has_line_of_sight(
        &self,
        living: LivingRef,
        target: EntityRef,
    ) -> Option<bool> {
        let viewer = self.native_living_target(living)?;
        let seen = self.native_entity_target(target)?;
        if self.target_level(viewer) != self.dim {
            return None;
        }
        if self.target_level(seen) != self.dim {
            return Some(false);
        }
        let feet = self.entity_position(living.entity())?;
        let from = self.entity_eye_position(living.entity())?;
        let to = self.entity_eye_position(target)?;
        let w = self.mob_world_base(&[]);
        Some(w.line_of_sight_for(
            Some(feet[1]),
            Vec3::new(from[0], from[1], from[2]),
            Vec3::new(to[0], to[1], to[2]),
        ))
    }

    /// `LivingEntity.getDimensions(Pose)`: the box the living entity has in
    /// `pose` — its width, height and eye height, `minecraft:scale`
    /// included, the fixed 0.2 box of a sleeping pose included. The species'
    /// own state still answers where its `getDefaultDimensions` reads it: a
    /// digging sniffer or an emerging warden is low in every pose. None for
    /// a stale or unavailable handle.
    pub(super) fn living_dimensions_for_pose(
        &self,
        living: LivingRef,
        pose: Pose,
    ) -> Option<[f64; 3]> {
        let target = self.native_living_read_target(living)?;
        // LivingEntity.getDimensions is final: sleeping wins over every
        // species' default dimensions, but never makes a stale handle valid.
        if pose == Pose::Sleeping {
            return Some([f64::from(0.2_f32); 3]);
        }
        match target {
            t @ (Target::Player | Target::Guest(_)) => {
                // `Avatar.getDefaultDimensions(pose).scale(getScale())`.
                let scale = self.native_target_attribute(
                    t,
                    "minecraft:scale",
                    horizon_world::attribute_map::ValueKind::Computed,
                )? as f32;
                let d = crate::pose::Dimensions::avatar(pose, scale);
                Some([
                    f64::from(d.width),
                    f64::from(d.height),
                    f64::from(d.eye_height),
                ])
            }
            Target::Mob(id) => {
                let (w, h, e) = self
                    .mobs
                    .iter()
                    .find(|m| m.id == id && !m.removed)?
                    .dims_in_pose(pose);
                Some([w, h, e])
            }
            // ArmorStand.getDefaultDimensions ignores the pose: a marker's
            // box is empty, a small stand's BABY_DIMENSIONS, else the type's.
            Target::Stand(id) => {
                let a = self.armor_stands.iter().find(|a| a.id == id)?;
                let dims = if a.marker {
                    (0.0, 0.0, 0.0)
                } else {
                    a.probe_dimensions()
                };
                let scale = self.native_target_attribute(
                    target,
                    "minecraft:scale",
                    horizon_world::attribute_map::ValueKind::Computed,
                )? as f32;
                Some([dims.0, dims.1, dims.2].map(|v| f64::from(v as f32 * scale)))
            }
            Target::Dragon(id) => {
                self.dragon.as_ref().filter(|d| d.id == id)?;
                // EntityTypes.ENDER_DRAGON: scalable(16, 8), default eye
                // height 8 * 0.85. Dragons are not in the ordinary mob table.
                let scale = self.native_target_attribute(
                    target,
                    "minecraft:scale",
                    horizon_world::attribute_map::ValueKind::Computed,
                )? as f32;
                Some([16.0_f32, 8.0, 6.8].map(|v| f64::from(v * scale)))
            }
            _ => None,
        }
    }

    /// `LivingEntity.randomTeleport(x, y, z, true, avoid)`: the point `at`
    /// is clamped into the world border and drops to the first block in
    /// `minecraft:entities_can_teleport_to` below it, losing a block of height
    /// per step down. The entity lands there, keeping its motion, unless that
    /// ground or a block in its box at the landing is in the `avoid` block
    /// tag, the box collides or holds a liquid, or the species refuses the
    /// spot (an enderman never lands on ground holding water). A landing
    /// stops a mob's navigation and broadcasts entity event 46 (the portal
    /// particles). Nothing else is played: a chorus fruit's sound and an
    /// enderman's own teleport effects belong to their callers.
    ///
    /// True when the entity moved. False when no spot was found, for a
    /// non-finite point, a fake player, a player in another level, an armor
    /// stand or the dragon, a stale handle, or on a client.
    pub(super) fn living_random_teleport(
        &mut self,
        living: LivingRef,
        at: [f64; 3],
        avoid: Option<&str>,
    ) -> bool {
        if !at.iter().all(|v| v.is_finite()) {
            return false;
        }
        let at = Vec3::new(at[0], at[1], at[2]);
        match self.native_living_target(living) {
            Some(target @ (Target::Player | Target::Guest(_))) => {
                if self.target_level(target) != self.dim {
                    return false;
                }
                self.native_player_sleep_write(target, |game| {
                    game.player.is_some() && game.random_teleport(at, avoid)
                })
            }
            Some(Target::Mob(id)) => {
                if !self.mobs.iter().any(|m| m.id == id && !m.removed) {
                    return false;
                }
                let mut mobs = self.mobs.lift();
                #[cfg(test)]
                super::entity::taken_pass_tests::after_take(self);
                let w = self.mob_world_base(&[]);
                let mut events = Vec::new();
                let mut teleported = None;
                let moved = mobs.iter_mut().find(|m| m.id == id).is_some_and(|m| {
                    let from = m.position;
                    let moved = horizon_client::mobs::living::random_teleport(
                        m,
                        &w,
                        at,
                        avoid,
                        &mut events,
                    );
                    teleported = moved.then_some((from, m.position));
                    moved
                });
                self.mobs
                    .restore(mobs, horizon_client::join_seq::RestoreOrder::SurvivorsFirst);
                let _ = self.handle_mob_events(events);
                // `teleportTo` is one position update, told at once.
                if let Some((from, to)) = teleported {
                    let (from, to) = ([from.x, from.y, from.z], [to.x, to.y, to.z]);
                    self.entity_section_moved(id, Some(from), to);
                }
                moved
            }
            _ => false,
        }
    }
}

#[cfg(test)]
pub(in crate::game) mod tests {
    
    
    
    

}
