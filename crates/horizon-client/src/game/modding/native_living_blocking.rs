//! `LivingEntity.isBlocking` for native mods through a `LivingRef`: a player or a mob holding up
//! an item that blocks attacks, past the item's block delay.
use super::{Game, commands::Target, shield::block_delay_passed};
use horizon_client::mobs::spear_use;
use mod_api::LivingRef;

impl Game<'_> {
    /// `LivingEntity.isBlocking` (`getItemBlockingWith` is not null): the entity uses an item
    /// that blocks attacks, from either hand, and has used it for the component's block delay.
    /// False while it uses nothing or another item. None for armor stands, the dragon and a
    /// stale handle.
    pub(super) fn living_is_blocking(&self, living: LivingRef) -> Option<bool> {
        // How long the item in use has been used: a player's and a guest's use counts up from 0,
        // a mob's counter from 1.
        let ticks = match self.native_living_read_target(living)? {
            Target::Player => self.using.map(|(_, ticks)| ticks),
            Target::Guest(conn) => self.lan.as_ref()?.play.get(&conn)?.using().map(|(_, t)| t),
            Target::Mob(id) => {
                let mob = self.mobs.iter().find(|m| m.id == id)?;
                spear_use::is_using_item(mob).then(|| mob.extra.using_item.unsigned_abs() - 1)
            }
            _ => return None,
        };
        let blocking = ticks.is_some_and(|ticks| {
            self.living_used_item_hand(living)
                .and_then(|hand| self.living_hand_item(living, hand))
                .is_some_and(|stack| {
                    self.blocks_attacks(&stack)
                        .is_some_and(|component| block_delay_passed(&component, ticks))
                })
        });
        Some(blocking)
    }
}

#[cfg(test)]
mod tests {
    
    
    
    
    

}
