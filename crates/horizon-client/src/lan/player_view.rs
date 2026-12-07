//! A native menu that shows another player's live inventory or ender chest
//! (`open_player_view`). The slots are the viewer's `native_menu` mirror, refreshed from the
//! target every tick and before each click; the clicks run on it with the vanilla rules and
//! the result is written back to the target at once.
use super::{guest::Guest, hub::Hub, menu::Slots};
use crate::items::ItemStack;
use horizon_core::nbt::Tag;

/// Whose storage the menu shows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ViewKind {
    /// The inventory menu's armour, off hand, main inventory and hotbar in a five-row chest.
    Inventory,
    /// The ender chest (`PlayerEnderChestContainer`) in a three-row chest.
    EnderChest,
    /// [`Self::Inventory`] in a six-row chest with the target's cursor stack at slot 45
    /// (`cursor`), the inventory menu's 2x2 crafting grid at 46 to 49 (`crafting`) or the own
    /// slots of the workstation they have open at 46 to 49 (`workstation`, the game keeps them in
    /// `Guest::station_view`); the other slots of the sixth row show nothing and take no click.
    InventoryExtras {
        cursor: bool,
        crafting: bool,
        workstation: bool,
    },
}

/// A player-view menu a viewer has open.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PlayerView {
    pub target: u128,
    pub kind: ViewKind,
}

/// Why a view was not opened.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ViewRefusal {
    NoViewer,
    NoTarget,
    OwnInventory,
}

/// The chest slots of `ViewKind::Inventory` that show nothing and take no click.
pub const INVENTORY_VIEW_GAPS: [usize; 4] = [5, 6, 7, 8];

/// The cursor slot of `ViewKind::InventoryExtras`.
pub const EXTRAS_CURSOR_SLOT: usize = 45;
/// The first of the four crafting grid slots of `ViewKind::InventoryExtras`.
pub const EXTRAS_CRAFTING_SLOT: usize = 46;
/// The most own slots of an open menu a workstation view shows (a crafting table's result and
/// nine grid slots, a brewing stand's five).
pub const EXTRAS_STATION_SLOTS: usize = 12;

/// The chest slot of own slot `s` of the target's open menu in a workstation view: 46 to 53,
/// then the empty cells 5 to 8 of the inventory view's second row.
pub fn station_view_slot(s: usize) -> Option<usize> {
    match s {
        0..=7 => Some(46 + s),
        8..=11 => Some(5 + s - 8),
        _ => None,
    }
}

/// [`station_view_slot`] the other way round.
pub fn station_slot_at(view: usize) -> Option<usize> {
    match view {
        46..=53 => Some(view - 46),
        5..=8 => Some(view - 5 + 8),
        _ => None,
    }
}
/// The crafting result slot of `ViewKind::InventoryExtras`: shown, and taken by the game
/// (`lan_view_extra_click`), never by the hub's own click rules.
pub const EXTRAS_RESULT_SLOT: usize = 50;

/// The inventory menu slot (`Guest::menu_slot`) chest slot `slot` of an inventory view shows:
/// 0 to 3 the armour from head to feet, 4 the off hand, 9 to 44 the main inventory and the
/// hotbar as the inventory menu numbers them.
fn inventory_menu_slot(slot: usize) -> Option<usize> {
    match slot {
        0..=3 => Some(5 + slot),
        4 => Some(45),
        9..=44 => Some(slot),
        _ => None,
    }
}

impl ViewKind {
    /// Whether the view shows the target's inventory menu rather than their ender chest.
    pub fn is_inventory(self) -> bool {
        !matches!(self, Self::EnderChest)
    }

    /// The menu type and its container slot count.
    pub fn menu(self) -> (&'static str, usize) {
        match self {
            Self::Inventory => ("minecraft:generic_9x5", 45),
            Self::EnderChest => ("minecraft:generic_9x3", 27),
            Self::InventoryExtras { .. } => ("minecraft:generic_9x6", 54),
        }
    }

    /// The chest slots that show nothing and take no click.
    pub fn gaps(self) -> Vec<usize> {
        let mut gaps = INVENTORY_VIEW_GAPS.to_vec();
        if let Self::InventoryExtras {
            cursor, crafting, ..
        } = self
        {
            if !cursor {
                gaps.push(EXTRAS_CURSOR_SLOT);
            }
            for slot in 0..4 {
                if !crafting {
                    gaps.push(EXTRAS_CRAFTING_SLOT + slot);
                }
            }
            // The result is shown (its contents are sent) and hidden from clicks: a take would
            // be a craft, which the target's own menu runs.
            gaps.push(EXTRAS_RESULT_SLOT);
            gaps.extend(EXTRAS_RESULT_SLOT + 1..54);
        }
        gaps
    }

    /// The target's storage, in the view's slot order.
    pub fn read(self, target: &Guest) -> Vec<Option<ItemStack>> {
        match self {
            Self::Inventory => (0..45)
                .map(|slot| inventory_menu_slot(slot).and_then(|s| target.menu_slot(s)))
                .collect(),
            Self::InventoryExtras {
                cursor,
                crafting,
                workstation,
            } => {
                let mut items = Self::Inventory.read(target);
                items.resize(54, None);
                if cursor {
                    items[EXTRAS_CURSOR_SLOT] = target.carried.clone();
                }
                if crafting {
                    for (slot, item) in target.craft_grid.iter().enumerate() {
                        items[EXTRAS_CRAFTING_SLOT + slot] = item.clone();
                    }
                    items[EXTRAS_RESULT_SLOT] = target.craft_result.clone();
                }
                if workstation {
                    for (slot, item) in target.station_view.iter().enumerate() {
                        if let Some(at) = station_view_slot(slot) {
                            items[at] = item.clone();
                        }
                    }
                }
                items
            }
            Self::EnderChest => {
                let mut items = target.ender_items.clone();
                items.resize(27, None);
                items
            }
        }
    }

    /// Stores `items` (in the view's slot order) into the target's storage.
    pub fn write(self, target: &mut Guest, items: &[Option<ItemStack>]) {
        match self {
            Self::Inventory => {
                for (slot, item) in items.iter().enumerate().take(45) {
                    if let Some(s) = inventory_menu_slot(slot)
                        && target.menu_slot_ref(s) != item.as_ref()
                    {
                        target.set_menu_slot(s, item.clone());
                    }
                }
            }
            Self::EnderChest => {
                for (slot, item) in target.ender_items.iter_mut().zip(items).take(27) {
                    slot.clone_from(item);
                }
            }
            Self::InventoryExtras {
                cursor, crafting, ..
            } => {
                Self::Inventory.write(target, items);
                if cursor && let Some(item) = items.get(EXTRAS_CURSOR_SLOT) {
                    target.carried.clone_from(item);
                }
                if crafting {
                    for slot in 0..4 {
                        let Some(item) = items.get(EXTRAS_CRAFTING_SLOT + slot) else {
                            break;
                        };
                        if target.craft_grid[slot] != *item {
                            target.craft_grid[slot].clone_from(item);
                            // The result was made from the old grid; the game makes it again
                            // when the target's grid next changes.
                            target.craft_result = None;
                        }
                    }
                }
            }
        }
    }
}

impl Hub {
    /// The players whose open workstation a view shows (`ViewKind::InventoryExtras` with
    /// `workstation`): the game keeps `Guest::station_view` of each.
    pub fn workstation_view_targets(&self) -> Vec<u128> {
        self.player_views
            .values()
            .filter(|(_, v)| {
                matches!(
                    v.kind,
                    ViewKind::InventoryExtras {
                        workstation: true,
                        ..
                    }
                )
            })
            .map(|(_, v)| v.target)
            .collect()
    }

    /// After the game changed `target`'s cursor or crafting grid for a view: their screen is told
    /// when they have no other menu open (`write_player_view`'s send).
    pub fn tell_view_target(&mut self, target: u128) {
        if let Some(t) = self.view_target(target)
            && self.guests[t].menu.is_none()
        {
            self.send_inventory(t);
        }
    }

    /// The guest `target` names, when they are online and placed.
    fn view_target(&self, target: u128) -> Option<usize> {
        self.guests
            .iter()
            .position(|g| g.placed && g.participates_online() && g.uuid == target)
    }

    /// Whether `conn` may be shown `target`'s `kind`, before the menu they have open is closed.
    pub fn check_player_view(
        &self,
        conn: u32,
        target: u128,
        kind: ViewKind,
    ) -> Result<(), ViewRefusal> {
        let viewer = self
            .guests
            .iter()
            .position(|g| g.conn == conn && g.placed && g.participates_online())
            .ok_or(ViewRefusal::NoViewer)?;
        let target = self.view_target(target).ok_or(ViewRefusal::NoTarget)?;
        if kind.is_inventory() && viewer == target {
            return Err(ViewRefusal::OwnInventory);
        }
        Ok(())
    }

    /// Opens the view for `conn`: a native menu holding a copy of the target's storage that
    /// the hub keeps in step. The window's id, None for an unknown guest or menu type.
    pub fn open_player_view(
        &mut self,
        conn: u32,
        target: u128,
        kind: ViewKind,
        title: Tag,
    ) -> Option<i32> {
        self.check_player_view(conn, target, kind).ok()?;
        let items = kind.read(&self.guests[self.view_target(target)?]);
        let (_menu, size) = kind.menu();
        let window = self.open_native_menu(conn, (size / 9) as u8, title, items)?;
        if kind.is_inventory() {
            self.hide_menu_slots(conn, kind.gaps());
        }
        let viewer = self.guest(conn)?.uuid;
        self.player_views
            .insert(viewer, (window, PlayerView { target, kind }));
        Some(window)
    }

    /// The view the guest at index `i` has open, if their open menu is one.
    pub fn view_of(&self, i: usize) -> Option<PlayerView> {
        let g = &self.guests[i];
        let (window, view) = *self.player_views.get(&g.uuid)?;
        g.menu
            .as_ref()
            .filter(|m| m.window == window && m.slots == Slots::Native)
            .map(|_| view)
    }

    /// The viewer `uuid`'s open view, as `view_of` for a guest looked up by UUID.
    pub fn view_of_player(&self, uuid: u128) -> Option<PlayerView> {
        self.view_of(self.guests.iter().position(|g| g.uuid == uuid)?)
    }

    /// Every open view takes the target's storage as it is now; a view whose target left closes.
    pub fn refresh_player_views(&mut self) {
        if self.player_views.is_empty() {
            return;
        }
        let viewers: Vec<u128> = self.player_views.keys().copied().collect();
        for uuid in viewers {
            let Some(i) = self.guests.iter().position(|g| g.uuid == uuid) else {
                self.player_views.remove(&uuid);
                continue;
            };
            let Some(view) = self.view_of(i) else {
                self.player_views.remove(&uuid);
                continue;
            };
            let Some(t) = self.view_target(view.target) else {
                self.player_views.remove(&uuid);
                self.close_container_for(i);
                continue;
            };
            let items = view.kind.read(&self.guests[t]);
            if self.guests[i].native_menu != items {
                self.guests.update(i, |g| g.native_menu = items);
            }
        }
    }

    /// After a click: what the viewer's menu holds goes into the target's storage.
    pub(super) fn write_player_view(&mut self, i: usize) {
        let Some(view) = self.view_of(i) else {
            return;
        };
        let Some(t) = self.view_target(view.target) else {
            return;
        };
        let items = self.guests[i].native_menu.clone();
        if view.kind.read(&self.guests[t]) != items {
            self.guests.update(t, |g| view.kind.write(g, &items));
            // The cursor and the crafting grid are told with the whole inventory menu; with
            // another menu open the target's screen shows neither.
            if matches!(view.kind, ViewKind::InventoryExtras { .. })
                && self.guests[t].menu.is_none()
            {
                self.send_inventory(t);
            }
        }
    }
}
