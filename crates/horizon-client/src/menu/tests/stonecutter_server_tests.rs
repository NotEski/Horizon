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
    let table = PacketNames {
        item: &item,
        category: &|_| None,
        tag: &|_| Vec::new(),
    }
    .stonecutting(&properties.stonecutter);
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
            stonecutting: Some(&[]),
            ..*env
        };
        let mut menu = Menu::new(Kind::Stonecutter);
        menu.set_slot(&env, 0, stack("oak_log", 1));
        assert!(menu.stone.recipes.is_empty());
        assert!(menu.button(&env, 0));
        assert_eq!(menu.slot(1), None);
    });
}
