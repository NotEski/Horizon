//! Crash teardown through the server's real stop (`run_server_lifecycle`), with the panic in the
//! tick or in a player's turn, as a crash has it. Every player is saved before the world, from the
//! same moment, and no player after it: what a player moved between their inventory and the world
//! is in exactly one save. Each test checks that its clicks took effect, then counts the diamonds
//! on disk after the stop: in guest 12's file, in the chest and in the chunk's item entities.
use super::*;
use crate::game::dedicated::TEST_CRASH_FIXTURE;
use crate::game::execution_role::ExecutionRole;
use crate::game::native_guest_turn_tests::with_guests;
use horizon_core::nbt::Tag;
use mod_api::{Hooks, ModEntry, ServerHost};
use mod_platform::testing::with_mods;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

const CHEST: (i32, i32, i32) = (4, 64, 5);
const GUEST: u32 = 12;

fn is_diamond(stack: &ItemStack) -> bool {
    &*stack.item == "minecraft:diamond"
}

/// The diamonds a saved compound holds, at any depth.
fn diamonds_in(tag: &Tag) -> u32 {
    let id = |tag: &Tag| match tag.get("id") {
        Some(Tag::String(id)) => id.to_string_lossy(),
        _ => String::new(),
    };
    match (tag, tag.get("count")) {
        (Tag::Compound(_), Some(Tag::Int(n))) if id(tag) == "minecraft:diamond" => *n as u32,
        (Tag::Compound(c), _) => c.values().map(diamonds_in).sum(),
        (Tag::List(list), _) => list.iter().map(diamonds_in).sum(),
        _ => 0,
    }
}

/// The diamonds on disk: in guest 12's file, in the chest (the chunk's save) and in the chunk's
/// saved item entities, read through a storage opened afresh, which has no pending writes.
fn on_disk(game: &Game<'_>) -> (u32, u32, u32) {
    let file = horizon_client::lan::playerdata::path(&game.world_root, u128::from(GUEST));
    let player = horizon_client::save::read_dat(&file).map_or(0, |tag| diamonds_in(&tag));
    let save = horizon_client::save::SaveDir::new(game.save.root.clone(), game.save.shape);
    let chunk = save
        .raw_chunk(0, 0)
        .map_or(0, |chunk| diamonds_in(&chunk.tag));
    let thrown = save.load_entities(0, 0).iter().map(diamonds_in).sum();
    (player, chunk, thrown)
}

/// The diamonds guest 12 has, in the inventory and on the cursor, and those in the chest.
fn live(game: &Game<'_>) -> (u32, u32) {
    let guest = game.lan.as_ref().unwrap().hub.guest(GUEST).unwrap();
    let held = (guest.inventory.iter().flatten())
        .chain(guest.carried.as_ref())
        .filter(|stack| is_diamond(stack))
        .map(|stack| stack.count)
        .sum();
    let chest = game
        .world
        .block_entities
        .get(&CHEST)
        .map(|entity| entity.contents());
    let chest = chest.into_iter().flatten().filter(is_diamond);
    (held, chest.map(|stack| stack.count).sum())
}

/// A dedicated server's world with a chest, its storage owned, so its stop saves.
fn world(game: &mut Game<'_>) {
    game.build_registries();
    game.set_allow_commands(true);
    game.world
        .chunks
        .insert((0, 0), Arc::new(horizon_client::chunk::Chunk::empty(0, 0)));
    game.block_ticks
        .add_empty_chunk(horizon_core::position::BlockPos::new(0, 0, 0).chunk())
        .unwrap();
    assert!(game.run_command("fill 0 63 0 15 63 15 stone"));
    let (x, y, z) = CHEST;
    assert!(game.run_command(&format!("setblock {x} {y} {z} chest")));
    game.world_root = game.save.root.clone();
    game.options.execution_role = ExecutionRole::DedicatedServer;
    game.session_lock = Some(horizon_client::save::SessionLock::acquire(&game.world_root).unwrap());
    game.world_adopted = true;
}

fn fill_chest(game: &mut Game<'_>) {
    let (x, y, z) = CHEST;
    let fill = format!("item replace block {x} {y} {z} container.0 with diamond 64");
    assert!(game.run_command(&fill));
}

/// The server's run ends in `crash`, which panics, and its real stop follows. Returns the run's
/// error.
fn crash(game: &mut Game<'_>, crash: impl FnOnce(&mut Game<'_>)) -> String {
    let result = game.run_server_lifecycle(true, |game, began| {
        *began = true;
        crash(game);
        Ok(())
    });
    assert!(game.lan.is_none(), "the stop sent the players away");
    assert!(!game.world_adopted, "the stop finished");
    result.unwrap_err().to_string()
}

fn panic_in_a_turn(game: &mut Game<'_>) {
    game.as_guest(GUEST, |_| panic!("a bug in guest 12's turn"));
}

/// Guest 12's left click on `slot` of the open chest: a pickup, or with `input` 1 a
/// shift-click, which moves a stack between the chest and the inventory.
fn click(game: &mut Game<'_>, slot: i16, input: i32) {
    click_as(game, GUEST, slot, input);
}

fn click_as(game: &mut Game<'_>, conn: u32, slot: i16, input: i32) {
    let guest = game.lan.as_ref().unwrap().hub.guest(conn).unwrap();
    let menu = guest.menu.as_ref().expect("the chest is open");
    let click = play::ContainerClick {
        container: menu.window,
        state: menu.state,
        slot,
        button: 0,
        input,
        changed: vec![],
        carried: None,
    };
    game.lan_guest_packet(conn, play::Serverbound::ContainerClick(click));
}

/// The open chest's window slot for guest 12's first hotbar slot.
fn hotbar_slot(game: &Game<'_>) -> i16 {
    let guest = game.lan.as_ref().unwrap().hub.guest(GUEST).unwrap();
    (guest.menu.as_ref().expect("the chest is open").size + 27) as i16
}

/// Guest 12, with a full inventory, holds the chest's diamonds on the cursor.
fn full_inventory_with_a_stack_on_the_cursor(game: &mut Game<'_>) {
    fill_chest(game);
    for slot in 0..36 {
        let dirt = format!("item replace entity guest12 container.{slot} with dirt 64");
        assert!(game.run_command(&dirt));
    }
    game.save_game().unwrap();
    assert!(game.lan_open_container(GUEST, CHEST));
    click(game, 0, 0);
    assert_eq!(live(game), (64, 0), "the stack is on the cursor");
}

/// The panic is in the turn that threw the stack, after the throw.
#[test]
#[ignore = "daily"]
fn a_crash_in_the_turn_that_threw_a_stack_keeps_one_copy() {
    with_guests(|game| {
        world(game);
        assert!(game.run_command("item replace entity guest12 hotbar.0 with diamond 64"));
        game.save_game().unwrap();
        assert_eq!(on_disk(game), (64, 0, 0));
        crash(game, |game| {
            game.as_guest(GUEST, |game| {
                assert!(!game.drop_held(true));
                assert!(
                    game.inventory[game.selected].is_none(),
                    "the stack is thrown"
                );
                panic!("a bug after the throw");
            });
        });
        assert_eq!(on_disk(game), (0, 0, 64));
    });
}

/// Leaving, a guest with a full inventory throws out what is on the cursor of an open chest,
/// before the world's save.
#[test]
#[ignore = "daily"]
fn a_crash_keeps_what_a_full_inventory_throws_off_the_cursor() {
    with_guests(|game| {
        world(game);
        full_inventory_with_a_stack_on_the_cursor(game);
        crash(game, |_| panic!("a bug in the tick"));
        assert_eq!(on_disk(game), (0, 0, 64));
    });
}

/// The stop panics too, in guest 12's turn as it closes their chest: the players are still
/// saved before the world, so the stack thrown off the cursor is in the world's save.
#[test]
#[ignore = "daily"]
fn a_second_panic_in_the_stop_still_saves_the_players_before_the_world() {
    with_guests(|game| {
        world(game);
        full_inventory_with_a_stack_on_the_cursor(game);
        TEST_CRASH_FIXTURE.with(|fixture| fixture.set(Some(("guest", 2))));
        let error = crash(game, |game| {
            game.as_guest(GUEST, |_| ());
        });
        let left = TEST_CRASH_FIXTURE.with(|fixture| fixture.replace(None));
        assert_eq!(left, Some(("guest", 0)), "the stop panicked too");
        assert_eq!(error, "the server thread panicked: crash fixture at guest");
        assert_eq!(on_disk(game), (0, 0, 64));
    });
}

/// The stop panics in a player's turn as it closes their chest, and the stop's fallback again: the
/// other players still leave and are saved before the world, here guest 13 with a full inventory
/// and a stack on the cursor.
#[test]
#[ignore = "daily"]
fn a_panic_for_one_leaving_player_still_saves_the_others_before_the_world() {
    with_guests(|game| {
        world(game);
        fill_chest(game);
        for slot in 0..36 {
            let dirt = format!("item replace entity guest13 container.{slot} with dirt 64");
            assert!(game.run_command(&dirt));
        }
        game.save_game().unwrap();
        assert!(game.lan_open_container(GUEST, CHEST));
        assert!(game.lan_open_container(13, CHEST));
        click_as(game, 13, 0, 0);
        let carried = &game.lan.as_ref().unwrap().hub.guest(13).unwrap().carried;
        assert_eq!(carried.as_ref().map(|stack| stack.count), Some(64));
        TEST_CRASH_FIXTURE.with(|fixture| fixture.set(Some(("guest", 3))));
        crash(game, |game| {
            game.as_guest(GUEST, |_| ());
        });
        let left = TEST_CRASH_FIXTURE.with(|fixture| fixture.replace(None));
        assert_eq!(
            left,
            Some(("guest", 0)),
            "the stop and its fallback panicked too"
        );
        assert_eq!(
            on_disk(game).2,
            64,
            "guest 13's stack is in the world's save"
        );
    });
}

#[test]
#[ignore = "daily"]
fn a_crash_in_a_players_turn_neither_duplicates_nor_loses_what_they_deposited() {
    with_guests(|game| {
        world(game);
        assert!(game.run_command("item replace entity guest12 hotbar.0 with diamond 64"));
        game.save_game().unwrap();
        assert!(game.lan_open_container(GUEST, CHEST));
        let slot = hotbar_slot(game);
        click(game, slot, 1);
        assert_eq!(live(game), (0, 64), "the deposit");
        crash(game, panic_in_a_turn);
        assert_eq!(on_disk(game), (0, 64, 0));
    });
}

#[test]
#[ignore = "daily"]
fn a_crash_in_a_players_turn_neither_duplicates_nor_loses_what_they_withdrew() {
    with_guests(|game| {
        world(game);
        fill_chest(game);
        game.save_game().unwrap();
        assert!(game.lan_open_container(GUEST, CHEST));
        click(game, 0, 1);
        assert_eq!(live(game), (64, 0), "the withdrawal");
        crash(game, panic_in_a_turn);
        assert_eq!(on_disk(game), (64, 0, 0));
    });
}

/// A native command that panics.
struct Boom;

#[mod_api::__subscriptions]
impl Hooks for Boom {
    fn register_commands(
        &self,
        _: &mut dyn ServerHost,
        event: &mut mod_api::RegisterCommandsEvent<'_>,
    ) {
        event.commands.push(mod_api::Command::new("boom"));
    }

    fn run_mod_command(
        &self,
        _: &mut dyn ServerHost,
        _: &mut mod_api::RunModCommandEvent<'_>,
    ) -> mod_api::Flow {
        panic!("a bug in a mod's command");
    }
}

/// A panic in a guest's command, a turn opened without `as_guest`, still puts the swap back:
/// the guest is saved with the world.
#[test]
#[ignore = "daily"]
fn a_panic_in_a_players_command_puts_their_record_back() {
    let boom = vec![ModEntry::new("boom", Box::new(Boom))];
    with_mods(boom.into(), || {
        with_guests(|game| {
            world(game);
            game.register_native_commands();
            game.save_game().unwrap();
            assert!(game.run_command("item replace entity guest12 hotbar.0 with diamond 64"));
            let command = GuestCommand {
                conn: GUEST,
                command: "boom".into(),
                permission: 4,
                integrated: false,
                quiet: false,
            };
            let panic = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                game.run_guest_command_told(command)
            }));
            assert!(panic.is_err(), "the command panicked");
            assert!(game.lan_guest_swaps.is_empty(), "the swap is back");
            assert_eq!(live(game), (64, 0));
            crash(game, |_| panic!("a bug in the tick"));
            assert_eq!(on_disk(game), (64, 0, 0));
        });
    });
}

/// A panic while the network tick has the hub out of the game puts it back: the players are
/// saved with the world.
#[test]
#[ignore = "daily"]
fn a_crash_while_the_hub_reads_the_connections_still_saves_the_players() {
    with_guests(|game| {
        world(game);
        game.save_game().unwrap();
        assert!(game.run_command("item replace entity guest12 hotbar.0 with diamond 64"));
        TEST_CRASH_FIXTURE.with(|fixture| fixture.set(Some(("hub", 1))));
        crash(game, |game| game.tick_lan_packets());
        let left = TEST_CRASH_FIXTURE.with(|fixture| fixture.replace(None));
        assert_eq!(left, Some(("hub", 0)), "the network tick panicked");
        assert_eq!(on_disk(game), (64, 0, 0));
    });
}

/// The limit (`keep_interrupted_players`): a hub lost to a panic leaves every player their last
/// saved file, while the world is saved newer.
#[test]
#[ignore = "daily"]
fn a_crash_that_loses_the_hub_keeps_the_players_last_files() {
    with_guests(|game| {
        world(game);
        assert!(game.run_command("item replace entity guest12 hotbar.0 with diamond 64"));
        game.save_game().unwrap();
        // The diamonds go into the chest after the player's last save.
        assert!(game.run_command("item replace entity guest12 hotbar.0 with air"));
        fill_chest(game);
        crash(game, |game| {
            let _lost = game.lan.take();
            panic!("a bug with the hub out of the game");
        });
        assert_eq!(
            on_disk(game),
            (64, 64, 0),
            "the file as last saved, the chest newer"
        );
    });
}

/// The stop's saves in order: `level` for a level's, `player N` for player N's file. With
/// `panic_for_13`, guest 13's save callback panics.
struct SaveOrder {
    events: Arc<Mutex<Vec<String>>>,
    panic_for_13: bool,
}

#[mod_api::__subscriptions]
impl Hooks for SaveOrder {
    fn level_save(&self, _: &mut dyn ServerHost, _: &mut mod_api::LevelSaveEvent<'_>) {
        self.events.lock().unwrap().push("level".into());
    }

    fn player_save_to_file(
        &self,
        _: &mut dyn ServerHost,
        event: &mut mod_api::PlayerSaveToFileEvent<'_>,
    ) {
        self.events
            .lock()
            .unwrap()
            .push(format!("player {}", event.player));
        if self.panic_for_13 && event.player == 13 {
            panic!("a bug in guest 13's save callback");
        }
    }
}

/// The stop of a server with guests 12 and 13 (on an integrated one, 12 owns the world), with
/// `SaveOrder` listening. Returns the run's result and the saves.
fn stop_with_save_order(dedicated: bool, panic_for_13: bool) -> (Result<(), String>, Vec<String>) {
    let events = Arc::new(Mutex::new(Vec::new()));
    let probe = SaveOrder {
        events: events.clone(),
        panic_for_13,
    };
    let mut result = Ok(());
    with_mods(vec![ModEntry::new("probe", Box::new(probe))].into(), || {
        with_guests(|game| {
            world(game);
            if !dedicated {
                game.options.execution_role = ExecutionRole::IntegratedServer;
                let owner = crate::game::lan::Owner {
                    uuid: u128::from(GUEST),
                    saved: None,
                };
                game.lan.as_mut().unwrap().owner = Some(owner);
            }
            let run = game.run_server_lifecycle(dedicated, |_, began| {
                *began = true;
                Ok(())
            });
            result = run.map_err(|error| error.to_string());
        });
    });
    let events = events.lock().unwrap().clone();
    (result, events)
}

/// Every player file the stop wrote, and that none followed the first level's save.
fn players_before_the_levels(events: &[String]) -> Vec<&str> {
    let levels = events.iter().position(|e| e == "level");
    let (before, after) = events.split_at(levels.expect("the levels were saved"));
    assert!(
        !after.iter().any(|e| e.starts_with("player")),
        "a player's file after the world's: {events:?}"
    );
    let mut players: Vec<&str> = before.iter().map(String::as_str).collect();
    players.sort();
    players
}

/// A stop writes each player's file once, before the world's levels and none after them: the
/// world's save neither enqueues a dedicated server's guests again nor writes an integrated
/// server's owner again.
#[test]
#[ignore = "daily"]
fn a_stop_writes_each_player_once_before_the_world() {
    for dedicated in [true, false] {
        let (result, events) = stop_with_save_order(dedicated, false);
        result.unwrap();
        assert_eq!(
            players_before_the_levels(&events),
            ["player 12", "player 13"],
            "{dedicated}"
        );
    }
}

/// Guest 13's save callback panics in the stop, after their file is written: the stop's fallback
/// saves no player again, so each file and its callback are written and heard once.
#[test]
#[ignore = "daily"]
fn the_stops_fallback_saves_no_player_the_stop_saved() {
    for dedicated in [true, false] {
        let (result, events) = stop_with_save_order(dedicated, true);
        assert_eq!(
            result.unwrap_err(),
            "the server shutdown panicked: a bug in guest 13's save callback",
            "{dedicated}"
        );
        assert_eq!(
            players_before_the_levels(&events),
            ["player 12", "player 13"],
            "{dedicated}"
        );
    }
}

/// Arms the `leave` crash point when the stop awards the leave-game statistic, the step just
/// before the players' menus close: the next turn to end, the close of guest 12's chest, panics.
struct ArmLeaveAtTheLeaveStat;

#[mod_api::__subscriptions]
impl Hooks for ArmLeaveAtTheLeaveStat {
    fn player_stat_award(
        &self,
        _: &mut dyn ServerHost,
        event: &mut mod_api::PlayerStatAwardEvent<'_>,
    ) -> mod_api::Flow {
        if *event.stat == "minecraft:leave_game" {
            TEST_CRASH_FIXTURE.with(|fixture| {
                if fixture.get().is_none() {
                    fixture.set(Some(("leave", 1)));
                }
            });
        }
        mod_api::Flow::Continue
    }
}

/// The turn that closes guest 12's chest in a crash's stop panics as it ends, before the guest's
/// inventory is back in their record: guest 12 is unplaced at once and keeps their last file,
/// not one written from the state the panic left in their record.
#[test]
#[ignore = "daily"]
fn a_panic_ending_a_close_turn_keeps_the_players_last_file() {
    let arm = ModEntry::new("arm", Box::new(ArmLeaveAtTheLeaveStat));
    with_mods(vec![arm].into(), || {
        with_guests(|game| {
            world(game);
            assert!(game.run_command("item replace entity guest12 hotbar.0 with diamond 64"));
            game.save_game().unwrap();
            assert_eq!(on_disk(game), (64, 0, 0));
            assert!(game.lan_open_container(GUEST, CHEST));
            crash(game, |_| panic!("a bug in the tick"));
            let left = TEST_CRASH_FIXTURE.with(|fixture| fixture.replace(None));
            assert_eq!(left, Some(("leave", 0)), "the close's turn panicked");
            assert_eq!(on_disk(game), (64, 0, 0), "guest 12's last file");
        });
    });
}

/// Deletes guest 12's file in `world_saved`, once `file` names it: any later player save writes
/// it again.
struct DeleteOnWorldSaved {
    file: Arc<Mutex<Option<PathBuf>>>,
    existed: Arc<AtomicBool>,
}

#[mod_api::__subscriptions]
impl Hooks for DeleteOnWorldSaved {
    fn world_saved(&self, _: &mut dyn ServerHost, _: &mut mod_api::WorldSavedEvent) {
        if let Some(file) = self.file.lock().unwrap().as_ref() {
            self.existed.store(file.exists(), Ordering::Relaxed);
            std::fs::remove_file(file).unwrap();
        }
    }
}

/// A stop saves the players before the world and none after it: `world_saved` runs after the
/// last player save, on a dedicated and an integrated server.
#[test]
#[ignore = "daily"]
fn a_stop_saves_no_player_after_the_world() {
    for dedicated in [true, false] {
        let file = Arc::new(Mutex::new(None));
        let existed = Arc::new(AtomicBool::new(false));
        let probe = DeleteOnWorldSaved {
            file: file.clone(),
            existed: existed.clone(),
        };
        with_mods(vec![ModEntry::new("probe", Box::new(probe))].into(), || {
            with_guests(|game| {
                world(game);
                if !dedicated {
                    game.options.execution_role = ExecutionRole::IntegratedServer;
                }
                let path = horizon_client::lan::playerdata::path(&game.world_root, 12);
                *file.lock().unwrap() = Some(path.clone());
                let result = game.run_server_lifecycle(dedicated, |_, began| {
                    *began = true;
                    Ok(())
                });
                result.unwrap();
                assert!(
                    existed.load(Ordering::Relaxed),
                    "{dedicated}: saved before the world"
                );
                assert!(!path.exists(), "{dedicated}: saved again after the world");
            });
        });
    }
}
