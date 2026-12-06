use super::*;

/// The hook points. Each does nothing in Horizon.
impl Game<'_> {
    /// `player` tosses the item entity `item` (`ItemTossEvent`, from
    /// `Player.drop`: the drop key, a menu's throw, what no longer fits),
    /// not what scatters when they die. The entity is made but not yet in
    /// the level: the `item_entity_*` methods read and change it (its stack,
    /// pickup delay, target), and what they change stays. Set `canceled` and
    /// it never joins the level; the items are already out of the inventory
    /// and are lost. Server-side.
    pub(in crate::game) fn native_item_toss(
        &mut self,
        player: u128,
        item: ItemEntityRef,
        canceled: &mut bool,
    ) {
        self.fire_item_toss(player, item, canceled);
    }

    /// `Player.drop`'s item entity for `thrown`, at `at` with motion `v`
    /// and `thrower`: made, heard by `item_toss`, then added to the level
    /// (`ServerLevel.addFreshEntity`). Its id, or None when a mod canceled
    /// the toss or kept it out of the level.
    pub(in crate::game) fn toss_item(
        &mut self,
        thrown: ItemStack,
        at: [f64; 3],
        v: [f64; 3],
        thrower: Option<[i32; 4]>,
    ) -> Option<u32> {
        let (id, _) = self.try_push_item_entity(thrown, at, Some(v), 40, None)?;
        if let Some(item) = self.dropped_item_mut(id) {
            item.thrower = thrower;
        }
        if mod_api::__private::listened(mod_api::HookId::ItemToss)
            && let Some(item) = self.native_item_handle(id)
        {
            let player = self.native_acting_id();
            let mut canceled = false;
            self.native_lifecycle.held_joins.push(id);
            self.native_item_toss(player, item, &mut canceled);
            self.native_lifecycle.held_joins.pop();
            if canceled {
                // A canceled toss never enters the world; what was thrown is gone.
                if let Some(at) = self.dropped.iter().rposition(|d| d.id == id) {
                    self.remove_dropped(at);
                }
                self.forget_entity(id);
                // What the listeners spawned waited behind the toss.
                self.native_joins_flush(false, 0);
                return None;
            }
        }
        self.join_item_entity(id, at);
        self.dropped.iter().rev().any(|d| d.id == id).then_some(id)
    }
}

