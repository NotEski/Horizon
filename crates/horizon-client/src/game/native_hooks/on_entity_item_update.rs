#[cfg(test)]
thread_local! { static STACK_CONVERSIONS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) }; }

use super::*;
use crate::game::native_ticks;

/// The hook points. Each does nothing in Horizon.
impl Game<'_> {
    pub(in crate::game) fn item_update_round(&mut self) -> native_ticks::TickRound {
        // EntityTickEvent.Pre for the items about to tick, and the Post after them.
        let mut round = self.native_tick_round();
        let merging = self.remote.is_none();
        // One read says whether any item part listens; with none, no stack is looked at.
        let update_hook =
            merging && mod_api::__private::has_part_hook(mod_api::HookId::OnEntityItemUpdate);
        if (round.listening() || update_hook) && !round.each("minecraft:item") {
            let ticking = self.entity_ticking_area();
            let mut i = 0;
            while let Some(item) = self.dropped.get(i) {
                let (id, x, z) = (
                    item.id,
                    item.position.x.floor() as i32,
                    item.position.z.floor() as i32,
                );
                if !(merging && self.joined_during_entity_pass(id)) && ticking(x, z) {
                    let kind = native_ticks::TickKind::Fixed("minecraft:item");
                    if self.native_tick_pre_batch(&mut round, id, kind)
                        && update_hook
                        && self.item_update_halts(i)
                    {
                        round.halt(id);
                    }
                }
                i += 1;
            }
        }
        round
    }

    /// `IItemExtension.onEntityItemUpdate`: a dropped item entity holding
    /// `stack` is about to tick (`ItemEntity.tick`). Set `canceled` and its
    /// movement and merging are skipped for this tick. Server-side.
    pub(in crate::game) fn native_on_entity_item_update(
        &mut self,
        call: mod_api::__private::OnEntityItemUpdateCall<'_>,
    ) {
        self.fire_on_entity_item_update(call);
    }

    /// Asks the parts of the item entity at `index` of `dropped` whether its tick
    /// ends here. An item no part is attached to is told nothing: its stack is not
    /// converted and no handle is made.
    pub(in crate::game) fn item_update_halts(&mut self, index: usize) -> bool {
        let item = &self.dropped[index];
        if !mod_api::__private::item_listens(mod_api::HookId::OnEntityItemUpdate, &item.stack.item)
        {
            return false;
        }
        let id = item.id;
        #[cfg(test)]
        STACK_CONVERSIONS.with(|count| count.set(count.get() + 1));
        let Ok(stack) = item.stack.try_into_api() else {
            return false;
        };
        let Some(handle) = self.entity(id).and_then(|entity| self.item_entity(entity)) else {
            return false;
        };
        let mut canceled = false;
        self.native_on_entity_item_update(mod_api::__private::OnEntityItemUpdateCall {
            stack: &stack,
            item: handle,
            canceled: &mut canceled,
        });
        canceled
    }
}

