//! Filled buckets and cauldrons count as "Times Used": `BucketItem.use`
//! awards `Stats.ITEM_USED` once a filled bucket emptied into the world, and
//! `CauldronInteractions`' bucket and bottle interactions award it next to
//! their own cauldron statistic (washing a shulker box does not).
use super::*;
use crate::game::{Hit, game_tests::tests::server_game};
use horizon_client::items::ItemStack;

const POS: [i32; 3] = [2, 4, 3];

/// A local server game with `state` at `POS`, holding `held`, the click
/// forced onto the block's top.
fn cauldron_game<'a>(
    resources: &'a mut Option<std::sync::Arc<crate::game::Resources>>,
    state: &str,
    level: Option<u8>,
    held: ItemStack,
) -> Game<'a> {
    let mut game = server_game(resources);
    game.creative = false;
    game.player = Some(
        horizon_client::motion::PlayerMotion::new(
            game.motion,
            horizon_core::geometry::Vec3::new(2.5, 4.0, 2.5),
        )
        .unwrap(),
    );
    let block = game
        .pack
        .assets
        .registry
        .resolve(&horizon_world::chunk::BlockState {
            name: state.to_owned(),
            properties: level
                .map(|level| ("level".to_owned(), level.to_string()))
                .into_iter()
                .collect(),
        })
        .unwrap();
    game.world.set(POS[0], POS[1], POS[2], block).unwrap();
    *game.held_mut() = Some(held);
    game.forced_hit = Some(Hit {
        pos: POS,
        inside: false,
        face: [0, 1, 0],
        point: [
            f64::from(POS[0]) + 0.5,
            f64::from(POS[1]) + 1.0,
            f64::from(POS[2]) + 0.5,
        ],
    });
    game
}

/// The held item's id.
fn hand<'a>(game: &'a Game<'_>) -> &'a str {
    game.held().map_or("", |stack| &stack.item)
}

/// `WATER.put(GLASS_BOTTLE, ...)`: the bottle counts as used too.
#[test]
#[ignore = "daily"]
fn a_glass_bottle_used_on_a_cauldron_counts_as_used() {
    let mut resources = None;
    let mut game = cauldron_game(
        &mut resources,
        "minecraft:water_cauldron",
        Some(3),
        ItemStack::new("minecraft:glass_bottle", 1),
    );
    let hit = game.forced_hit.unwrap();
    assert!(game.use_hand(Some(&hit)).unwrap(), "the cauldron takes it");
    assert_eq!(hand(&game), "minecraft:potion", "the bottle filled");
    assert_eq!(game.stats.get("custom", "minecraft:use_cauldron"), 1);
    assert_eq!(game.stats.get("used", "minecraft:glass_bottle"), 1);
}

/// `EMPTY.put(POTION, ...)`: a water potion counts as used too.
#[test]
#[ignore = "daily"]
fn a_water_potion_used_on_a_cauldron_counts_as_used() {
    let mut resources = None;
    let mut game = cauldron_game(
        &mut resources,
        "minecraft:cauldron",
        None,
        ItemStack::new("minecraft:potion", 1).with_potion("minecraft:water"),
    );
    let hit = game.forced_hit.unwrap();
    assert!(game.use_hand(Some(&hit)).unwrap(), "the cauldron takes it");
    assert_eq!(hand(&game), "minecraft:glass_bottle", "the potion emptied");
    assert_eq!(game.stats.get("custom", "minecraft:use_cauldron"), 1);
    assert_eq!(game.stats.get("used", "minecraft:potion"), 1);
}
