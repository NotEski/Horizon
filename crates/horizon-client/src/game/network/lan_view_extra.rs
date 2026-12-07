//! What a player view reaches beyond the target's inventory (`open_player_view_extras`): the
//! workstation or furnace menu they have open (`PlayerViewExtras::Workstation`) and the result of
//! their crafting grid. The hub runs a view on a mirror of the target's storage, but these live in
//! the game: the station menus (`lan_menus.rs`), the furnace's block entity and the recipes. So
//! the game copies the open menu's own slots into `Guest::station_view` for the hub to show, and
//! answers the clicks on those slots itself, as the viewer: their inventory, cursor, levels and
//! hooks, the target's slots.
use super::{
    Game,
    lan_crafting::{input, machine_menu},
};
use horizon_client::furnace::FurnaceCooking;
use horizon_client::{
    containers::BlockEntity,
    items::ItemStack,
    lan::{
        menu::Slots,
        player_view::{EXTRAS_RESULT_SLOT, EXTRAS_STATION_SLOTS, ViewKind, station_slot_at},
    },
    menu::{Env, Kind, Menu},
};
use horizon_protocol::packets::play;

/// The slots of a menu a drag packet or a click names: `-999` is outside the menu.
const OUTSIDE: i32 = -999;

impl Game<'_> {
    /// The own slots (inputs, then the result) of the workstation, crafting table, furnace or
    /// brewing stand menu `conn` has open, in the menu's order; none when they have none.
    fn lan_workstation_slots(&self, conn: u32) -> Vec<Option<ItemStack>> {
        let Some(host) = self.lan.as_ref() else {
            return Vec::new();
        };
        let play = host.menus.get(&conn);
        if let Some(gs) = play.and_then(|p| p.station.as_ref()) {
            let own = gs.menu.slot_count().saturating_sub(36);
            return (0..own.min(EXTRAS_STATION_SLOTS))
                .map(|s| gs.menu.slot(s).cloned())
                .collect();
        }
        if let Some((_, _, menu, _)) = play.and_then(|p| p.crafting.table.as_ref()) {
            let own = menu.slot_count().saturating_sub(36);
            return (0..own.min(EXTRAS_STATION_SLOTS))
                .map(|s| menu.slot(s).cloned())
                .collect();
        }
        if let Some(gm) = host.play.get(&conn).and_then(|p| p.merchant.as_ref()) {
            return gm.slots.to_vec();
        }
        match self.lan_machine_at(conn) {
            Some((_, entity)) => match machine_menu(entity, None) {
                Some((Kind::Furnace(_) | Kind::Brewing, items)) => items,
                _ => Vec::new(),
            },
            None => Vec::new(),
        }
    }

    /// The block entity of the furnace, blast furnace, smoker or brewing stand `conn` has open.
    fn lan_machine_at(&self, conn: u32) -> Option<((i32, i32, i32), &BlockEntity)> {
        let pos = match self.lan.as_ref()?.hub.guest(conn)?.menu.as_ref()?.slots {
            Slots::Block(pos) => pos,
            _ => return None,
        };
        let entity = self.world.block_entities.get(&pos)?;
        matches!(entity, BlockEntity::Furnace(_) | BlockEntity::Brewing(_)).then_some((pos, entity))
    }

    /// `Guest::station_view` of `conn` as their open menu is now.
    pub(super) fn lan_sync_station_view(&mut self, conn: u32) {
        let slots = self.lan_workstation_slots(conn);
        if let Some(host) = self.lan.as_mut()
            && host
                .hub
                .guest(conn)
                .is_some_and(|g| g.station_view != slots)
        {
            let _ = host.hub.update_guest(conn, |g| g.station_view = slots);
        }
    }

    /// Before the hub's tick: every player whose open menu a view shows is copied again, so the
    /// view follows a furnace that cooks and a station the target changes.
    pub(super) fn lan_sync_station_views(&mut self) {
        let Some(host) = self.lan.as_ref() else {
            return;
        };
        let targets: Vec<u32> = host
            .hub
            .workstation_view_targets()
            .into_iter()
            .filter_map(|uuid| host.hub.guests.iter().find(|g| g.uuid == uuid))
            .map(|g| g.conn)
            .collect();
        for conn in targets {
            self.lan_sync_station_view(conn);
        }
    }

    /// A click of the viewer `conn` on their player view that the game answers: the open menu's
    /// slots of a `Workstation` view (clicks, drags and double clicks, run by the menu engine on
    /// the target's own menu with the viewer's inventory and cursor), and a take of the crafting
    /// result (50) of a `Crafting` one. False for every other click, which the hub runs on its
    /// mirror.
    pub(super) fn lan_view_extra_click(&mut self, conn: u32, p: &play::ContainerClick) -> bool {
        let Some(host) = self.lan.as_ref() else {
            return false;
        };
        let Some(viewer) = host.hub.guest(conn).filter(|g| !g.spectator()) else {
            return false;
        };
        if p.container == 0 || viewer.menu.as_ref().map(|m| m.window) != Some(p.container) {
            return false;
        }
        let Some(view) = host.hub.view_of_player(viewer.uuid) else {
            return false;
        };
        let ViewKind::InventoryExtras {
            crafting,
            workstation,
            ..
        } = view.kind
        else {
            return false;
        };
        let Some(target) = host
            .hub
            .guests
            .iter()
            .find(|g| g.placed && g.uuid == view.target)
            .map(|g| g.conn)
        else {
            return false;
        };
        let slot = usize::try_from(p.slot).ok();
        let handled = if crafting && slot == Some(EXTRAS_RESULT_SLOT) && p.input <= 4 {
            self.lan_view_take_result(conn, target, p)
        } else if workstation {
            self.lan_view_station_click(conn, target, p)
        } else {
            false
        };
        if !handled {
            return false;
        }
        // The viewer's client predicted a click the game answered its own way: the whole menu
        // goes back as it is.
        if let Some(host) = self.lan.as_mut() {
            host.hub.refresh_player_views();
            host.hub.resend_menu(conn, p.container, &self.world);
        }
        true
    }

    /// The viewer's click, drag packet or double click on the open menu of `target`, when it
    /// names one of that menu's own slots. A drag that has touched them is the menu's from then
    /// on: its end and its other packets go there (slots of the target's inventory it also
    /// covered are not part of it).
    fn lan_view_station_click(
        &mut self,
        viewer: u32,
        target: u32,
        p: &play::ContainerClick,
    ) -> bool {
        let own = self.lan_workstation_slots(target).len();
        let slot = usize::try_from(p.slot)
            .ok()
            .and_then(station_slot_at)
            .filter(|&s| s < own);
        let dragging = self
            .lan
            .as_ref()
            .and_then(|host| host.menus.get(&viewer))
            .is_some_and(|m| m.view_drag);
        let (button, mode) = (i32::from(p.button), input(p.input));
        let clicks: Vec<(i32, i32)> = match (p.input, slot) {
            (5, _) if p.button & 3 == 2 && dragging => vec![(OUTSIDE, button)],
            (5, Some(s)) if p.button & 3 == 1 => {
                if !dragging {
                    // The drag's start went to the hub's own copy of the view.
                    if let Some(host) = self.lan.as_mut() {
                        host.hub.cancel_drag(viewer, p.container);
                    }
                    vec![(OUTSIDE, button - 1), (s as i32, button)]
                } else {
                    vec![(s as i32, button)]
                }
            }
            // A drag slot of the target's inventory once the menu has the drag: left out.
            (5, None) if p.button & 3 == 1 && dragging => Vec::new(),
            (0..=4 | 6, Some(s)) => vec![(s as i32, button)],
            _ => return false,
        };
        let mut handled = true;
        for (at, b) in clicks {
            handled &= self.lan_view_engine_click(viewer, target, at, b, mode);
        }
        if p.input == 5
            && let Some(host) = self.lan.as_mut()
        {
            host.menus.entry(viewer).or_default().view_drag = p.button & 3 == 1;
        }
        if handled {
            self.lan_sync_station_view(target);
        }
        handled
    }

    /// `menu.click(slot, button, mode)` on the menu `target` has open, with `viewer`'s inventory,
    /// cursor, levels and hooks: a workstation, a crafting table, a furnace or a brewing stand.
    fn lan_view_engine_click(
        &mut self,
        viewer: u32,
        target: u32,
        slot: i32,
        button: i32,
        mode: horizon_client::menu::Input,
    ) -> bool {
        let op = move |menu: &mut Menu, env: &Env| {
            let _ = menu.click(env, slot, button, mode);
        };
        if self.lan_station_own_slots(target).is_some() {
            self.lan_station_op_as(target, viewer, None, op)
        } else if self.lan_crafting_table_own_slots(target).is_some() {
            self.lan_view_table_click(viewer, target, op)
        } else if self
            .lan
            .as_ref()
            .and_then(|host| host.play.get(&target))
            .is_some_and(|p| p.merchant.is_some())
        {
            self.lan_merchant_op_as(target, viewer, None, false, op)
        } else {
            self.lan_view_machine_click(viewer, target, op)
        }
    }

    /// `lan_crafting_click` on the crafting table `target` has open, as the viewer: the click
    /// runs on the table's menu with the viewer's inventory, the mods have their say on the
    /// result that follows, and the target's client is sent the table again.
    fn lan_view_table_click(
        &mut self,
        viewer: u32,
        target: u32,
        op: impl FnOnce(&mut Menu, &Env),
    ) -> bool {
        self.with_station_busy(target, |game| {
            let Some(gi) = game.guest_index(viewer) else {
                return false;
            };
            let Some((window, state, mut menu, pos)) = game
                .lan
                .as_mut()
                .and_then(|host| host.menus.get_mut(&target))
                .and_then(|p| p.crafting.table.take())
            else {
                return false;
            };
            let _ = game.guest_menu_op(gi, &mut menu, op);
            let owner = game
                .guest_index(target)
                .and_then(|i| game.lan.as_ref().map(|host| &host.hub.guests[i]))
                .map(|g| (g.uuid, g.name.clone()));
            if let Some((uuid, name)) = owner {
                let mut result = menu.slot(0).cloned();
                game.native_prepare_item_craft(uuid, &name, Some(pos), &mut result);
                let env = game.menu_env();
                menu.set_slot(&env, 0, result);
            }
            if let Some(host) = game.lan.as_mut() {
                *host.menus.entry(target).or_default().crafting.table =
                    Some((window, state, menu, pos));
            }
            game.lan_send_table_content(target);
            true
        })
    }

    /// `lan_machine_click` on the furnace, blast furnace, smoker or brewing stand `target` has
    /// open, as the viewer: the host's menu over the block entity's slots, with the viewer's
    /// inventory and cursor. False when the target has none open.
    fn lan_view_machine_click(
        &mut self,
        viewer: u32,
        target: u32,
        op: impl FnOnce(&mut Menu, &Env),
    ) -> bool {
        let Some(((pos, entity), menu_id)) = self.lan_machine_at(target).zip(
            self.lan
                .as_ref()
                .and_then(|host| {
                    let m = host.hub.guest(target)?.menu.as_ref()?;
                    host.hub.registry_name("minecraft:menu", m.kind)
                })
                .map(str::to_owned),
        ) else {
            return false;
        };
        let Some((kind, items)) = machine_menu(entity, None) else {
            return false;
        };
        let Some(gi) = self.guest_index(viewer) else {
            return false;
        };
        let mut menu = Box::new(Menu::new(kind));
        menu.set_registry_id(Some(&menu_id));
        let Some(changed) = self.guest_menu_op(gi, &mut menu, |menu, env| {
            for (k, s) in items.iter().enumerate() {
                menu.set_slot(env, k, s.clone());
            }
            let before: Vec<_> = (0..menu.slot_count())
                .map(|s| menu.slot(s).cloned())
                .collect();
            op(menu, env);
            (0..menu.slot_count())
                .filter(|&s| menu.slot(s) != before[s].as_ref())
                .collect::<Vec<_>>()
        }) else {
            return true;
        };
        match self.world.block_entities.get_mut(&pos) {
            Some(BlockEntity::Furnace(f)) => {
                for k in 0..3 {
                    f.items[k] = menu.slot(k).cloned();
                }
                // AbstractFurnaceBlockEntity.setItem: only a new input restarts cooking.
                f.input_clicked(&self.loop_context, world_recipes!(self), items[0].clone());
            }
            // BrewingStandBlockEntity.serverTick notices a new ingredient itself.
            Some(BlockEntity::Brewing(b)) => {
                for k in 0..5 {
                    b.items[k] = menu.slot(k).cloned();
                }
            }
            _ => {}
        }
        let Some(guest) = self.lan.as_ref().map(|host| &host.hub.guests[gi]) else {
            return true;
        };
        let (uuid, entity_id, at) = (guest.uuid, guest.entity_id, guest.position);
        // FurnaceResultSlot.checkTakeAchievements, each as the click made it.
        for (stack, removed) in std::mem::take(&mut menu.item_smelted) {
            self.native_item_smelted(uuid, entity_id, stack.as_ref(), removed);
        }
        let count = |s: Option<&ItemStack>| s.map_or(0, |s| s.count);
        if matches!(kind, Kind::Furnace(_)) && count(menu.slot(2)) < count(items[2].as_ref()) {
            if let Some(output) = items[2].as_ref()
                && mod_api::__private::listened(mod_api::HookId::FurnaceExtract)
                && let Some(name) = self
                    .lan
                    .as_ref()
                    .map(|host| host.hub.guests[gi].name.clone())
            {
                let taken = output.count - count(menu.slot(2));
                self.native_furnace_extract(
                    uuid,
                    &name,
                    [pos.0, pos.1, pos.2],
                    &output.item,
                    taken,
                );
            }
            self.award_furnace_recipes(pos, at);
        }
        if changed.iter().any(|&s| s < items.len()) {
            self.container_changed(pos);
        }
        true
    }

    /// The viewer takes the result of `target`'s inventory crafting grid (`InventoryMenu`'s
    /// result slot, with the viewer's inventory and cursor): the ingredients leave the target's
    /// grid, the product goes to the viewer, and the mods have their say on the result that
    /// follows as after the target's own click.
    fn lan_view_take_result(&mut self, viewer: u32, target: u32, p: &play::ContainerClick) -> bool {
        let (Some(gi), Some(ti)) = (self.guest_index(viewer), self.guest_index(target)) else {
            return false;
        };
        let Some(host) = self.lan.as_ref() else {
            return false;
        };
        let grid = host.hub.guests[ti].craft_grid.clone();
        let shown = host.hub.guests[ti].craft_result.clone();
        if shown.is_none() {
            // Nothing to take; the viewer's menu is sent back as it is.
            return true;
        }
        let mut menu = Box::new(Menu::new(Kind::Inventory));
        let Some(after) = self.guest_menu_op(gi, &mut menu, |menu, env| {
            for (k, s) in grid.into_iter().enumerate() {
                menu.set_slot(env, 1 + k, s);
            }
            // The result the target was shown, the mods' say included.
            menu.set_slot(env, 0, shown);
            let _ = menu.click(env, 0, i32::from(p.button), input(p.input));
            (0..5).map(|s| menu.slot(s).cloned()).collect::<Vec<_>>()
        }) else {
            return true;
        };
        let Some(host) = self.lan.as_ref() else {
            return true;
        };
        let (uuid, name) = (host.hub.guests[ti].uuid, host.hub.guests[ti].name.clone());
        let mut result = after[0].clone();
        self.native_prepare_item_craft(uuid, &name, None, &mut result);
        if let Some(host) = self.lan.as_mut() {
            host.hub.guests.update(ti, |g| {
                g.craft_grid[..4].clone_from_slice(&after[1..5]);
                g.craft_result = result;
            });
            host.hub.tell_view_target(uuid);
        }
        true
    }
}
