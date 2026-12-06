//! A remote server's stonecutter list (#21322): `ClientboundUpdateRecipesPacket`'s
//! choices, not this game's own recipes, are what the stonecutter lists.

use super::*;
use crate::{
    crafting::Ingredient,
    recipe_book::{PacketNames, ServerRecipeProperties},
    stations::{StationRecipes, Stonecutting},
};
use horizon_protocol::packets::recipes::{HolderSet, SlotDisplay, UpdateRecipes};

/// The connection's item ids.
const ITEMS: [&str; 6] = [
    "minecraft:stone",
    "minecraft:stone_bricks",
    "minecraft:oak_log",
    "minecraft:oak_fence",
    "minecraft:birch_log",
    "minecraft:oak_slab",
];

fn cut(input: &str, result: &str) -> Stonecutting {
    Stonecutting {
        id: String::new(),
        input: Ingredient::of(vec![format!("minecraft:{input}")]),
        result: stack(result, 1).unwrap(),
    }
}

/// An input only the server's recipes take lists them in the server's order,
/// each showing the server's result, and a button's index picks the result
/// the server numbers it with.
#[test]
fn a_servers_stonecutter_list_is_the_one_listed() {
    let item = |id: i32| {
        ITEMS
            .get(usize::try_from(id).ok()?)
            .map(|n| (*n).to_owned())
    };
    let mut properties = ServerRecipeProperties::default();
    properties.replace(UpdateRecipes {
        properties: Vec::new(),
        stonecutter: vec![
            (HolderSet::Items(vec![0]), SlotDisplay::Item(1)),
            (HolderSet::Items(vec![2]), SlotDisplay::Item(3)),
            (HolderSet::Items(vec![4]), SlotDisplay::Item(3)),
            (
                HolderSet::Items(vec![2]),
                SlotDisplay::ItemStack(horizon_protocol::item::Stack::new(5, 2)),
            ),
        ],
    });
    let table: Arc<[Stonecutting]> = PacketNames {
        item: &item,
        category: &|_| None,
        tag: &|_| Vec::new(),
    }
    .stonecutting(&properties.stonecutter, &|sent| {
        item(sent.item).map(|n| ItemStack::new(&n, sent.count as u32))
    })
    .into();
    bare_env(|env| {
        let env = Env {
            stonecutting: Some(&table),
            ..*env
        };
        let mut menu = Menu::new(Kind::Stonecutter);
        menu.set_slot(&env, 0, stack("oak_log", 1));
        assert_eq!(menu.stone.recipes, [1, 3]);
        let shown: Vec<_> = menu
            .stone
            .recipes
            .iter()
            .map(|&r| {
                (
                    &*env.stonecutting()[r].result.item,
                    env.stonecutting()[r].result.count,
                )
            })
            .collect();
        assert_eq!(
            shown,
            [("minecraft:oak_fence", 1), ("minecraft:oak_slab", 2)]
        );
        assert!(menu.button(&env, 1));
        assert_eq!(menu.slot(1), stack("oak_slab", 2).as_ref());
    });
}

/// Without a server's list (a client of its own world, or before the first
/// packet) the game's own recipes are listed, as before.
#[test]
fn without_a_servers_list_the_stonecutter_lists_the_games_recipes() {
    bare_env(|env| {
        let mut local = StationRecipes::default();
        local.stonecutting.push(cut("oak_log", "oak_fence"));
        let env = Env {
            station_recipes: &local,
            ..*env
        };
        let mut menu = Menu::new(Kind::Stonecutter);
        menu.set_slot(&env, 0, stack("oak_log", 1));
        assert_eq!(menu.stone.recipes, [0]);
        assert!(menu.button(&env, 0));
        assert_eq!(menu.slot(1), stack("oak_fence", 1).as_ref());
    });
}

/// A server's empty list is its answer: the game's own recipes stay out.
#[test]
fn a_servers_empty_stonecutter_list_lists_nothing() {
    bare_env(|env| {
        let mut local = StationRecipes::default();
        local.stonecutting.push(cut("oak_log", "oak_fence"));
        let env = Env {
            station_recipes: &local,
            stonecutting: Some(&Arc::from([])),
            ..*env
        };
        let mut menu = Menu::new(Kind::Stonecutter);
        menu.set_slot(&env, 0, stack("oak_log", 1));
        assert!(menu.stone.recipes.is_empty());
        assert!(menu.button(&env, 0));
        assert_eq!(menu.slot(1), None);
    });
}

fn server_list(choices: &[(&str, &str)]) -> Arc<[Stonecutting]> {
    choices
        .iter()
        .map(|(input, result)| cut(input, result))
        .collect()
}

/// A recipe update while the menu is open (#21322): the server's own menu
/// keeps the list it made until its input changes, so the client's grid,
/// its result and the button index it sends keep following that list; a new
/// input lists from the new one.
#[test]
fn an_open_stonecutter_keeps_its_list_until_the_input_changes() {
    let before = server_list(&[("oak_log", "oak_fence"), ("oak_log", "oak_slab")]);
    let after = server_list(&[
        ("oak_log", "oak_stairs"),
        ("birch_log", "birch_fence"),
        ("oak_log", "oak_button"),
        ("oak_log", "oak_fence"),
    ]);
    bare_env(|env| {
        let local = &env.station_recipes.stonecutting;
        let listed_from = |stonecutting| Env {
            stonecutting: Some(stonecutting),
            ..*env
        };
        let (env_before, env_after) = (listed_from(&before), listed_from(&after));
        let mut menu = Menu::new(Kind::Stonecutter);
        menu.set_slot(&env_before, 0, stack("oak_log", 2));
        let grid = |menu: &Menu| -> Vec<String> {
            (0..menu.stone.recipes.len())
                .filter_map(|i| menu.stone.recipe(local, i))
                .map(|r| r.result.item.to_string())
                .collect()
        };
        assert_eq!(grid(&menu), ["minecraft:oak_fence", "minecraft:oak_slab"]);
        // The update arrives; the open menu's next click runs with it.
        assert!(menu.button(&env_after, 1));
        assert_eq!(grid(&menu), ["minecraft:oak_fence", "minecraft:oak_slab"]);
        assert_eq!(menu.slot(1), stack("oak_slab", 1).as_ref());
        // A new input lists from the update.
        menu.set_slot(&env_after, 0, stack("birch_log", 1));
        menu.set_slot(&env_after, 0, stack("oak_log", 2));
        assert_eq!(
            grid(&menu),
            [
                "minecraft:oak_stairs",
                "minecraft:oak_button",
                "minecraft:oak_fence"
            ]
        );
        assert!(menu.button(&env_after, 1));
        assert_eq!(menu.slot(1), stack("oak_button", 1).as_ref());
    });
}

/// A recipe whose input tests more than its items (a damaged sword only)
/// ahead of a plain one: the packet sends both as the sword, so the server's
/// menu numbers both for any sword, as the client does, and the recipe's
/// own test only decides whether it makes a result (#21322).
#[test]
fn a_component_tested_input_is_numbered_by_its_items() {
    let items = Items::for_tests(Default::default());
    let damaged = Ingredient::parse(
        &serde_json::json!({"type":"neoforge:components","items":"minecraft:diamond_sword","components":{"minecraft:damage":5}}),
        &items,
    )
    .unwrap();
    let mut server = StationRecipes::default();
    server.stonecutting.push(Stonecutting {
        id: "test:damaged".into(),
        input: damaged,
        result: stack("diamond", 1).unwrap(),
    });
    server.stonecutting.push(cut("diamond_sword", "stick"));
    // What a client builds from the packet: both inputs as the sword's id.
    let client = server_list(&[("diamond_sword", "diamond"), ("diamond_sword", "stick")]);
    bare_env(|env| {
        let server_env = Env {
            station_recipes: &server,
            ..*env
        };
        let client_env = Env {
            stonecutting: Some(&client),
            ..*env
        };
        let sword = stack("diamond_sword", 1);
        let (mut on_server, mut on_client) =
            (Menu::new(Kind::Stonecutter), Menu::new(Kind::Stonecutter));
        on_server.set_slot(&server_env, 0, sword.clone());
        on_client.set_slot(&client_env, 0, sword);
        assert_eq!(on_server.stone.recipes, on_client.stone.recipes);
        assert!(on_server.button(&server_env, 1));
        assert_eq!(on_server.slot(1), stack("stick", 1).as_ref());
        // The undamaged sword fails the first recipe's test: no result.
        assert!(on_server.button(&server_env, 0));
        assert_eq!(on_server.slot(1), None);
    });
}
