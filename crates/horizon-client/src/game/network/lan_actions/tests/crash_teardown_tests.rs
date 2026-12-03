//! Crash teardown saves a player whose turn a panic interrupted with the world, both as the
//! panic left them: what that player moved between their inventory and the world since their
//! file was last written is in exactly one save, a deposit in the world's and a withdrawal in
//! theirs. The players leave first, as in any stop: what closing their menus throws out is in
//! the world's save. Each test counts the diamonds in the player's file, the chest and the
//! chunk's saved item entities after the restart.
use super::*;
use crate::game::native_guest_turn_tests::with_guests;
use horizon_core::nbt::Tag;
use std::sync::Arc;

const CHEST: (i32, i32, i32) = (4, 64, 5);

fn is_diamond(stack: &ItemStack) -> bool {
    &*stack.item == "minecraft:diamond"
}

/// Every diamond in the guests' inventories and in the chest.
fn diamonds(game: &Game<'_>) -> u32 {
    let host = game.lan.as_ref().unwrap();
    let held: u32 = (host.hub.guests.iter())
        .flat_map(|guest| guest.inventory.iter().flatten())
        .filter(|stack| is_diamond(stack))
        .map(|stack| stack.count)
        .sum();
    let chest = game
        .world
        .block_entities
        .get(&CHEST)
        .map(|entity| entity.contents());
    let chest = chest.into_iter().flatten().filter(is_diamond);
    held + chest.map(|stack| stack.count).sum::<u32>()
}

/// The diamonds the chunk's saved item entities hold.
fn thrown(game: &Game<'_>) -> u32 {
    fn count(tag: &Tag) -> u32 {
        let id = |tag: &Tag| match tag.get("id") {
            Some(Tag::String(id)) => id.to_string_lossy(),
            _ => String::new(),
        };
        match (tag, tag.get("count")) {
            (Tag::Compound(_), Some(Tag::Int(n))) if id(tag) == "minecraft:diamond" => *n as u32,
            (Tag::Compound(c), _) => c.values().map(count).sum(),
            (Tag::List(list), _) => list.iter().map(count).sum(),
            _ => 0,
        }
    }
    game.save.load_entities(0, 0).iter().map(count).sum()
}

/// The server's save, as a dedicated server makes it: the world and every placed player.
fn save(game: &mut Game<'_>) {
    use crate::game::execution_role::ExecutionRole;
    let role = std::mem::replace(
        &mut game.options.execution_role,
        ExecutionRole::DedicatedServer,
    );
    game.save_game().unwrap();
    game.options.execution_role = role;
}

/// The restart: guest 12 from their file, the chest from the chunk's save.
fn restart(game: &mut Game<'_>) {
    let hub = &mut game.lan.as_mut().unwrap().hub;
    hub.update_guest(12, |guest| {
        guest.placed = false;
        guest.inventory.fill(None);
    })
    .unwrap();
    game.lan_guest_joined(12, &[], [3.0, 64.0, 5.0]);
    let (registry, biomes) = (game.pack.assets.registry, game.res.biomes());
    let mut loaded = game.save.load(0, 0, registry, biomes).unwrap();
    game.world.block_entities.clear();
    game.world.install_chunk_block_entities(&mut loaded);
    game.world.chunks.insert((0, 0), Arc::new(loaded));
}

/// Guest 12's left click on `slot` of the open chest: a pickup, or with `input` 1 a
/// shift-click, which moves a stack between the chest and the inventory.
fn click(game: &mut Game<'_>, slot: i16, input: i32) {
    let guest = game.lan.as_ref().unwrap().hub.guest(12).unwrap();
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
    game.lan_guest_packet(12, play::Serverbound::ContainerClick(click));
}

/// The open chest's window slot for guest 12's first hotbar slot.
fn hotbar_slot(game: &Game<'_>) -> i16 {
    let guest = game.lan.as_ref().unwrap().hub.guest(12).unwrap();
    (guest.menu.as_ref().expect("the chest is open").size + 27) as i16
}

fn panic_in_a_turn_then_crash(game: &mut Game<'_>) {
    let panic = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        game.as_guest(12, |_| panic!("a bug in guest 12's turn"))
    }));
    assert!(panic.is_err());
    crash(game);
}

/// A crash's stop, in the order of any stop: the players leave and are saved, the world is
/// saved, and the closing connection saves the players again. Then the restart.
fn crash(game: &mut Game<'_>) {
    assert!(game.keep_interrupted_players().is_none());
    game.save_leaving_guests();
    save(game);
    game.save_leaving_guests();
    restart(game);
}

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
}

/// The panic is in the turn that threw the stack, after the throw.
#[test]
#[ignore = "daily"]
fn a_crash_in_the_turn_that_threw_a_stack_keeps_one_copy() {
    with_guests(|game| {
        world(game);
        assert!(game.run_command("item replace entity guest12 hotbar.0 with diamond 64"));
        save(game);
        let panic = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            game.as_guest(12, |game| {
                assert!(!game.drop_held(true));
                assert!(game.inventory[game.selected].is_none());
                panic!("a bug after the throw");
            })
        }));
        assert!(panic.is_err());
        crash(game);
        assert_eq!((diamonds(game), thrown(game)), (0, 64));
    });
}

/// A guest with a full inventory holds a stack on the cursor of an open chest: leaving, they
/// throw it out, before the world's save.
#[test]
#[ignore = "daily"]
fn a_crash_keeps_what_a_full_inventory_throws_off_the_cursor() {
    with_guests(|game| {
        world(game);
        let (x, y, z) = CHEST;
        let fill = format!("item replace block {x} {y} {z} container.0 with diamond 64");
        assert!(game.run_command(&fill));
        for slot in 0..36 {
            let dirt = format!("item replace entity guest12 container.{slot} with dirt 64");
            assert!(game.run_command(&dirt));
        }
        save(game);
        assert!(game.lan_open_container(12, CHEST));
        click(game, 0, 0);
        let carried = &game.lan.as_ref().unwrap().hub.guest(12).unwrap().carried;
        assert_eq!(carried.as_ref().map(|stack| stack.count), Some(64));
        crash(game);
        assert_eq!((diamonds(game), thrown(game)), (0, 64));
    });
}

#[test]
#[ignore = "daily"]
fn a_crash_in_a_players_turn_neither_duplicates_nor_loses_what_they_deposited() {
    with_guests(|game| {
        world(game);
        assert!(game.run_command("item replace entity guest12 hotbar.0 with diamond 64"));
        save(game);
        assert!(game.lan_open_container(12, CHEST));
        let slot = hotbar_slot(game);
        click(game, slot, 1);
        assert_eq!(diamonds(game), 64);
        panic_in_a_turn_then_crash(game);
        assert_eq!(
            diamonds(game),
            64,
            "the deposit is in the chest and in the file"
        );
    });
}

#[test]
#[ignore = "daily"]
fn a_crash_in_a_players_turn_neither_duplicates_nor_loses_what_they_withdrew() {
    with_guests(|game| {
        world(game);
        let (x, y, z) = CHEST;
        let fill = format!("item replace block {x} {y} {z} container.0 with diamond 64");
        assert!(game.run_command(&fill));
        save(game);
        assert!(game.lan_open_container(12, CHEST));
        click(game, 0, 1);
        assert_eq!(diamonds(game), 64);
        panic_in_a_turn_then_crash(game);
        assert_eq!(diamonds(game), 64, "the withdrawal is in neither save");
    });
}
