//! `TamableAnimal.isOrderedToSit` against `isInSittingPose`: the order is the
//! saved flag an interaction flips, the pose is bit 1 of `DATA_FLAGS_ID`,
//! which only `SitWhenOrderedToGoal` (once it can start: not in water, on the
//! ground) and a cat's chest/bed goals write, and which the models and the
//! metadata read.
use super::*;
use crate::mobs::sensor_scan_tests::kind;
use horizon_core::geometry::Vec3;
use std::sync::Arc;

fn pet(id: &str, species: Species, at: Vec3) -> Mob {
    let mut kind = kind();
    let k = Arc::make_mut(&mut kind);
    k.id = id.into();
    k.species = species;
    let mut m = Mob::new(1, kind, at, 0.0);
    m.extra.tame = true;
    m
}

/// `CatSitOnBlockGoal`: the cat on the chest it claimed is in the sitting
/// pose the renderer, the metadata and `ChestBlock` read, and the order alone
/// (a cat told to sit in water) is not that pose.
#[test]
#[ignore = "daily"]
fn a_cat_on_a_chest_is_in_the_sitting_pose() {
    use crate::mobs::world::with_built_test_world;
    let mut seen = None;
    if !with_built_test_world(
        &[],
        |world, registry| {
            for (cx, cz) in [(-1, -1), (-1, 0), (-1, 1), (0, -1), (0, 0), (0, 1)] {
                world
                    .chunks
                    .insert((cx, cz), Arc::new(crate::chunk::Chunk::empty(cx, cz)));
            }
            let stone = registry.default_state("minecraft:stone").unwrap();
            let chest = registry.default_state("minecraft:chest").unwrap();
            for x in -4..=4 {
                for z in -4..=4 {
                    world.set(x, 63, z, stone).unwrap();
                }
            }
            world.set(0, 64, 0, chest).unwrap();
        },
        |w, _| {
            let mut lr = crate::health::TestLevel::new(0);
            let mut events = Vec::new();
            let mut cx = Cx {
                w,
                level: &mut lr.level(),
                events: &mut events,
            };
            let mut m = pet("minecraft:cat", Species::Cat, Vec3::new(0.5, 65.0, 0.5));
            m.on_ground = true;
            let mut goal = CatSitOnBlock(super::super::goals::MoveToBlock::new(0.8, 8, 1));
            let found = goal.can_use(&mut m, &mut cx);
            goal.start(&mut m, &mut cx);
            let at_start = cat_sitting(&m);
            // Standing on the chest: the goal has reached its target.
            goal.tick(&mut m, &mut cx);
            let reached = cat_sitting(&m);
            goal.stop(&mut m, &mut cx);
            let after = cat_sitting(&m);
            seen = Some((found, at_start, reached, after));
        },
    ) {
        return;
    }
    assert_eq!(
        seen,
        Some((true, false, true, false)),
        "a cat sits on the chest it reached and stands when its goal stops"
    );
}

/// `Cat.registerGoals` strolls out of water one tick in 100000 (the ocelot's
/// `1.0000001E-5F`), not the default 1 in 1000.
#[test]
fn a_cats_stroll_is_one_tick_in_a_hundred_thousand() {
    assert_eq!(cat_stroll().water_avoiding, Some(1.000_000_1e-5));
}
