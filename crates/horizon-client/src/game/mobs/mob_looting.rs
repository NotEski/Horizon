//! `Mob.aiStep`'s looting loop runs in `horizon_gameplay::mob_looting` on the game's
//! `MobLevel`; the pickup trigger and the equipment numbers piglins share stay here, and
//! the loop reaches the replace check and the attribute numbers through [`LootingLevel`].
use super::Game;
use horizon_client::{
    entities::ItemEntity,
    items::ItemStack,
    mobs::{
        Mob,
        equip::{Facts, Slot},
    },
};
use horizon_gameplay::mob_looting::LootingLevel;

impl Game<'_> {
    /// `Mob.aiStep`'s looting block, once per mob per tick.
    pub(super) fn tick_mob_looting(&mut self) {
        horizon_gameplay::mob_looting::tick_mob_looting(self);
    }

    /// `Mob.equipItemIfPossible`: what `slot` would take of `stack`, and how
    /// many items that takes. `None` when the mob has no use for it.
    pub(super) fn equip_item_if_possible(&mut self, index: usize, stack: &ItemStack) -> Option<u32> {
        horizon_gameplay::mob_looting::equip_item_if_possible(self, index, stack)
    }

    /// `Mob.canReplaceCurrentItem` for what `m` wears or holds in `slot`.
    fn can_replace(&self, index: usize, stack: &ItemStack, slot: Slot) -> bool {
        horizon_gameplay::mob_looting::can_replace(self, self.items(), index, stack, slot)
    }

    /// The numbers `Mob.compareArmor` and `compareWeapons` read off `stack`
    /// in `slot` for the mob `m`.
    pub(super) fn stack_facts(&self, m: &Mob, stack: &ItemStack, slot: Slot) -> Facts {
        horizon_gameplay::mob_looting::stack_facts(self, world_stations!(self), m, stack, slot)
    }

    /// `Mob.getApproximateAttributeWith` for `stack` in `slot`: each
    /// attribute starts from the mob's own value. (armour, toughness, damage)
    fn attributes(&self, m: &Mob, stack: &ItemStack, slot: Slot) -> (f64, f64, f64) {
        horizon_gameplay::mob_looting::attributes(self.items(), m, stack, slot)
    }

    /// `LivingEntity.onItemPickup`: the advancement of whoever threw the item,
    /// whichever mob took it.
    pub(super) fn mob_item_pickup_trigger(&mut self, index: usize, e: &ItemEntity) {
        let Some(owner) = e.thrower else {
            return;
        };
        let stack = e.stack.clone();
        let target = self.mob_entity(&self.mobs[index]);
        self.for_each_player(|g| {
            if g.acting_uuid() == owner {
                g.trigger_item_entity("minecraft:thrown_item_picked_up_by_entity", &stack, &target);
            }
        });
    }
}

impl LootingLevel for Game<'_> {
    fn can_replace(&self, index: usize, stack: &ItemStack, slot: Slot) -> bool {
        Game::can_replace(self, index, stack, slot)
    }
    fn attributes(&self, m: &Mob, stack: &ItemStack, slot: Slot) -> (f64, f64, f64) {
        Game::attributes(self, m, stack, slot)
    }
}

#[cfg(test)]
mod tests {
    
    


}
