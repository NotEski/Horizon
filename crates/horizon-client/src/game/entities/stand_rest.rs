//! `StandRestKey`: what a resting armor stand's tick reads, and the test that a stand skipped
//! while it rests ticks like the full tick (see `armor_stands.rs`, `tick_armor_stands`).
use super::Game;
use horizon_core::geometry::Vec3;

impl Game<'_> {
    /// The key of stand `i`'s physics and environment phases, or None when they could do anything
    /// a key does not cover: a mod listening to entity moves, a cart or an obstacle entity about, a dynamic
    /// block shape in the world, worn equipment (a compass reads the world), a rider, a box of
    /// more than eight block sections, a burning stand (what `environment_tick_inner` asks the
    /// damage hooks and the saved invulnerability state about is not in the key).
    pub(super) fn stand_rest_key(
        &self,
        i: usize,
        obstacle_free: bool,
    ) -> Option<horizon_client::entities::StandRestKey> {
        let a = &self.armor_stands[i];
        if !obstacle_free
            || mod_api::__private::listened(mod_api::HookId::EntityMove)
            || !self.carts.is_empty()
            || !self.world.moving_pistons.is_empty()
            || !self.world.shulkers.is_empty()
            || a.vehicle.is_some()
            || a.fire_ticks > 0
            || (0..horizon_items::equipment::SLOT_NAMES.len()).any(|s| a.equipment[s].is_some())
        {
            return None;
        }
        // A turtle egg under the stand rolls the level's random every tick.
        let (cells, n) = a.on_pos_candidates();
        let registry = self.pack.assets.registry;
        if cells[..n].iter().any(|c| {
            registry
                .state(self.world.block(c.x, c.y, c.z))
                .is_some_and(|s| s.name == "minecraft:turtle_egg")
        }) {
            return None;
        }
        let b = a.bounds();
        let (lo, hi) = (b.min_position(), b.max_position());
        let blocks = self.world.region_stamp(
            [
                lo.x.floor() as i32 - 2,
                lo.y.floor() as i32 - 2,
                lo.z.floor() as i32 - 2,
            ],
            [
                hi.x.floor() as i32 + 2,
                hi.y.floor() as i32 + 2,
                hi.z.floor() as i32 + 2,
            ],
        )?;
        let bits = |v: Vec3| [v.x.to_bits(), v.y.to_bits(), v.z.to_bits()];
        Some(horizon_client::entities::StandRestKey {
            position: bits(a.position),
            velocity: bits(a.velocity),
            on_ground: a.on_ground,
            fire_ticks: a.fire_ticks,
            health: a.health.to_bits(),
            fall_distance: a.enchantment_fall_distance.to_bits(),
            support: a.support,
            flags: [
                a.marker,
                a.no_gravity,
                a.invisible,
                a.small,
                false,
                a.no_physics.is_some(),
                a.no_physics.unwrap_or(false),
            ],
            blocks,
            border: self.border.geometry().bounds(0.0).map(f64::to_bits),
        })
    }
}

impl Game<'_> {
    /// Every stand forgets its key: a reload (datapacks or resource packs) can change the tags
    /// and block data the phases read, which the key does not cover.
    pub(in crate::game) fn forget_stand_rests(&mut self) {
        for s in &mut self.armor_stands {
            s.rest = None;
        }
        // The levels not in place hold stands too; their tags change with the reload as well.
        self.levels.forget_stand_rests();
        // The kept network entries read reloaded data too (names, equipment attributes, defaults).
        self.stand_states.clear();
    }
}

