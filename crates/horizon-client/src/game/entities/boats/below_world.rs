//! `Entity.checkBelowWorld` for boats and minecarts: one more than 64 blocks
//! under its level's floor is discarded (`onBelowWorld`) before it moves.
//! `AbstractBoat.tick` reaches it through `Entity.baseTick`, after the fire;
//! `AbstractMinecart.tick` calls it itself, after its hurt and damage wear off.
//! A discard is a destroying removal: the riders get off where they are and a
//! chest boat or container minecart spills its slots
//! (`AbstractChestBoat.remove`, `AbstractMinecartContainer.remove`), but no
//! ENTITY_DIE and no item of the vehicle itself.
use super::super::{minecarts::cart_at, native_ticks::TickRound};
use super::Game;

/// `Entity.checkBelowWorld`: `getY() < level.getMinY() - 64`.
pub(super) fn below_world(y: f64, min_y: i32) -> bool {
    y < f64::from(min_y - 64)
}

impl Game<'_> {
    /// `Entity.checkBelowWorld` for the boat at `i`: true when it fell out of
    /// the world and is gone.
    pub(in crate::game) fn boat_below_world(&mut self, i: usize) -> bool {
        if !below_world(self.boats[i].position.y, self.world.shape.min_y) {
            return false;
        }
        self.eject_boat_mobs(i, true);
        let id = self.boats[i].id;
        self.release_vehicle_container(id);
        self.unpack_loot(super::super::container_loot::LootTarget::Boat(id), None);
        let b = self.boats.remove(i);
        self.drop_vehicle_contents(b.position.components(), &b.items);
        self.boat_removed(&b);
        true
    }

    /// The minecart `id` at or after `slot`, unless `AbstractMinecart.tick`'s
    /// `checkBelowWorld` discards it: then its tick is over and the round's
    /// post hook runs for it.
    pub(in crate::game) fn cart_in_world(
        &mut self,
        id: u32,
        slot: usize,
        round: &TickRound,
        kind: &str,
    ) -> Option<usize> {
        let i = cart_at(&self.carts, id, slot)?;
        if !below_world(self.carts[i].position.y, self.world.shape.min_y) {
            return Some(i);
        }
        self.eject_cart_mobs(i);
        self.release_vehicle_container(id);
        self.unpack_loot(super::super::container_loot::LootTarget::Cart(id), None);
        let c = self.carts.remove(i);
        self.drop_vehicle_contents(c.position.components(), &c.items);
        self.native_tick_post_one(round, id, kind);
        None
    }
}

#[cfg(test)]
mod tests {
    use super::below_world;

    /// The line is 64 under the floor and the vehicle must be below it:
    /// -128 in the overworld (floor -64), -64 in the Nether and the End.
    #[test]
    fn a_vehicle_falls_out_of_the_world_64_blocks_under_the_floor() {
        assert!(!below_world(-128.0, -64));
        assert!(below_world(-128.001, -64));
        assert!(!below_world(-100.0, -64));
        assert!(!below_world(-64.0, 0));
        assert!(below_world(-64.5, 0));
    }

}
