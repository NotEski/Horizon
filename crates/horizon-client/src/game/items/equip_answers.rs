//! `IItemExtension.canEquip` on the game's side (`native_can_equip`). The dispenser, a mob's
//! pickup and the two inventory menus ask it, each with the game as the read-only `Host` and the
//! target as a handle. A stack is converted for the parts once and lent to every slot and entity
//! asked about it.
use super::*;
use crate::game::api_values::TryIntoApi;
use horizon_client::mobs::equip::CanEquip;

/// A stack converted for the parts of its item, ready for any number of `can_equip` questions.
/// Empty when no part of the item listens (the component's answer stands and nothing is
/// converted). A listening stack that cannot be prepared refuses the decision.
pub(in crate::game) struct EquipStack {
    _leases: Vec<Box<dyn std::any::Any>>,
    reads: Vec<mod_api::EquipReadRow>,
    read_indices: std::collections::HashMap<u32, usize>,
    stack: Option<Box<mod_api::ItemStack>>,
    refused: bool,
    epoch: Option<mod_api::WorldEpoch>,
    admissions: std::collections::HashMap<u32, horizon_client::join_seq::JoinSeq>,
    source: Option<(usize, horizon_client::mobs::equip::EquipStamp)>,
}

impl Game<'_> {
    pub(in crate::game) fn equip_stack(
        &self,
        stack: &ItemStack,
        kinds: &[&str],
        targets: &[u32],
    ) -> EquipStack {
        let empty = |refused| EquipStack {
            _leases: Vec::new(),
            reads: Vec::new(),
            read_indices: Default::default(),
            stack: None,
            refused,
            source: None,
            epoch: None,
            admissions: Default::default(),
        };
        if !mod_api::__private::item_listens(mod_api::HookId::CanEquip, &stack.item) {
            return empty(false);
        }
        let address = stack as *const _ as usize;
        let source = match horizon_client::mobs::equip::source_stamp_at(address) {
            Some(Some(stamp)) => Some((address, stamp)),
            // A retired tracked scope is different from an ordinary immutable
            // input without a barrier. It must never prepare or ask a guest.
            Some(None) => return empty(true),
            None => None,
        };
        #[cfg(test)]
        EQUIP_CONVERSIONS.with(|count| count.set(count.get() + 1));
        let stack = stack.try_into_api().ok().map(Box::new);
        let admissions = {
            let mut table = self.resident_entities.table.borrow_mut();
            let order = table.admission_order();
            targets
                .iter()
                .filter_map(|id| order(*id).map(|generation| (*id, generation)))
                .collect::<std::collections::HashMap<_, _>>()
        };
        let rows = admissions
            .keys()
            .filter_map(|id| self.capture_equip_read(*id))
            .collect::<Vec<_>>();
        let prepared = stack
            .as_ref()
            .map(|stack| mod_api::__private::prepare_equip_parts(stack, kinds, &rows))
            .transpose();
        let (leases, refused) = match prepared {
            Ok(Some(leases)) => (leases, false),
            Ok(None) | Err(_) => (Vec::new(), true),
        };
        let reads = rows;
        let read_indices = reads
            .iter()
            .enumerate()
            .map(|(i, row)| (row.entity.id(), i))
            .collect();
        EquipStack {
            read_indices,
            epoch: self.native_lifecycle.epoch(),
            admissions,
            reads,
            _leases: leases,
            stack,
            refused,
            source,
        }
    }

    fn capture_equip_read(&self, id: u32) -> Option<mod_api::EquipReadRow> {
        let entity = self.entity(id)?;
        let living = mod_api::LivingRef::new(entity);
        let slots = [
            mod_api::EquipmentSlot::MainHand,
            mod_api::EquipmentSlot::OffHand,
            mod_api::EquipmentSlot::Feet,
            mod_api::EquipmentSlot::Legs,
            mod_api::EquipmentSlot::Chest,
            mod_api::EquipmentSlot::Head,
            mod_api::EquipmentSlot::Body,
            mod_api::EquipmentSlot::Saddle,
        ];
        Some(mod_api::EquipReadRow {
            kind: self.entity_kind(entity),
            position: self.entity_position(entity),
            health: self.living_health(living),
            max_health: self.living_max_health(living),
            alive: self.living_alive(living),
            living: self.living(entity).is_some(),
            equipment: std::array::from_fn(|i| {
                self.living_equipment(living, slots[i])
                    .and_then(|stack| stack.try_into_api().ok())
            }),
            ..mod_api::EquipReadRow::new(entity)
        })
    }
    pub(in crate::game) fn equip_can_apply(&self, prepared: &EquipStack, id: u32) -> bool {
        if prepared.stack.is_none() {
            return !prepared.refused;
        }
        if prepared.refused
            || prepared.epoch != self.native_lifecycle.epoch()
            || prepared.source.is_some_and(|(address, stamp)| {
                horizon_client::mobs::equip::source_stamp_at(address) != Some(Some(stamp))
            })
        {
            return false;
        }
        let current = {
            let mut table = self.resident_entities.table.borrow_mut();
            let order = table.admission_order();
            order(id)
        };
        if current.is_none() || current != prepared.admissions.get(&id).copied() {
            return false;
        }
        let Some(current) = self.capture_equip_read(id) else {
            return false;
        };
        prepared
            .reads
            .iter()
            .find(|row| row.entity == current.entity)
            .is_some_and(|expected| *expected == current)
    }

    /// `LivingEntity.isEquippableInSlot` with `IItemExtension.canEquip`: `data` is the stack's
    /// `equippable` answer for the entity `entity` of type `kind` in `slot`, and the parts of the
    /// prepared `stack`'s item may change it. When a part would be asked and `entity` is no live
    /// entity of this side (a missing or stale handle), the slot is refused.
    pub(in crate::game) fn can_equip(
        &self,
        stack: &EquipStack,
        slot: &str,
        entity: u32,
        kind: &str,
        data: bool,
    ) -> bool {
        if stack.refused
            || stack.source.is_some_and(|(address, stamp)| {
                horizon_client::mobs::equip::source_stamp_at(address) != Some(Some(stamp))
            })
        {
            return false;
        }
        if stack.stack.is_none() {
            return data;
        }
        if stack.epoch != self.native_lifecycle.epoch() {
            return false;
        }
        let current = {
            let mut table = self.resident_entities.table.borrow_mut();
            let order = table.admission_order();
            order(entity)
        };
        if current.is_none() || stack.admissions.get(&entity).copied() != current {
            return false;
        }
        let row = stack
            .read_indices
            .get(&entity)
            .and_then(|index| stack.reads.get(*index));
        let stack = stack.stack.as_ref().expect("prepared equip stack");
        let Some(entity) = self.entity(entity) else {
            return false;
        };
        let Some(row) = row else {
            return false;
        };
        let host = crate::game::equip_host::EquipHost { game: self, row };
        let native = crate::game::native_hooks::NativeHookHost { host: &host };
        let mut can_equip = data;
        native.native_can_equip(
            stack,
            slot,
            mod_api::LivingRef::new(entity),
            kind,
            &mut can_equip,
        );
        can_equip
    }

    /// `can_equip` lent to a menu click that runs while the game is at hand (the player's own
    /// inventory menu, predicted or authoritative).
    pub(in crate::game) fn menu_can_equip(&self) -> MenuEquip<'_, '_> {
        MenuEquip {
            game: self,
            prepared: Default::default(),
        }
    }
}

/// The game lent to a menu click as its `CanEquip`. Each source scope stays prepared by its
/// scalar identity and revision, so candidate traversal never compares stack payloads.
pub(in crate::game) struct MenuEquip<'g, 'a> {
    game: &'g Game<'a>,
    prepared: std::cell::RefCell<
        std::collections::HashMap<u64, (horizon_client::mobs::equip::EquipStamp, EquipStack)>,
    >,
}

impl MenuEquip<'_, '_> {
    // A replacement may change to an item with no listeners. It still invalidates
    // this decision's preparation, before the new item's data-only fast path.
    fn stale_source(&self, stack: &ItemStack) -> bool {
        match horizon_client::mobs::equip::source_stamp_at(stack as *const _ as usize) {
            Some(Some(current)) => self
                .prepared
                .borrow()
                .get(&current.scope())
                .is_some_and(|(original, _)| *original != current),
            Some(None) => true,
            None => false,
        }
    }
}

impl CanEquip for MenuEquip<'_, '_> {
    fn prepare(&self, stack: &ItemStack, entity: u32, kind: &str) -> bool {
        if self.stale_source(stack) {
            return false;
        }
        if !self.listens(stack) {
            return true;
        }
        let Some(stamp) = horizon_client::mobs::equip::source_stamp(stack) else {
            return false;
        };
        if let Some((original, ready)) = self.prepared.borrow().get(&stamp.scope()) {
            return *original == stamp && !ready.refused;
        }
        let ready = self.game.equip_stack(stack, &[kind], &[entity]);
        let valid = !ready.refused;
        self.prepared
            .borrow_mut()
            .insert(stamp.scope(), (stamp, ready));
        valid
    }
    fn can_apply(&self, stack: &ItemStack, entity: u32) -> bool {
        if self.stale_source(stack) {
            return false;
        }
        if !self.listens(stack) {
            return true;
        }
        let Some(stamp) = horizon_client::mobs::equip::source_stamp(stack) else {
            return false;
        };
        let prepared = self.prepared.borrow();
        prepared
            .get(&stamp.scope())
            .is_some_and(|(original, prepared)| {
                *original == stamp && self.game.equip_can_apply(prepared, entity)
            })
    }
    fn listens(&self, stack: &ItemStack) -> bool {
        // Keep stale observed inputs on the refusal path even if their replacement
        // item has no listeners; fresh unsubscribed inputs still use the data path.
        self.stale_source(stack)
            || mod_api::__private::item_listens(mod_api::HookId::CanEquip, &stack.item)
    }
    fn can_equip(
        &self,
        stack: &ItemStack,
        slot: &str,
        entity: u32,
        kind: &str,
        data: bool,
    ) -> bool {
        if self.stale_source(stack) {
            return false;
        }
        if !mod_api::__private::item_listens(mod_api::HookId::CanEquip, &stack.item) {
            return data;
        }
        let Some(stamp) = horizon_client::mobs::equip::source_stamp(stack) else {
            return false;
        };
        let prepared = self.prepared.borrow();
        let Some((original, ready)) = prepared.get(&stamp.scope()) else {
            return false;
        };
        if *original != stamp {
            return false;
        }

        self.game.can_equip(ready, slot, entity, kind, data)
    }
}

#[cfg(test)]
thread_local! { static EQUIP_CONVERSIONS:std::cell::Cell<usize>=const{std::cell::Cell::new(0)}; }

#[cfg(test)]
mod tests {
    
    


}
