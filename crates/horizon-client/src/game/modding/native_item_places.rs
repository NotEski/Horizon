//! The game's item places for native mods (`mod_api::ItemPlace`, arismoko/horizon#41 §7): a
//! player's slots, hands and cursor, entities' slots, item entities and the guest storage a
//! menu slot shows (ender chest, crafting grid, a mod's chest menu). Mods read and write
//! them through `ItemPlace`'s `stack`, `insert` and `extract`, which come here for these places; a block entity's slots,
//! a stack inside an item and a mod's own places go through their handlers.
use super::Game;
use super::transactions::After;
use horizon_client::{first_person::Hand, items::ItemStack};
use mod_api::__private::game::*;
use mod_api::{EquipmentSlot, ItemPlace, LivingRef, Transaction};

impl Game<'_> {
    /// The player a place belongs to, if a player's: a cursor's only while its menu is open.
    fn place_player(&self, place: &ItemPlace) -> Option<u128> {
        match place {
            ItemPlace::PlayerSlot { player, .. } | ItemPlace::PlayerHand { player, .. } => {
                Some(*player)
            }
            ItemPlace::PlayerCursor { menu } => self
                .menu_carried(*menu)
                .map(|_| menu.fields().player.uuid()),
            _ => None,
        }
    }
    /// The inventory of entity `id` in the level in place, if it has one: a chest or hopper
    /// minecart's (the open menu's copy while one shows it, as `cart_slots`), a chest boat's, or
    /// a chested donkey's, mule's or llama's (`AbstractHorse.inventory`, `getInventoryColumns`
    /// rows of three). With where it stands, for what a split throws.
    pub(super) fn edit_entity_slots<R>(
        &mut self,
        id: u32,
        edit: impl FnOnce(&mut [Option<ItemStack>], [f64; 3]) -> R,
    ) -> Option<R> {
        let key = (i32::MAX - 15, super::minecarts::CART_KEY_Y, id as i32);
        let at = |p: &horizon_core::geometry::Vec3| [p.x, p.y, p.z];
        let container = |c: &super::minecarts::Minecart| c.id == id && c.kind.slots() > 0;
        let position = if let Some(c) = self.carts.iter().find(|c| container(c)) {
            at(&c.position)
        } else if let Some(b) = self.boats.iter().find(|b| b.id == id && b.chest) {
            at(&b.position)
        } else {
            let m = self
                .mobs
                .iter_mut()
                .find(|m| m.id == id && m.extra.chested)?;
            let size = super::mount_menu::mount_columns(m) * 3;
            if m.extra.items.len() < size {
                if let Some(level) = self.transactions.last_mut() {
                    level.keep_mob_length(id, m.extra.items.len());
                }
                m.extra.items.resize(size, None);
            }
            return Some(edit(&mut m.extra.items[..size], at(&m.position)));
        };
        if self.carts.iter().any(container) {
            return self.edit_cart_slots(id, |slots| edit(slots, position));
        }
        if let Some(super::BlockEntity::Chest(open)) = self.world.block_entities.get_mut(&key) {
            return Some(edit(open, position));
        }
        let i = self.boats.iter().position(|b| b.id == id)?;
        Some(self.boats.update(i, |b| edit(&mut b.items, position)))
    }
    /// Whether this game simulates a world: a client's copy has no places to write.
    fn places_simulated(&self) -> bool {
        self.is_logical_server()
    }
    /// The slot of the player in place that `place` names.
    fn player_place(&mut self, place: &ItemPlace) -> Option<&mut Option<ItemStack>> {
        match place {
            ItemPlace::PlayerSlot { slot, .. } => self.native_carried_slot(*slot),
            ItemPlace::PlayerHand {
                hand: Hand::Main, ..
            } => self.inventory.get_mut(self.selected),
            ItemPlace::PlayerHand {
                hand: Hand::Off, ..
            } => Some(&mut self.offhand),
            ItemPlace::PlayerCursor { .. } => Some(&mut self.carried),
            _ => None,
        }
    }
    /// All player place mutations use the command/host slot writer (and its journal).
    fn write_player_place(&mut self, place: &ItemPlace, stack: Option<ItemStack>) {
        use super::commands::items::Slot;
        let slot = match place {
            ItemPlace::PlayerSlot {
                slot: slot @ 0..=35,
                ..
            } => Slot::Inv(*slot as usize),
            ItemPlace::PlayerSlot {
                slot: slot @ 100..=103,
                ..
            } => Slot::Armor(103 - *slot as usize),
            ItemPlace::PlayerSlot { slot: -106, .. } => Slot::Offhand,
            ItemPlace::PlayerHand {
                hand: Hand::Main, ..
            } => Slot::Inv(self.selected),
            ItemPlace::PlayerHand {
                hand: Hand::Off, ..
            } => Slot::Offhand,
            ItemPlace::PlayerCursor { .. } => {
                self.carried = stack;
                return;
            }
            _ => return,
        };
        self.slot_set(&slot, stack);
    }
    /// How many slots the inventory of entity `entity` in the level in place has, as
    /// `entity_slots` reaches them: none for an entity without one, and on a client.
    pub(super) fn entity_container_size(&self, entity: u32) -> Option<usize> {
        self.entity_automation_size(entity).or_else(|| {
            let m = self
                .mobs
                .iter()
                .find(|m| m.id == entity && m.extra.chested)?;
            Some(super::mount_menu::mount_columns(m) * 3)
        })
    }
    /// How many slots the container entity `entity` of the level in place shows automation
    /// (`EntitySelector.CONTAINER_ENTITY_SELECTOR`: chest and hopper minecarts, chest boats; a
    /// chested mount is not one): none for any other entity, and on a client.
    pub(super) fn entity_automation_size(&self, entity: u32) -> Option<usize> {
        if self.remote.is_some() {
            return None;
        }
        if let Some(c) = self.carts.iter().find(|c| c.id == entity) {
            let container = c.kind.slots() > 0;
            return container.then_some(c.items.len());
        }
        let b = self.boats.iter().find(|b| b.id == entity)?;
        b.chest.then_some(b.items.len())
    }
    /// How many equipment slots living entity `entity`'s [`ENTITY_ITEMS`](mod_api::ENTITY_ITEMS)
    /// answers (arismoko/horizon#932, NeoForge's `LivingEntityEquipmentWrapper`): a mob's or an armor stand's
    /// seven (main hand, off hand, feet, legs, chest, head and body, by `EquipmentSlot`'s
    /// ordinal; the saddle is not automation's to move), none for any other entity, and on a
    /// client.
    pub(super) fn entity_equipment_size(&self, entity: u32) -> Option<usize> {
        // The handler must not exist on a client: the same gate every read
        // and write of a slot answers (`equipment_stack`).
        if !self.places_simulated() {
            return None;
        }
        (self.mobs.iter().any(|m| m.id == entity && !m.removed)
            || self.armor_stands.iter().any(|a| a.id == entity))
        .then_some(7)
    }
    /// `EntityType.is(TagKey)`: whether `entity_type` (`minecraft:player`) is in the entity
    /// type tag `tag` (`minecraft:cannot_be_pushed_onto_boats`).
    pub(super) fn entity_type_in_tag(&self, entity_type: &str, tag: &str) -> bool {
        let tag = horizon_client::command::args::normalize(tag);
        self.res.mob_data().entity_has(&tag, entity_type)
    }
    /// The stack at a player's or an item entity's place; none for an empty one, a player who
    /// isn't here or is dead, an item entity not in the level in place, any other place
    /// (`ItemPlace::stack` reads those), and on a client.
    pub(super) fn game_stack(&mut self, place: &ItemPlace) -> Option<ItemStack> {
        if let ItemPlace::Scratch(id) | ItemPlace::ScratchSlots(id) = place {
            return self.scratch_held(*id);
        }
        if self.block_entity_tick_items.is_some() {
            return self.scoped_game_stack(place);
        }
        self.unscoped_game_stack(place)
    }
    /// `ItemAccess.insert` at a player's place, an item entity's or an entity's slot: up to
    /// `stack.count` of `stack`, into the place where it's empty or holds the same item and
    /// components, up to the item's stack size. The rest goes where vanilla puts an item split
    /// off it: a player's into their inventory, else dropped as `Player.drop(stack, false)` at
    /// the root commit (a creative player's hand takes anything, and gives them one if they have
    /// none, as `ItemUtils.createFilledResult`); an item entity's dropped beside it at the root
    /// commit; an entity slot's into the entity's other slots (`forHandlerIndex`). How much
    /// went: 0 where `game_stack` reads nothing for want of the place. In transaction
    /// `tx`, which keeps each place as it was. The player's screen follows with the tick's sync.
    pub(super) fn game_insert(
        &mut self,
        place: &ItemPlace,
        resource: &ItemStack,
        amount: u32,
        tx: &Transaction,
    ) -> u32 {
        let stack = ItemStack {
            count: amount,
            ..resource.clone()
        };
        if !self.transaction_holds(tx) {
            return 0;
        }
        if !self.places_simulated() || stack.count == 0 {
            return 0;
        }
        // A write to a backed mod menu's storage (arismoko/horizon#3385) is noticed; none is backed in vanilla.
        self.notice_menu_place_write(place);
        if let ItemPlace::Scratch(id) | ItemPlace::ScratchSlots(id) = place {
            return self.scratch_insert(*id, &stack);
        }
        let max = self.containers().max_stack(&stack);
        // Puts what of `rest` fits into `slot`.
        let fill = |slot: &mut Option<ItemStack>, rest: &mut ItemStack| {
            let held = slot.as_ref().map_or(0, |held| held.count);
            let room = match slot {
                Some(h) if held > 0 && !h.same_item_same_components(rest) => 0,
                _ => max.saturating_sub(held),
            };
            let put = room.min(rest.count);
            if put > 0 {
                *slot = Some(ItemStack {
                    count: held + put,
                    ..rest.clone()
                });
                rest.count -= put;
            }
        };
        let mut rest = stack.clone();
        if let ItemPlace::MenuSlot { menu, slot } = place {
            // The slot alone: what doesn't fit stays out.
            if self.native_menu_storage(*menu, *slot).is_none() {
                return 0;
            }
            self.journal_menus(menu.fields().player);
            if let Some(held) = self.native_menu_storage(*menu, *slot) {
                fill(held, &mut rest);
            }
            return stack.count - rest.count;
        }
        if let ItemPlace::ItemEntity { id } = place {
            let Some(e) = self.dropped.iter().find(|e| e.id == *id) else {
                return 0;
            };
            let at = [e.position.x, e.position.y, e.position.z];
            let mut held = Some(e.stack.clone());
            fill(&mut held, &mut rest);
            if let Some(held) = held.filter(|_| rest.count < stack.count) {
                self.journal_set_item_entity(*id, held);
            }
            if rest.count > 0 {
                self.after_commit(After::Spawn(at, rest));
            }
            return stack.count;
        }
        if let ItemPlace::EntitySlot { entity, slot } = place {
            if !self
                .edit_entity_slots(*entity, |slots, _| *slot < slots.len())
                .unwrap_or(false)
            {
                return 0;
            }
            self.journal_entity(*entity);
            return self
                .edit_entity_slots(*entity, |slots, _| {
                    fill(&mut slots[*slot], &mut rest);
                    for (i, held) in slots.iter_mut().enumerate() {
                        if i != *slot {
                            fill(held, &mut rest);
                        }
                    }
                    stack.count - rest.count
                })
                .unwrap_or(0);
        }
        if let ItemPlace::Equipment { entity, slot } = place {
            // One slot only: what doesn't fit stays out (the handler's
            // capacity already refused what the kind cannot wear).
            let Some(mut held) = self.equipment_stack(*entity, *slot) else {
                return 0;
            };
            fill(&mut held, &mut rest);
            if rest.count == stack.count {
                return 0;
            }
            let written = held.filter(|h| h.count > 0);
            // The journal keeps what was, only for a write that really lands:
            // a refused one (a client's copy, no epoch) moved nothing.
            self.journal_equipment(*entity);
            if !self.write_entity_equipment(*entity, *slot, written) {
                return 0;
            }
            return stack.count - rest.count;
        }
        let Some(player) = self.place_player(place) else {
            return 0;
        };
        let mut went = 0;
        self.native_as_player(player, |g| {
            if g.player_place(place).is_none() {
                return;
            }
            went = stack.count;
            g.journal_player(player);
            if g.creative && matches!(place, ItemPlace::PlayerHand { .. }) {
                let have = g.inventory.iter().flatten();
                if !have.clone().any(|h| h.same_item_same_components(&stack)) {
                    g.add_stack_to_inventory(ItemStack { count: 1, ..stack });
                }
                return;
            }
            let mut written = g.player_place(place).cloned().flatten();
            fill(&mut written, &mut rest);
            g.write_player_place(place, written);
            if let Some(rest) = (rest.count > 0)
                .then(|| g.add_stack_to_inventory(rest))
                .flatten()
            {
                g.drop_after_commit(player, rest);
            }
        });
        went
    }
    /// `ItemAccess.extract` at those places: up to `stack.count` of the item and components of
    /// `stack`, how many came out. An item entity emptied stays, empty, until the root commit
    /// removes it. A creative player's hand gives without losing any (`forInfiniteMaterials`).
    pub(super) fn game_extract(
        &mut self,
        place: &ItemPlace,
        resource: &ItemStack,
        amount: u32,
        tx: &Transaction,
    ) -> u32 {
        let stack = ItemStack {
            count: amount,
            ..resource.clone()
        };
        if !self.transaction_holds(tx) {
            return 0;
        }
        if !self.places_simulated() {
            return 0;
        }
        self.notice_menu_place_write(place);
        if let ItemPlace::Scratch(id) | ItemPlace::ScratchSlots(id) = place {
            return self.scratch_extract(*id, &stack);
        }
        // How many of `stack` `held` gives.
        let taken = |held: Option<&ItemStack>| {
            held.filter(|held| held.same_item_same_components(&stack))
                .map_or(0, |held| held.count.min(stack.count))
        };
        let left = |held: &ItemStack, took: u32| ItemStack {
            count: held.count - took,
            ..held.clone()
        };
        if let ItemPlace::MenuSlot { menu, slot } = place {
            let Some(held) = self.native_menu_storage(*menu, *slot) else {
                return 0;
            };
            let took = taken(held.as_ref());
            if took == 0 {
                return 0;
            }
            self.journal_menus(menu.fields().player);
            if let Some(held) = self.native_menu_storage(*menu, *slot) {
                *held = held.as_ref().map(|h| left(h, took)).filter(|h| h.count > 0);
            }
            return took;
        }
        if let ItemPlace::ItemEntity { id } = place {
            let Some(e) = self.dropped.iter().find(|e| e.id == *id) else {
                return 0;
            };
            let took = taken(Some(&e.stack));
            let kept = left(&e.stack, took);
            if took > 0 {
                self.journal_set_item_entity(*id, kept);
            }
            return took;
        }
        if let ItemPlace::EntitySlot { entity, slot } = place {
            let took = self
                .edit_entity_slots(*entity, |slots, _| {
                    taken(slots.get(*slot).and_then(Option::as_ref))
                })
                .unwrap_or(0);
            if took == 0 {
                return 0;
            }
            self.journal_entity(*entity);
            return self
                .edit_entity_slots(*entity, |slots, _| {
                    let kept = slots[*slot].as_ref().map(|held| left(held, took));
                    slots[*slot] = kept.filter(|kept| kept.count > 0);
                    took
                })
                .unwrap_or(0);
        }
        if let ItemPlace::Equipment { entity, slot } = place {
            let Some(held) = self.equipment_stack(*entity, *slot) else {
                return 0;
            };
            let took = taken(held.as_ref());
            if took == 0 {
                return 0;
            }
            let kept = held
                .as_ref()
                .map(|held| left(held, took))
                .filter(|kept| kept.count > 0);
            self.journal_equipment(*entity);
            if !self.write_entity_equipment(*entity, *slot, kept) {
                return 0;
            }
            return took;
        }
        let Some(player) = self.place_player(place) else {
            return 0;
        };
        let mut took = 0;
        self.native_as_player(player, |g| {
            let creative = g.creative && matches!(place, ItemPlace::PlayerHand { .. });
            let Some(slot) = g.player_place(place) else {
                return;
            };
            took = taken(slot.as_ref());
            if took == 0 || creative {
                return;
            }
            g.journal_player(player);
            let kept = g
                .player_place(place)
                .and_then(|slot| slot.as_ref().map(|held| left(held, took)));
            g.write_player_place(place, kept.filter(|kept| kept.count > 0));
        });
        took
    }
    /// Writes mob `entity`'s equipment `slot` (arismoko/horizon#932): the same write
    /// `native_living_set_equipment` makes — stack, attribute map, equip sound and game event
    /// — with the effects waiting for the root commit of the open transaction, so an abort of
    /// it is quiet. The equipment goes back then too (`journal_equipment`).
    /// The equipment `slot` of living entity `entity` (arismoko/horizon#932): a mob's
    /// (`equipment_stacks`, the worn stacks overlaid) or an armor stand's
    /// own, `None` where the slot is empty. None where neither kind is
    /// there — and on a client, whose copy writes nothing.
    fn equipment_stack(&self, entity: u32, slot: EquipmentSlot) -> Option<Option<ItemStack>> {
        if !self.places_simulated() {
            return None;
        }
        if let Some(mob) = self.mobs.iter().find(|m| m.id == entity && !m.removed) {
            return Some(mob.equipment_stacks().get(slot as usize).cloned());
        }
        let stand = self.armor_stands.iter().find(|a| a.id == entity)?;
        Some(stand.equipment.get(slot as usize).cloned())
    }
    /// The equipment write `set_equipment` makes (arismoko/horizon#932), deferred: whether it
    /// landed. False where the entity is gone or a client's copy refuses.
    /// Update the live stack at a worn or held place in place to `resource`'s components (keeping
    /// its item and count), journaled in `tx`, without re-equipping it or replaying equip sounds,
    /// game events or attribute updates.
    pub(super) fn game_edit(
        &mut self,
        place: &ItemPlace,
        resource: &ItemStack,
        tx: &Transaction,
    ) -> bool {
        if !self.transaction_holds(tx) || !self.places_simulated() {
            return false;
        }
        self.notice_menu_place_write(place);
        if let ItemPlace::Equipment { entity, slot } = place {
            let Some(epoch) = self.native_lifecycle.epoch() else {
                return false;
            };
            let living = LivingRef::new(mod_api::EntityRef::new(epoch, *entity));
            self.journal_equipment(*entity);
            return self.edit_living_equipment_in_place(living, *slot, resource);
        }
        if matches!(
            place,
            ItemPlace::PlayerHand { .. } | ItemPlace::PlayerSlot { .. }
        ) {
            let Some(player) = self.place_player(place) else {
                return false;
            };
            let mut edited = false;
            self.native_as_player(player, |g| {
                let Some((item, count)) = g
                    .player_place(place)
                    .as_deref()
                    .and_then(Option::as_ref)
                    .map(|old| (old.item.clone(), old.count))
                else {
                    return;
                };
                if item != resource.item || count == 0 {
                    return;
                }
                let updated = ItemStack {
                    count,
                    ..resource.clone()
                };
                g.journal_player(player);
                if let Some(slot) = g.player_place(place) {
                    *slot = Some(updated);
                    edited = true;
                }
            });
            return edited;
        }
        false
    }

    fn write_entity_equipment(
        &mut self,
        entity: u32,
        slot: EquipmentSlot,
        stack: Option<ItemStack>,
    ) -> bool {
        let Some(epoch) = self.native_lifecycle.epoch() else {
            return false;
        };
        let living = LivingRef::new(mod_api::EntityRef::new(epoch, entity));
        self.write_living_equipment(living, slot, stack, true)
    }
    /// Drops `stack` at the middle of the block at `pos`, as a block entity's handler gives up
    /// what it can't put back.
    pub(super) fn drop_at(&mut self, pos: [i32; 3], stack: ItemStack) {
        if self.entity_ids_exhausted() {
            return;
        }
        if self.places_simulated() && stack.count > 0 {
            // `Block.popResource`'s default pickup delay, at the root commit.
            self.after_commit(After::Drop(pos, stack));
        }
    }
}

include!("native_item_places/tick_item_read.rs");

#[cfg(test)]
pub(super) mod tests {
    
    
    
    
    
    
    
    
    
    













}
