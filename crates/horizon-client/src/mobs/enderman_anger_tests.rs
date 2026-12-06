//! `NeutralMob` anger on endermen (`Enderman.aiStep` → `updatePersistentAnger(level, true)`, and
//! `EndermanLookForPlayerGoal.isAngerInducing` = staring at it, or a player it is angry at).
use super::*;
use crate::mobs::world::{test_player, with_test_world};
use std::sync::Arc;

fn enderman() -> Mob {
    let mut kind = (*crate::mobs::sensor_scan_tests::kind()).clone();
    kind.species = Species::Enderman;
    let mut m = Mob::new(1, Arc::new(kind), Vec3::new(0.5, 64.0, 0.5), 0.0);
    m.attrs.follow_range = 64.0;
    m
}

fn look_goal() -> LookForPlayer {
    LookForPlayer {
        pending: false,
        aggro: 0,
        teleport: 0,
    }
}

/// A survival player at `at` looking straight away from the enderman (no stare).
fn world_with_player<'a>(w: &MobWorld<'a>, m: &Mob, at: Vec3) -> MobWorld<'a> {
    let mut world = w.clone();
    let mut p = test_player(at);
    let (dx, dz) = (p.position.x - m.position.x, p.position.z - m.position.z);
    let len = (dx * dx + dz * dz).sqrt();
    p.look = [dx / len, 0.0, dz / len];
    world.player = Some(p);
    world
}

/// `continueAggroTargetConditions` is `forCombat().ignoreLineOfSight()`, which has no range: an
/// enderman keeps a player target that went beyond its 64-block follow range.
#[test]
#[ignore = "daily"]
fn an_enderman_keeps_a_target_beyond_its_follow_range() {
    let mut out = None;
    if !with_test_world(&[], |w, _| {
        let mut m = enderman();
        let world = world_with_player(w, &m, Vec3::new(80.5, 64.0, 0.5));
        m.ai.target = Some(Who::Player);
        let mut lr = crate::health::TestLevel::new(0);
        let mut events = Vec::new();
        let mut cx = Cx {
            w: &world,
            level: &mut lr.level(),
            events: &mut events,
        };
        out = Some(look_goal().can_continue(&mut m, &mut cx));
    }) {
        return;
    }
    assert_eq!(out, Some(true), "the target 80 blocks away is kept");
}
