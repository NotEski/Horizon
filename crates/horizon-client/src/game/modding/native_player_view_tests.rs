//! `open_player_view`, `MenuRef::owner` and `PlayerRef::open_merchant` against real LAN guests
//! (UUIDs and connections 12 and 13).

use super::native_guest_turn_tests::with_guests;
use super::native_merchant_refs::tests::offer;
use horizon_client::items::ItemStack;
use horizon_protocol::packets::play::{ContainerClick, Serverbound};
use mod_api::{
    Hooks, MenuOwner, MenuReplace, MerchantTradeSelectedEvent, ModEntry, PlayerViewExtras,
    PlayerViewKind, PlayerViewRefusal, ServerHost, Text,
};
use mod_platform::testing::with_mods;
use std::sync::{Arc, Mutex};

fn click(window: i32, slot: i16) -> Serverbound {
    Serverbound::ContainerClick(ContainerClick {
        container: window,
        state: 0,
        slot,
        button: 0,
        input: 0,
        changed: Vec::new(),
        carried: None,
    })
}

/// A click on a view's slot is the vanilla pickup on the target's own stack: the cursor of the
/// viewer holds it, the target's slot is empty at once, and a second click puts it back.
#[test]
#[ignore = "daily"]
fn a_click_in_a_player_view_moves_the_targets_items() {
    with_guests(|game| {
        game.lan.as_mut().unwrap().hub.guests.update(1, |g| {
            g.inventory[0] = Some(ItemStack::new("minecraft:stone", 8))
        });
        let window = {
            let host: &mut dyn ServerHost = game;
            host.open_player_view(
                12,
                13,
                PlayerViewKind::Inventory,
                Text::literal("view"),
                MenuReplace::CloseFirst,
            )
            .unwrap()
            .unwrap()
        };
        let hub = &game.lan.as_ref().unwrap().hub;
        // The hotbar's first slot is the view's slot 36.
        assert_eq!(
            hub.guests[0].native_menu[36].as_ref().map(|s| s.count),
            Some(8)
        );
        assert_eq!(hub.guests[0].menu.as_ref().unwrap().size, 45);
        game.lan_guest_packet(12, click(window, 36));
        let hub = &game.lan.as_ref().unwrap().hub;
        assert_eq!(hub.guests[0].carried.as_ref().map(|s| s.count), Some(8));
        assert_eq!(hub.guests[1].inventory[0], None);
        // The cursor goes into an empty slot of the target's main inventory (view slot 9).
        game.lan_guest_packet(12, click(window, 9));
        let hub = &game.lan.as_ref().unwrap().hub;
        assert_eq!(hub.guests[0].carried, None);
        assert_eq!(
            hub.guests[1].inventory[9].as_ref().map(|s| s.count),
            Some(8)
        );
        // The viewer's own inventory was never touched.
        assert!(hub.guests[0].inventory.iter().all(Option::is_none));
    });
}

/// The view shows what the target does meanwhile, and closes when the target leaves.
#[test]
#[ignore = "daily"]
fn a_player_view_follows_the_target_and_closes_when_they_leave() {
    with_guests(|game| {
        let opened = {
            let host: &mut dyn ServerHost = game;
            host.open_player_view(
                12,
                13,
                PlayerViewKind::EnderChest,
                Text::literal("ender"),
                MenuReplace::CloseFirst,
            )
        };
        assert!(matches!(opened, Ok(Some(_))));
        let hub = &mut game.lan.as_mut().unwrap().hub;
        assert_eq!(hub.guests[0].menu.as_ref().unwrap().size, 27);
        hub.guests.update(1, |g| {
            g.ender_items[3] = Some(ItemStack::new("minecraft:stone", 2))
        });
        hub.refresh_player_views();
        assert_eq!(
            hub.guests[0].native_menu[3].as_ref().map(|s| s.count),
            Some(2)
        );
        hub.guests.update(1, |g| g.placed = false);
        hub.refresh_player_views();
        assert!(hub.guests[0].menu.is_none());
    });
}

/// The owner of a view is the viewed player's storage, of a chest nobody's, and a view of one's
/// own ender chest is one's own.
#[test]
#[ignore = "daily"]
fn the_owner_of_a_menu_is_told() {
    with_guests(|game| {
        let host: &mut dyn ServerHost = game;
        let open = |host: &mut dyn ServerHost, target, kind| {
            host.open_player_view(
                12,
                target,
                kind,
                Text::literal("v"),
                MenuReplace::CloseFirst,
            )
        };
        assert_eq!(
            open(host, 12, PlayerViewKind::Inventory),
            Err(PlayerViewRefusal::OwnInventory)
        );
        assert_eq!(
            open(host, 99, PlayerViewKind::Inventory),
            Err(PlayerViewRefusal::NoTarget)
        );
        let window = open(host, 13, PlayerViewKind::Inventory).unwrap().unwrap();
        let menu = host.menu(12, window).unwrap();
        assert_eq!(
            menu.owner(host),
            Some(MenuOwner::Other {
                player: 13,
                kind: PlayerViewKind::Inventory,
            })
        );
        let window = open(host, 12, PlayerViewKind::EnderChest).unwrap().unwrap();
        let menu = host.menu(12, window).unwrap();
        assert_eq!(menu.owner(host), Some(MenuOwner::OwnEnderChest));
        let window = host
            .open_menu(
                12,
                3,
                Text::literal("chest"),
                Vec::new(),
                MenuReplace::CloseFirst,
            )
            .unwrap()
            .unwrap();
        let menu = host.menu(12, window).unwrap();
        assert_eq!(menu.owner(host), None);
    });
}

struct Heard(Arc<Mutex<Vec<(u128, i32, i32)>>>);
#[mod_api::__subscriptions]
impl Hooks for Heard {
    fn merchant_trade_selected(
        &self,
        _: &mut dyn ServerHost,
        event: &mut MerchantTradeSelectedEvent,
    ) {
        self.0
            .lock()
            .unwrap()
            .push((event.player, event.window, event.index));
    }
}

/// A trading screen with no villager opens with the title and offers, and the selection of an
/// offer is told with the window the open returned.
#[test]
#[ignore = "daily"]
fn a_mods_trading_screen_tells_the_selected_offer() {
    let heard = Arc::new(Mutex::new(Vec::new()));
    let mods = vec![ModEntry::new(
        "merchant_probe",
        Box::new(Heard(heard.clone())),
    )];
    with_mods(mods.into(), || {
        with_guests(|game| {
            let host: &mut dyn ServerHost = game;
            let player = host.player(12).unwrap();
            let window = player
                .open_merchant(
                    host,
                    Text::literal("shop"),
                    vec![
                        crate::game::api_values::test_snapshot(&offer(
                            "minecraft:wheat",
                            "minecraft:emerald",
                        )),
                        crate::game::api_values::test_snapshot(&offer(
                            "minecraft:coal",
                            "minecraft:diamond",
                        )),
                    ],
                )
                .unwrap()
                .unwrap();
            assert!(game.lan.as_ref().unwrap().play[&12].merchant.is_some());
            game.lan_guest_packet(
                12,
                Serverbound::SelectTrade(horizon_protocol::packets::play::SelectTrade { item: 1 }),
            );
            assert_eq!(*heard.lock().unwrap(), [(12, window, 1)]);
        });
    });
}

/// The extras view shows the target's cursor at 45 and crafting grid at 46 to 49, and a click
/// puts the viewer's cursor into either: the target's own fields change at once.
#[test]
#[ignore = "daily"]
fn the_extras_view_reaches_the_targets_cursor_and_crafting_grid() {
    with_guests(|game| {
        game.lan.as_mut().unwrap().hub.guests.update(1, |g| {
            g.carried = Some(ItemStack::new("minecraft:stone", 3));
            g.craft_grid[1] = Some(ItemStack::new("minecraft:oak_planks", 2));
        });
        let window = {
            let host: &mut dyn ServerHost = game;
            host.open_player_view_extras(
                12,
                13,
                PlayerViewExtras::CursorAndCrafting,
                Text::literal("view"),
                MenuReplace::CloseFirst,
            )
            .unwrap()
            .unwrap()
        };
        let hub = &game.lan.as_ref().unwrap().hub;
        assert_eq!(hub.guests[0].menu.as_ref().unwrap().size, 54);
        assert_eq!(
            hub.guests[0].native_menu[45].as_ref().map(|s| s.count),
            Some(3)
        );
        assert_eq!(
            hub.guests[0].native_menu[47].as_ref().map(|s| s.count),
            Some(2)
        );
        assert_eq!(hub.guests[0].native_menu[46], None);
        // The result shows at 50 and takes no click.
        assert!(hub.guests[0].menu.as_ref().unwrap().hidden.contains(&50));
        // Take the grid's planks, then put them in the grid's first slot.
        game.lan_guest_packet(12, click(window, 47));
        let hub = &game.lan.as_ref().unwrap().hub;
        assert_eq!(hub.guests[0].carried.as_ref().map(|s| s.count), Some(2));
        assert_eq!(hub.guests[1].craft_grid[1], None);
        game.lan_guest_packet(12, click(window, 46));
        let hub = &game.lan.as_ref().unwrap().hub;
        assert_eq!(
            hub.guests[1].craft_grid[0].as_ref().map(|s| s.count),
            Some(2)
        );
        // Swap the viewer's empty cursor with the target's: the stone moves to the viewer.
        game.lan_guest_packet(12, click(window, 45));
        let hub = &game.lan.as_ref().unwrap().hub;
        assert_eq!(hub.guests[0].carried.as_ref().map(|s| s.count), Some(3));
        assert_eq!(hub.guests[1].carried, None);
        // A view with the cursor only shows nothing in the grid's slots.
        let host: &mut dyn ServerHost = game;
        host.open_player_view_extras(
            12,
            13,
            PlayerViewExtras::Cursor,
            Text::literal("view"),
            MenuReplace::CloseFirst,
        )
        .unwrap()
        .unwrap();
        let hub = &game.lan.as_ref().unwrap().hub;
        assert_eq!(hub.guests[0].native_menu[46], None);
        assert!(hub.guests[0].menu.as_ref().unwrap().hidden.contains(&46));
        assert!(!hub.guests[0].menu.as_ref().unwrap().hidden.contains(&45));
    });
}

fn view_slot(game: &crate::game::Game<'_>, slot: usize) -> Option<ItemStack> {
    game.lan.as_ref().unwrap().hub.guests[0].native_menu[slot].clone()
}

/// The workstation view shows the own slots of the anvil the target has open at 46 and on, and a
/// click works the station as the viewer: the sword moves to the viewer's cursor, and back into
/// the anvil's second slot.
#[test]
#[ignore = "daily"]
fn the_workstation_view_reaches_the_targets_open_station() {
    with_guests(|game| {
        let sword = || ItemStack::new("minecraft:iron_sword", 1);
        let opened = game.lan_open_station_at(
            13,
            crate::game::stations::Kind::Anvil,
            [0, 64, 0],
            vec![Some(sword()), None],
        );
        assert!(matches!(opened, Some(Some(_))));
        let window = {
            let host: &mut dyn ServerHost = game;
            host.open_player_view_extras(
                12,
                13,
                PlayerViewExtras::Workstation,
                Text::literal("view"),
                MenuReplace::CloseFirst,
            )
            .unwrap()
            .unwrap()
        };
        assert_eq!(view_slot(game, 46), Some(sword()));
        assert!(
            game.lan.as_ref().unwrap().hub.guests[0]
                .menu
                .as_ref()
                .unwrap()
                .hidden
                .contains(&46)
        );
        game.lan_guest_packet(12, click(window, 46));
        let host = game.lan.as_ref().unwrap();
        assert_eq!(host.hub.guests[0].carried, Some(sword()));
        let station = host.menus[&13].station.as_ref().unwrap();
        assert_eq!(station.menu.slot(0), None);
        assert_eq!(view_slot(game, 46), None);
        game.lan_guest_packet(12, click(window, 47));
        let host = game.lan.as_ref().unwrap();
        assert_eq!(host.hub.guests[0].carried, None);
        let station = host.menus[&13].station.as_ref().unwrap();
        assert_eq!(station.menu.slot(1), Some(&sword()));
        assert_eq!(view_slot(game, 47), Some(sword()));
        // With the station closed the slots show nothing.
        game.lan_station_closed(13, None);
        game.lan_sync_station_views();
        game.lan.as_mut().unwrap().hub.refresh_player_views();
        assert_eq!(view_slot(game, 47), None);
    });
}

/// The grid's result at 50 is taken by the viewer: the product lands on their cursor and the
/// ingredients leave the target's grid.
#[test]
#[ignore = "daily"]
fn the_extras_view_takes_the_crafting_result() {
    with_guests(|game| {
        let planks = || Some(ItemStack::new("minecraft:oak_planks", 2));
        game.lan.as_mut().unwrap().hub.guests.update(1, |g| {
            g.craft_grid[0] = planks();
            g.craft_grid[2] = planks();
        });
        game.guest_craft_result(13);
        let window = {
            let host: &mut dyn ServerHost = game;
            host.open_player_view_extras(
                12,
                13,
                PlayerViewExtras::CursorAndCrafting,
                Text::literal("view"),
                MenuReplace::CloseFirst,
            )
            .unwrap()
            .unwrap()
        };
        assert_eq!(
            view_slot(game, 50).map(|s| (s.item.to_string(), s.count)),
            Some(("minecraft:stick".to_owned(), 4))
        );
        game.lan_guest_packet(12, click(window, 50));
        let hub = &game.lan.as_ref().unwrap().hub;
        assert_eq!(
            hub.guests[0]
                .carried
                .as_ref()
                .map(|s| (s.item.to_string(), s.count)),
            Some(("minecraft:stick".to_owned(), 4))
        );
        assert_eq!(
            hub.guests[1].craft_grid[0].as_ref().map(|s| s.count),
            Some(1)
        );
        assert_eq!(
            hub.guests[1].craft_grid[2].as_ref().map(|s| s.count),
            Some(1)
        );
    });
}

fn open_workstation_view(game: &mut crate::game::Game<'_>) -> i32 {
    let host: &mut dyn ServerHost = game;
    host.open_player_view_extras(
        12,
        13,
        PlayerViewExtras::Workstation,
        Text::literal("view"),
        MenuReplace::CloseFirst,
    )
    .unwrap()
    .unwrap()
}

fn raw_click(window: i32, slot: i16, button: i8, input: i32) -> Serverbound {
    Serverbound::ContainerClick(ContainerClick {
        container: window,
        state: 0,
        slot,
        button,
        input,
        changed: Vec::new(),
        carried: None,
    })
}

/// A furnace the target has open: its three slots show at 46 to 48, the output is taken by the
/// viewer's click and leaves the block entity's slot, the smelted input moves in by a click.
#[test]
#[ignore = "daily"]
fn the_workstation_view_reaches_the_targets_furnace() {
    use horizon_client::containers::{BlockEntity, Furnace, FurnaceKind};
    use horizon_client::lan::menu::Slots;
    with_guests(|game| {
        let pos = (1, 64, 1);
        let ore = || Some(ItemStack::new("minecraft:iron_ore", 3));
        let ingot = || Some(ItemStack::new("minecraft:iron_ingot", 2));
        game.world.block_entities.insert(
            pos,
            BlockEntity::Furnace(Furnace {
                kind: FurnaceKind::Furnace,
                items: [ore(), None, ingot()],
                lit_remaining: 0,
                lit_total: 0,
                cooking_timer: 0,
                cooking_total: 200,
                speed: 1.0,
                recipes_used: Default::default(),
            }),
        );
        game.lan.as_mut().unwrap().hub.open_container(
            13,
            "minecraft:furnace",
            horizon_core::nbt::Tag::String("furnace".into()),
            pos,
            Slots::Block(pos),
            vec![ore(), None, ingot()],
            None,
        );
        let window = open_workstation_view(game);
        assert_eq!(view_slot(game, 46).map(|s| s.count), Some(3));
        assert_eq!(view_slot(game, 48).map(|s| s.count), Some(2));
        game.lan_guest_packet(12, click(window, 48));
        let hub = &game.lan.as_ref().unwrap().hub;
        assert_eq!(hub.guests[0].carried.as_ref().map(|s| s.count), Some(2));
        let Some(BlockEntity::Furnace(f)) = game.world.block_entities.get(&pos) else {
            panic!("no furnace");
        };
        assert_eq!(f.items[2], None);
        assert_eq!(f.items[0].as_ref().map(|s| s.count), Some(3));
    });
}

/// A brewing stand's five slots show at 46 to 50 of the workstation view.
#[test]
#[ignore = "daily"]
fn the_workstation_view_reaches_the_targets_brewing_stand() {
    use horizon_client::{brewing::BrewingStand, containers::BlockEntity, lan::menu::Slots};
    with_guests(|game| {
        let pos = (1, 64, 1);
        let wart = || Some(ItemStack::new("minecraft:nether_wart", 2));
        let items = [None, None, None, wart(), None];
        game.world.block_entities.insert(
            pos,
            BlockEntity::Brewing(Box::new(BrewingStand {
                items: items.clone(),
                brew_time: 0,
                total_brew_time: 400,
                fuel: 0,
                total_fuel: 20,
                speed: 1.0,
                ingredient: None,
                last_bottles: None,
            })),
        );
        game.lan.as_mut().unwrap().hub.open_container(
            13,
            "minecraft:brewing_stand",
            horizon_core::nbt::Tag::String("brewing".into()),
            pos,
            Slots::Block(pos),
            items.to_vec(),
            None,
        );
        let window = open_workstation_view(game);
        assert_eq!(view_slot(game, 49).map(|s| s.count), Some(2));
        game.lan_guest_packet(12, click(window, 49));
        assert_eq!(
            game.lan.as_ref().unwrap().hub.guests[0]
                .carried
                .as_ref()
                .map(|s| s.count),
            Some(2)
        );
        let Some(BlockEntity::Brewing(b)) = game.world.block_entities.get(&pos) else {
            panic!("no brewing stand");
        };
        assert_eq!(b.items[3], None);
    });
}

/// A crafting table the target has open: its result and nine grid slots show at 46 to 53 and 5
/// and 6; a click puts the viewer's stack into the grid.
#[test]
#[ignore = "daily"]
fn the_workstation_view_reaches_the_targets_crafting_table() {
    with_guests(|game| {
        let table = game
            .pack
            .assets
            .registry
            .default_state("minecraft:crafting_table")
            .unwrap();
        game.world.chunks.insert(
            (0, 0),
            std::sync::Arc::new(horizon_client::chunk::Chunk::empty(0, 0)),
        );
        game.world.set(1, 64, 1, table).unwrap();
        game.lan_open_crafting_with(
            13,
            [1, 64, 1],
            vec![Some(ItemStack::new("minecraft:oak_planks", 2))],
        )
        .unwrap();
        let window = open_workstation_view(game);
        // Grid slot 1 is own slot 1, at view slot 47.
        assert_eq!(view_slot(game, 47).map(|s| s.count), Some(2));
        game.lan.as_mut().unwrap().hub.guests.update(0, |g| {
            g.carried = Some(ItemStack::new("minecraft:oak_planks", 2));
        });
        // Own slot 8, the grid's bottom-left cell, shows at slot 5.
        game.lan_guest_packet(12, click(window, 5));
        let host = game.lan.as_ref().unwrap();
        assert_eq!(host.hub.guests[0].carried, None);
        let (_, _, menu, _) = host.menus[&13].crafting.table.as_ref().unwrap();
        assert_eq!(menu.slot(8).map(|s| s.count), Some(2));
    });
}

/// A drag of the viewer's cursor across the anvil's two inputs splits it between them, and a
/// double click gathers what the cursor holds from the anvil's slots.
#[test]
#[ignore = "daily"]
fn drags_and_double_clicks_reach_the_targets_open_station() {
    with_guests(|game| {
        let stone = |n| ItemStack::new("minecraft:stone", n);
        let opened = game.lan_open_station_at(
            13,
            crate::game::stations::Kind::Anvil,
            [0, 64, 0],
            vec![None, None],
        );
        assert!(matches!(opened, Some(Some(_))));
        let window = open_workstation_view(game);
        game.lan.as_mut().unwrap().hub.guests.update(0, |g| {
            g.carried = Some(stone(4));
        });
        // Start, two slots, end: the left button's drag.
        game.lan_guest_packet(12, raw_click(window, -999, 0, 5));
        game.lan_guest_packet(12, raw_click(window, 46, 1, 5));
        game.lan_guest_packet(12, raw_click(window, 47, 1, 5));
        game.lan_guest_packet(12, raw_click(window, -999, 2, 5));
        let host = game.lan.as_ref().unwrap();
        let station = host.menus[&13].station.as_ref().unwrap();
        assert_eq!(station.menu.slot(0).map(|s| s.count), Some(2));
        assert_eq!(station.menu.slot(1).map(|s| s.count), Some(2));
        assert_eq!(host.hub.guests[0].carried, None);
        assert!(host.menus.get(&12).is_none_or(|m| !m.view_drag));
        // The cursor takes the first slot's stack; a double click on that now empty slot gathers
        // the other stack onto it (PICKUP_ALL acts on an empty clicked slot).
        game.lan_guest_packet(12, raw_click(window, 46, 0, 0));
        game.lan_guest_packet(12, raw_click(window, 46, 0, 6));
        let host = game.lan.as_ref().unwrap();
        assert_eq!(
            host.hub.guests[0].carried.as_ref().map(|s| s.count),
            Some(4)
        );
    });
}

/// A villager trade the target has open: its two payment slots and the result show at 46 to 48,
/// and a click takes the wheat out of the payment slot onto the viewer's cursor.
#[test]
#[ignore = "daily"]
fn the_workstation_view_reaches_the_targets_trade() {
    with_guests(|game| {
        let window = {
            let host: &mut dyn ServerHost = game;
            let target = host.player(13).unwrap();
            target
                .open_merchant(
                    host,
                    Text::literal("shop"),
                    vec![crate::game::api_values::test_snapshot(
                        &super::native_merchant_refs::tests::offer(
                            "minecraft:wheat",
                            "minecraft:emerald",
                        ),
                    )],
                )
                .unwrap()
                .unwrap()
        };
        let _ = window;
        let wheat = ItemStack::new("minecraft:wheat", 5);
        game.lan
            .as_mut()
            .unwrap()
            .play
            .get_mut(&13)
            .unwrap()
            .merchant
            .as_mut()
            .unwrap()
            .slots[0] = Some(wheat.clone());
        let view = open_workstation_view(game);
        assert_eq!(view_slot(game, 46), Some(wheat.clone()));
        game.lan_guest_packet(12, click(view, 46));
        let host = game.lan.as_ref().unwrap();
        assert_eq!(host.hub.guests[0].carried, Some(wheat));
        let gm = host.play[&13].merchant.as_ref().unwrap();
        assert_eq!(gm.slots[0], None);
    });
}
