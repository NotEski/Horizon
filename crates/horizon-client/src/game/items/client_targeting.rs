//! Opt-in client targeting. Vanilla reach attributes and server attack validation stay intact.
use super::{Game, Hit, commands::Target};
use mod_api::{ClientTargeting, CrosshairTarget, EntityRef};

fn target_point(eye: [f64; 3], bounds: [[f64; 3]; 2], reach: f64) -> Option<([f64; 3], f64)> {
    if !reach.is_finite()
        || reach < 0.0
        || (0..3).any(|i| {
            !eye[i].is_finite()
                || !bounds[0][i].is_finite()
                || !bounds[1][i].is_finite()
                || bounds[0][i] > bounds[1][i]
        })
    {
        return None;
    }
    let point = std::array::from_fn(|i| eye[i].clamp(bounds[0][i], bounds[1][i]));
    let distance = (0..3)
        .map(|i| (point[i] - eye[i]).powi(2))
        .sum::<f64>()
        .sqrt();
    (distance <= reach).then_some((point, distance))
}

impl Game<'_> {
    /// The same traversal without `filterHitResult`: the block hit that
    /// bounds the entity ray in `GameRenderer.pick`, out to the larger
    /// interaction range — a wall between the two still hides the entity.
    pub(super) fn pick_unfiltered(&self) -> Option<Hit> {
        if let Some(hit) = self.forced_hit {
            return Some(hit);
        }
        let (origin, dir) = self.aim()?;
        self.clip_ray(origin, dir, self.block_reach.max(self.entity_reach))
    }

    pub(super) fn targeting(&self) -> ClientTargeting {
        let mut options = self.client_targeting.get();
        options.entity = options.entity.filter(|e| self.entity(e.id()) == Some(*e));
        options
    }
    pub(super) fn set_targeting(&self, targeting: ClientTargeting) -> bool {
        if !self.native_window()
            || self.title.is_some()
            || self.player.is_none()
            || self.native_lifecycle.epoch().is_none()
            || !self.remote.as_ref().is_some_and(|r| r.logged_in)
            || targeting.entity.is_some_and(|e| {
                self.entity(e.id()) != Some(e)
                    || self
                        .remote
                        .as_ref()
                        .is_some_and(|r| r.entity_id as u32 == e.id())
            })
        {
            return false;
        }
        if targeting.pick_liquids != self.client_targeting.get().pick_liquids {
            self.tick_hit.set(None);
        }
        self.client_targeting.set(targeting);
        true
    }
    pub(super) fn clip_targeting_ray(
        &self,
        origin: [f64; 3],
        dir: [f64; 3],
        reach: f64,
    ) -> Option<Hit> {
        if !self.native_window() || !self.targeting().pick_liquids {
            return self.clip_ray(origin, dir, reach);
        }
        use horizon_core::geometry::Vec3;
        use horizon_world::world_ray::{RayBlockMode, RayFluidMode, clip_world};
        // Boat placement already supplies the block outlines and real fluid shapes.
        let mut rays = super::boats::OutlineFluidRay(self);
        let start = Vec3::new(origin[0], origin[1], origin[2]);
        let end = Vec3::new(
            origin[0] + dir[0] * reach,
            origin[1] + dir[1] * reach,
            origin[2] + dir[2] * reach,
        );
        let result = clip_world(
            &mut rays,
            start,
            end,
            RayBlockMode::Outline,
            RayFluidMode::Any,
            4096,
        )
        .ok()?;
        if result.miss {
            return None;
        }
        let hit = result.hit;
        Some(Hit {
            pos: [hit.block.x, hit.block.y, hit.block.z],
            face: hit.direction.normal(),
            point: [hit.location.x, hit.location.y, hit.location.z],
            inside: hit.inside,
        })
    }
    pub(super) fn targeting_entity_hit(&self, entity: EntityRef) -> Option<([f64; 3], f64)> {
        let remote = self.remote.as_ref().filter(|r| r.logged_in)?;
        if !self.native_window() || remote.entity_id as u32 == entity.id() {
            return None;
        }
        let target = self.native_client_entity_target(entity)?;
        let attackable = match target {
            Target::Mob(_)
            | Target::Stand(_)
            | Target::Frame(_)
            | Target::Painting(_)
            | Target::Boat(_)
            | Target::Cart(_)
            | Target::Crystal(_)
            | Target::Tnt(_)
            | Target::DragonPart(_)
            | Target::Cushion(_) => true,
            Target::Other(id) => self.interactions.contains_key(&(id as i32)),
            Target::Projectile(id) => self.creatures.projectiles.iter().any(|p| {
                p.id == id
                    && (super::deflect::redirectable(p)
                        || matches!(
                            p.kind,
                            horizon_client::projectiles::ProjectileKind::ShulkerBullet { .. }
                        ))
            }),
            _ => false,
        };
        if !attackable {
            return None;
        }
        let bounds = self.entity_bounding_box(entity).or_else(|| {
            self.tracked_special_box(entity.id() as i32).map(|b| {
                let (a, b) = (b.min_position(), b.max_position());
                [[a.x, a.y, a.z], [b.x, b.y, b.z]]
            })
        })?;
        let eye = self.eye_position()?;
        let (point, distance) = target_point(eye, bounds, self.entity_reach)?;
        if !self.held_range_allows(distance) {
            return None;
        }
        if distance > 0.0 && !self.targeting().hit_through_walls {
            let dir = std::array::from_fn(|i| (point[i] - eye[i]) / distance);
            if self.clip_ray(eye, dir, distance).is_some() {
                return None;
            }
        }
        Some((point, distance))
    }
    /// The optional batch is resolved once for this click, then each hit uses vanilla's send path.
    pub(super) fn mod_attack_targets(&mut self) -> bool {
        let overridden = self.targeting().entity.is_some();
        if !overridden && !mod_api::__private::listened(mod_api::HookId::ClientAttackTarget) {
            return false;
        }
        let selected = match self.crosshair_target() {
            Some(CrosshairTarget::Entity { entity, .. }) => Some(entity),
            _ => None,
        };
        let mut targets: Vec<_> = selected.into_iter().collect();
        let mut canceled = false;
        self.native_client_attack_target(&mut targets, &mut canceled);
        if canceled {
            return true;
        }
        let mut seen = std::collections::HashSet::new();
        for &entity in &targets {
            if !seen.insert(entity) {
                continue;
            }
            if let Some((_, distance)) = self.targeting_entity_hit(entity) {
                self.remote_attack_entity(entity.id() as i32, distance);
            }
        }
        overridden || selected.is_some() || !targets.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn target_range_uses_nearest_box_point_and_rejects_invalid_geometry() {
        let bounds = [[2.0, -1.0, -1.0], [4.0, 1.0, 1.0]];
        assert_eq!(
            target_point([0.0; 3], bounds, 2.0),
            Some(([2.0, 0.0, 0.0], 2.0))
        );
        assert_eq!(target_point([0.0; 3], bounds, 1.999), None);
        assert_eq!(
            target_point([3.0, 0.0, 0.0], bounds, 0.0),
            Some(([3.0, 0.0, 0.0], 0.0))
        );
        for reach in [-1.0, f64::NAN, f64::INFINITY] {
            assert_eq!(target_point([0.0; 3], bounds, reach), None);
        }
        assert_eq!(target_point([f64::NAN; 3], bounds, 3.0), None);
        assert_eq!(target_point([0.0; 3], [bounds[1], bounds[0]], 3.0), None);
    }


}
