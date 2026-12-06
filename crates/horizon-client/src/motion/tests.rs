/// The glide's collision damage: a third of a block a tick lost is 0.0 and
/// does nothing, more than that hurts, and a move a block stopped loses
/// everything it had.
#[test]
fn a_glide_hurts_by_what_a_collision_took_off_its_speed() {
    assert_eq!(fly_into_wall_damage(0.5, 0.5), -3.0);
    assert_eq!(fly_into_wall_damage(0.3, 0.0), 0.0);
    assert!((fly_into_wall_damage(0.5, 0.1) - 1.0).abs() < 1e-5);
    assert!((fly_into_wall_damage(1.2, 0.0) - 9.0).abs() < 1e-5);
    assert!(fly_into_wall_damage(0.01, 0.0) < 0.0);
}

use super::*;

/// `LocalPlayer.isHorizontalCollisionMinor`: sliding along a wall at a
/// small angle to the input is minor; a sideways slide is not.
#[test]
fn horizontal_collision_minor_by_angle() {
    // Yaw 0 looks along +z; forward input.
    let fwd = [0.0, 1.0];
    assert!(horizontal_collision_minor(
        0.0,
        fwd,
        Vec3::new(0.02, 0.0, 0.2)
    ));
    assert!(!horizontal_collision_minor(
        0.0,
        fwd,
        Vec3::new(0.2, 0.0, 0.05)
    ));
    assert!(!horizontal_collision_minor(
        0.0,
        fwd,
        Vec3::new(0.0, 0.0, 0.0)
    ));
    assert!(!horizontal_collision_minor(
        0.0,
        [0.0, 0.0],
        Vec3::new(0.0, 0.0, 0.2)
    ));
}

/// `MovingPistonBlock.getCollisionShape`: a block halfway through a push
/// up is solid at its moving position, so a player lands on it.
#[test]
#[ignore = "daily"]
fn a_player_lands_on_a_block_a_piston_is_moving() {
    let Some(v) = crate::test_fixtures::vanilla() else {
        return;
    };
    let (assets, render, binding, resources) = (&v.assets, &v.render, &v.collision, &v.motion);
    let mut scene = World::test_scene(assets, render, 1).unwrap();
    let registry = assets.registry;
    let moving = registry.default_state("minecraft:moving_piston").unwrap();
    let stone = registry.default_state("minecraft:stone").unwrap();
    scene.set(20, 4, 20, moving).unwrap();
    scene.moving_pistons.push((
        [20, 4, 20],
        horizon_world::piston_shape::MovingPistonState {
            moved_state: stone,
            direction: horizon_core::geometry::Direction::Up,
            extending: true,
            source: false,
            progress: 0.5,
            previous_progress: 0.0,
        },
    ));
    let mut player = PlayerMotion::new(resources, Vec3::new(20.5, 6.0, 20.5)).unwrap();
    for _ in 0..30 {
        MotionWorld {
            tag_items: None,
            block_registries: None,
            loop_context: crate::test_resources::server_loop_context(),
            damage_hooks: &crate::health::DamageHooks::NONE,
            entities: &[],
            player: &mut player,
            scene: &mut scene,
            assets,
            collision_binding: binding,
            resources,
            health: &resources.health,
        }
        .controlled_simulation_tick(Default::default())
        .unwrap();
    }
    assert!(player.ground.on_ground);
    assert_eq!(player.position.y, 4.5);
    // Once the block entity is gone, the moving_piston block has no shape.
    scene.moving_pistons.clear();
    for _ in 0..10 {
        MotionWorld {
            tag_items: None,
            block_registries: None,
            loop_context: crate::test_resources::server_loop_context(),
            damage_hooks: &crate::health::DamageHooks::NONE,
            entities: &[],
            player: &mut player,
            scene: &mut scene,
            assets,
            collision_binding: binding,
            resources,
            health: &resources.health,
        }
        .controlled_simulation_tick(Default::default())
        .unwrap();
    }
    assert_eq!(player.position.y, 4.0);
}

#[test]
#[ignore = "daily"]
fn a_water_cauldron_puts_out_a_burning_player() {
    let Some(v) = crate::test_fixtures::vanilla() else {
        return;
    };
    let (assets, render, binding, resources) = (&v.assets, &v.render, &v.collision, &v.motion);
    let mut scene = World::test_scene(assets, render, 1).unwrap();
    let water = assets
        .registry
        .resolve(&horizon_world::chunk::BlockState {
            name: "minecraft:water_cauldron".into(),
            properties: [("level".to_owned(), "3".to_owned())].into(),
        })
        .unwrap();
    scene.set(20, 4, 20, water).unwrap();
    let mut tick = |player: &mut PlayerMotion| {
        MotionWorld {
            tag_items: None,
            block_registries: None,
            loop_context: crate::test_resources::server_loop_context(),
            damage_hooks: &crate::health::DamageHooks::NONE,
            entities: &[],
            player,
            scene: &mut scene,
            assets,
            collision_binding: binding,
            resources,
            health: &resources.health,
        }
        .controlled_simulation_tick(Default::default())
        .unwrap();
    };
    let asks = |player: &PlayerMotion| {
        player
            .events
            .iter()
            .filter(|e| matches!(e, MotionEvent::CauldronExtinguish { .. }))
            .count()
    };
    // Burning, on the cauldron's floor in its water: put out, and the
    // server is asked to lower the water.
    let mut burning = PlayerMotion::new(resources, Vec3::new(20.5, 4.25, 20.5)).unwrap();
    burning.fire_ticks = 100;
    tick(&mut burning);
    assert!(burning.fire_ticks <= 0, "the water must put the fire out");
    assert_eq!(asks(&burning), 1);
    // Not burning: nothing to lower.
    let mut dry = PlayerMotion::new(resources, Vec3::new(20.5, 4.25, 20.5)).unwrap();
    tick(&mut dry);
    assert_eq!(asks(&dry), 0);
}

/// `PowderSnowBlock.entityInside`: a burning player in powder snow asks
/// for the block to be destroyed, and EXTINGUISH puts the fire out.
#[test]
#[ignore = "daily"]
fn a_burning_player_melts_powder_snow() {
    let Some(v) = crate::test_fixtures::vanilla() else {
        return;
    };
    let (assets, render, binding, resources) = (&v.assets, &v.render, &v.collision, &v.motion);
    let mut scene = World::test_scene(assets, render, 1).unwrap();
    let snow = assets
        .registry
        .default_state("minecraft:powder_snow")
        .unwrap();
    scene.set(20, 4, 20, snow).unwrap();
    let mut run = |fire: i32| {
        let mut player = PlayerMotion::new(resources, Vec3::new(20.5, 4.0, 20.5)).unwrap();
        player.fire_ticks = fire;
        MotionWorld {
            tag_items: None,
            block_registries: None,
            loop_context: crate::test_resources::server_loop_context(),
            damage_hooks: &crate::health::DamageHooks::NONE,
            entities: &[],
            player: &mut player,
            scene: &mut scene,
            assets,
            collision_binding: binding,
            resources,
            health: &resources.health,
        }
        .controlled_simulation_tick(Default::default())
        .unwrap();
        player
    };
    let burning = run(100);
    assert!(burning.fire_ticks <= 0, "powder snow must put the fire out");
    assert!(
        burning
            .events
            .iter()
            .any(|e| matches!(e, MotionEvent::PowderSnowMelt { .. }))
    );
    let dry = run(-20);
    assert!(
        !dry.events
            .iter()
            .any(|e| matches!(e, MotionEvent::PowderSnowMelt { .. }))
    );
}

/// A server's player lands in a cobweb or a sweet berry bush after a long
/// fall (#12382): `handleMovePlayer` moves it first, and the block's
/// `makeStuckInBlock` forgets the fall before `doCheckFallDamage`, so it
/// is not hurt. The same fall onto a block with nothing in it is hurt for
/// floor(10 + 1.5 + 1e-6 - 3) = 8 (`LivingEntity.calculateFallDamage`); a
/// flying player (whose own client never lands) is still hurt by a fall it
/// carries, as `Player.makeStuckInBlock` ignores it.
#[test]
#[ignore = "daily"]
fn a_server_player_landing_in_a_web_or_bush_takes_no_fall_damage() {
    let Some(v) = crate::test_fixtures::vanilla() else {
        return;
    };
    let (assets, render, binding, resources) = (&v.assets, &v.render, &v.collision, &v.motion);
    let mut scene = World::test_scene(assets, render, 1).unwrap();
    let web = assets.registry.default_state("minecraft:cobweb").unwrap();
    let bush = assets
        .registry
        .default_state("minecraft:sweet_berry_bush")
        .unwrap();
    scene.set(20, 4, 20, web).unwrap();
    scene.set(24, 4, 20, bush).unwrap();
    let land = |scene: &mut World, x: f64, flying: bool| {
        let at = Vec3::new(x, 4.0, 20.5);
        let mut player = PlayerMotion::new(resources, at).unwrap();
        player.fall_distance = 10.0;
        player.flying = flying;
        let from = at.add_vector(Vec3::new(0.0, 1.5, 0.0));
        let delta = at.subtract(from);
        player
            .history
            .add(horizon_world::entity_move::MovementRecord {
                from,
                to: at,
                original: Some(delta),
            });
        let mut w = MotionWorld {
            tag_items: None,
            block_registries: None,
            loop_context: crate::test_resources::server_loop_context(),
            damage_hooks: &crate::health::DamageHooks::NONE,
            entities: &[],
            player: &mut player,
            scene,
            assets,
            collision_binding: binding,
            resources,
            health: &resources.health,
        };
        // The order of the server's tick: the early pass, then the landing.
        w.server_stuck_in_blocks(from).unwrap();
        let pos = BlockPos::new(x.floor() as i32, 3, 20);
        let state = w.block(pos);
        w.check_fall_damage(delta.y, true, state, pos).unwrap();
        // The moves are still there for server_block_damage.
        assert_eq!(w.player.history.records().len(), 1);
        player
    };
    assert_eq!(land(&mut scene, 20.5, false).health.health(), 20.0);
    assert_eq!(land(&mut scene, 24.5, false).health.health(), 20.0);
    assert_eq!(land(&mut scene, 22.5, false).health.health(), 12.0);
    assert_eq!(land(&mut scene, 20.5, true).health.health(), 12.0);
}

/// A server's player sinking in powder snow: `PowderSnowBlock.entityInside`
/// calls `makeStuckInBlock` while the block at its feet is powder snow,
/// which forgets the fall in the same early pass, so the fall that carried
/// it into the column is not counted (`fall_one_cm`) and the stone under
/// the column does not hurt. The same sink with no snow in it is hurt.
#[test]
#[ignore = "daily"]
fn a_server_player_sinking_in_powder_snow_takes_no_fall_damage() {
    let Some(v) = crate::test_fixtures::vanilla() else {
        return;
    };
    let (assets, render, binding, resources) = (&v.assets, &v.render, &v.collision, &v.motion);
    let mut scene = World::test_scene(assets, render, 1).unwrap();
    let snow = assets
        .registry
        .default_state("minecraft:powder_snow")
        .unwrap();
    let stone = assets.registry.default_state("minecraft:stone").unwrap();
    scene.set(20, 2, 20, stone).unwrap();
    scene.set(20, 3, 20, snow).unwrap();
    scene.set(20, 4, 20, snow).unwrap();
    scene.set(24, 2, 20, stone).unwrap();
    // The feet end on the stone, inside the column's bottom block.
    let sink = |scene: &mut World, x: f64| {
        let at = Vec3::new(x, 3.0, 20.5);
        let mut player = PlayerMotion::new(resources, at).unwrap();
        player.fall_distance = 10.0;
        let from = Vec3::new(x, 4.5, 20.5);
        let delta = at.subtract(from);
        player
            .history
            .add(horizon_world::entity_move::MovementRecord {
                from,
                to: at,
                original: Some(delta),
            });
        let mut w = MotionWorld {
            tag_items: None,
            block_registries: None,
            loop_context: crate::test_resources::server_loop_context(),
            damage_hooks: &crate::health::DamageHooks::NONE,
            entities: &[],
            player: &mut player,
            scene,
            assets,
            collision_binding: binding,
            resources,
            health: &resources.health,
        };
        w.server_stuck_in_blocks(from).unwrap();
        let remembered = w.player.fall_distance;
        let pos = BlockPos::new(x.floor() as i32, 2, 20);
        let state = w.block(pos);
        w.check_fall_damage(delta.y, true, state, pos).unwrap();
        (player, remembered)
    };
    let (sunk, remembered) = sink(&mut scene, 20.5);
    assert_eq!(remembered, 0.0, "the column forgets the fall");
    assert_eq!(sunk.health.health(), 20.0, "no fall damage on the stone");
    assert!(
        !sunk.events.iter().any(|e| matches!(
            e,
            MotionEvent::Fall(
                crate::landing::FallEvent::Statistic(_) | crate::landing::FallEvent::Damage { .. }
            )
        )),
        "no fall distance is counted and no fall damage is dealt"
    );
    assert_eq!(sink(&mut scene, 24.5).0.health.health(), 12.0, "bare stone");
}

/// #8156: a window's own player carried by a boat does not travel, but it still freezes
/// in powder snow and thaws out of it (`LivingEntity.aiStep`), or the frostbite overlay,
/// which reads `ticks_frozen`, never shows.
#[test]
#[ignore = "daily"]
fn a_passenger_in_powder_snow_freezes_and_thaws() {
    let Some(v) = crate::test_fixtures::vanilla() else {
        return;
    };
    let (assets, render, binding, resources) = (&v.assets, &v.render, &v.collision, &v.motion);
    let mut scene = World::test_scene(assets, render, 1).unwrap();
    let snow = assets
        .registry
        .default_state("minecraft:powder_snow")
        .unwrap();
    scene.set(20, 4, 20, snow).unwrap();
    let in_snow = Vec3::new(20.5, 4.0, 20.5);
    let clear = Vec3::new(30.5, 4.0, 30.5);
    let mut player = PlayerMotion::new(resources, in_snow).unwrap();
    player.client_side = true;
    let tick = |player: &mut PlayerMotion, scene: &mut World| {
        MotionWorld {
            tag_items: None,
            block_registries: None,
            loop_context: crate::test_resources::server_loop_context(),
            damage_hooks: &crate::health::DamageHooks::NONE,
            entities: &[],
            player,
            scene,
            assets,
            collision_binding: binding,
            resources,
            health: &resources.health,
        }
        .passenger_block_effects_tick()
        .unwrap();
    };
    // One tick of frost for each tick in powder snow, up to the 140 that freeze fully.
    for expected in 1..=5 {
        tick(&mut player, &mut scene);
        assert!(player.in_powder_snow);
        assert_eq!(player.ticks_frozen, expected);
    }
    for _ in 0..200 {
        tick(&mut player, &mut scene);
    }
    assert_eq!(player.ticks_frozen, PlayerMotion::TICKS_REQUIRED_TO_FREEZE);
    assert!(player.is_fully_frozen());
    // Carried out of it: two ticks of frost thaw each tick.
    player.position = clear;
    player.old_position = clear;
    player.ticks_frozen = 5;
    for expected in [3, 1, 0, 0] {
        tick(&mut player, &mut scene);
        assert!(!player.in_powder_snow);
        assert_eq!(player.ticks_frozen, expected);
    }
    // What cannot freeze (a freeze-immune player) takes no frost in it.
    player.position = in_snow;
    player.old_position = in_snow;
    player.freeze_immune = true;
    tick(&mut player, &mut scene);
    assert_eq!(player.ticks_frozen, 0);
    // Block effects off (a mod's switch): nothing is sampled, the frost thaws.
    player.freeze_immune = false;
    player.block_effects = false;
    player.ticks_frozen = 10;
    tick(&mut player, &mut scene);
    assert!(!player.in_powder_snow);
    assert_eq!(player.ticks_frozen, 8);
}

/// `LivingEntity.handleFallFlyingCollisions`: a glide that meets a wall loses
/// the horizontal speed it had, and the server's copy hurts by that loss,
/// `(moveHorLength - newMoveHorLength) * 10 - 3`, as `minecraft:fly_into_wall`.
/// The speed it starts the tick with is the client's own movement
/// (`handleMovePlayer` gives the server copy its delta movement), so the
/// loss is the speed the glide actually flew at.
#[test]
#[ignore = "daily"]
fn a_glide_into_a_wall_hurts_by_the_speed_it_lost() {
    let Some(v) = crate::test_fixtures::vanilla() else {
        return;
    };
    let (assets, render, binding, resources) = (&v.assets, &v.render, &v.collision, &v.motion);
    let mut scene = World::test_scene(assets, render, 1).unwrap();
    // A wall in the way of a glide along +x, at feet height.
    let stone = assets.registry.default_state("minecraft:stone").unwrap();
    for y in 4..=5 {
        for z in 19..=21 {
            scene.set(23, y, z, stone).unwrap();
        }
    }
    let mut player = PlayerMotion::new(resources, Vec3::new(22.0, 4.0, 20.5)).unwrap();
    player.fall_flying = true;
    // Looking along +x (the `getLookAngle` of a flat -90 yaw) keeps the
    // glide on its course through `updateFallFlyingMovement`'s pull.
    player.yaw = -90.0;
    player.pitch = 0.0;
    player.carry_client_movement(Vec3::new(1.2, 0.0, 0.0));
    MotionWorld {
        tag_items: None,
        block_registries: None,
        loop_context: crate::test_resources::server_loop_context(),
        damage_hooks: &crate::health::DamageHooks::NONE,
        entities: &[],
        player: &mut player,
        scene: &mut scene,
        assets,
        collision_binding: binding,
        resources,
        health: &resources.health,
    }
    .server_travel()
    .unwrap();
    assert!(
        player
            .hurt_log
            .last()
            .is_some_and(|hurt| hurt.source == "minecraft:fly_into_wall"),
        "{:?}",
        player.hurt_log
    );
    assert!(player.health.health() < 20.0, "{}", player.health.health());
}

/// A client's own glide into a wall plays its fall sound but never hurts
/// it (`handleFallFlyingCollisions`' playSound runs on both sides, the
/// hurt is the server's alone), so the glider hears it.
#[test]
#[ignore = "daily"]
fn a_clients_own_glide_into_a_wall_plays_the_fall_sound_and_does_not_hurt_it() {
    let Some(v) = crate::test_fixtures::vanilla() else {
        return;
    };
    let (assets, render, binding, resources) = (&v.assets, &v.render, &v.collision, &v.motion);
    let mut scene = World::test_scene(assets, render, 1).unwrap();
    // A wall in the way of a glide along +x, at feet height.
    let stone = assets.registry.default_state("minecraft:stone").unwrap();
    for y in 4..=5 {
        for z in 19..=21 {
            scene.set(23, y, z, stone).unwrap();
        }
    }
    let mut player = PlayerMotion::new(resources, Vec3::new(22.0, 4.0, 20.5)).unwrap();
    player.client_side = true;
    player.fall_flying = true;
    // Looking along +x keeps the glide on its course into the wall.
    player.yaw = -90.0;
    player.pitch = 0.0;
    player.carry_client_movement(Vec3::new(1.2, 0.0, 0.0));
    let loop_context =
        crate::test_resources::loop_context(horizon_world::native_load_context::LoopSide::Client);
    let mut w = MotionWorld {
        tag_items: None,
        block_registries: None,
        loop_context: &loop_context,
        damage_hooks: &crate::health::DamageHooks::NONE,
        entities: &[],
        player: &mut player,
        scene: &mut scene,
        assets,
        collision_binding: binding,
        resources,
        health: &resources.health,
    };
    w.travel_fall_flying(&mut MoveGate::new()).unwrap();
    let is_fall = |e: &_| {
        matches!(
            e,
            MotionEvent::Fall(crate::landing::FallEvent::Sound { .. })
        )
    };
    assert_eq!(w.player.events.iter().filter(|e| is_fall(e)).count(), 1);
    // The sound must play only once on impact, not repeat on subsequent ticks (#12304):
    w.travel_fall_flying(&mut MoveGate::new()).unwrap();
    assert_eq!(w.player.events.iter().filter(|e| is_fall(e)).count(), 1);
    assert!(
        !w.player
            .hurt_log
            .last()
            .is_some_and(|hurt| hurt.source == "minecraft:fly_into_wall"),
        "a client's own glide does not hurt it: {:?}",
        w.player.hurt_log
    );
    assert_eq!(w.player.health.health(), 20.0);
}

#[test]
#[ignore = "daily"]
fn a_glide_tick_matches_vanilla_to_the_bit() {
    let Some(v) = crate::test_fixtures::vanilla() else {
        return;
    };
    let (assets, render, binding, resources) = (&v.assets, &v.render, &v.collision, &v.motion);
    // LivingEntity.updateFallFlyingMovement run on the 26.3 JVM from
    // (0.4, -0.3, 1.1): a climb (Mth.sin in the pull-up) and a dive.
    let cases = [
        (
            -25.3,
            37.7,
            [
                0x3fd2_0750_bb9c_308e,
                0xbfce_177a_a476_8fa8,
                0x3ff1_3a5d_8654_8dc8,
            ],
        ),
        (
            12.9,
            -118.62,
            [
                0x3fde_db16_996e_3d53,
                0xbfd2_5548_1a43_d31f,
                0x3fed_2aff_c5b0_6151,
            ],
        ),
    ];
    for (pitch, yaw, want) in cases {
        let mut scene = World::test_scene(assets, render, 2).unwrap();
        let mut player = PlayerMotion::new(resources, Vec3::new(20.5, 40.0, 20.5)).unwrap();
        player.glider = true;
        player.fall_flying = true;
        player.pitch = pitch;
        player.yaw = yaw;
        player.velocity = Vec3::new(0.4, -0.3, 1.1);
        let mut w = MotionWorld {
            tag_items: None,
            block_registries: None,
            loop_context: crate::test_resources::server_loop_context(),
            damage_hooks: &crate::health::DamageHooks::NONE,
            entities: &[],
            player: &mut player,
            scene: &mut scene,
            assets,
            collision_binding: binding,
            resources,
            health: &resources.health,
        };
        w.travel_fall_flying(&mut MoveGate::new()).unwrap();
        let v = w.player.velocity;
        assert_eq!(
            [v.x.to_bits(), v.y.to_bits(), v.z.to_bits()],
            want,
            "{pitch} {yaw}: {v:?}"
        );
    }
}

/// `Player.doWaterSplashEffect`: a spectator entering water makes no splash
/// sound, particles or game event; everyone else does.
#[test]
#[ignore = "daily"]
fn a_spectator_entering_water_makes_no_splash() {
    let Some(v) = crate::test_fixtures::vanilla() else {
        return;
    };
    let (assets, render, binding, resources) = (&v.assets, &v.render, &v.collision, &v.motion);
    for spectator in [false, true] {
        let mut scene = World::test_scene(assets, render, 2).unwrap();
        let mut player = PlayerMotion::new(resources, Vec3::new(20.5, 20.0, 20.5)).unwrap();
        player.spectator = spectator;
        let mut w = MotionWorld {
            tag_items: None,
            block_registries: None,
            loop_context: crate::test_resources::server_loop_context(),
            damage_hooks: &crate::health::DamageHooks::NONE,
            entities: &[],
            player: &mut player,
            scene: &mut scene,
            assets,
            collision_binding: binding,
            resources,
            health: &resources.health,
        };
        horizon_world::entity_fluid_tick::EntityFluidTickWorld::water_splash(&mut w).unwrap();
        assert_eq!(w.player.events.is_empty(), spectator);
    }
}
/// A client's own fall (multiplayer, a LAN guest, single player on its
/// server thread) plays its landing but never hurts it: only the server
/// does (`Entity.hurt` on a client), so a server that cancels fall damage
/// leaves the screen still.
#[test]
#[ignore = "daily"]
fn a_clients_own_fall_does_not_hurt_it() {
    let Some(v) = crate::test_fixtures::vanilla() else {
        return;
    };
    let (assets, render, binding, resources) = (&v.assets, &v.render, &v.collision, &v.motion);
    for client_side in [false, true] {
        let mut scene = World::test_scene(assets, render, 2).unwrap();
        let mut player = PlayerMotion::new(resources, Vec3::new(20.5, 20.0, 20.5)).unwrap();
        player.client_side = client_side;
        player.fall_distance = 30.0;
        let mut w = MotionWorld {
            tag_items: None,
            block_registries: None,
            loop_context: crate::test_resources::server_loop_context(),
            damage_hooks: &crate::health::DamageHooks::NONE,
            entities: &[],
            player: &mut player,
            scene: &mut scene,
            assets,
            collision_binding: binding,
            resources,
            health: &resources.health,
        };
        w.move_self(&mut MoveGate::new(), Vec3::new(0.0, -30.0, 0.0))
            .unwrap();
        assert!(w.player.ground.on_ground);
        assert_eq!(w.player.fall_distance, 0.0);
        // LivingEntity.causeFallDamage's sounds play on both sides.
        assert!(w.player.events.iter().any(|e| matches!(
            e,
            MotionEvent::Fall(crate::landing::FallEvent::Sound {
                sound: crate::landing::SceneSound::BigFall,
                ..
            })
        )));
        let hurt = w.player.health.health() < 20.0;
        assert_eq!(hurt, !client_side);
        assert_eq!(w.player.health.hurt_animation_time > 0, !client_side);
        // The server's health then starts the client's hurt animation.
        if client_side {
            w.player.health.flash_health_change(20.0);
            assert_eq!(w.player.health.hurt_animation_time, 0);
            assert_eq!(w.player.health.hurt.cooldown, 0);
            w.player.health.flash_health_change(12.0);
            assert_eq!(w.player.health.hurt_animation_time, 10);
            // LocalPlayer.hurtTo's damageCooldownTime: the HUD's hearts blink.
            assert_eq!(w.player.health.hurt.cooldown, 20);
            w.player.health.flash_health_change(25.0);
            assert_eq!(w.player.health.hurt.cooldown, 10);
        }
    }
}
/// #3684: `/attribute @s minecraft:scale base set 0.1` on the server's
/// copy of a player. `LivingEntity.tick`'s `refreshDirtyAttributes` runs
/// `onAttributeUpdated(SCALE)`, which calls `refreshDimensions`: the next
/// tick the server checks the player's moves with a 0.06 × 0.18 box, not
/// the 0.6 × 1.8 one that sent a small player back from every wall.
#[test]
#[ignore = "daily"]
fn a_server_copy_takes_its_new_scale_box_the_next_tick() {
    let Some(v) = crate::test_fixtures::vanilla() else {
        return;
    };
    let (assets, render, binding, resources) = (&v.assets, &v.render, &v.collision, &v.motion);
    let mut scene = World::test_scene(assets, render, 2).unwrap();
    let mut player = PlayerMotion::new(resources, Vec3::new(20.5, 10.0, 20.5)).unwrap();
    let mut w = MotionWorld {
        tag_items: None,
        block_registries: None,
        loop_context: crate::test_resources::server_loop_context(),
        damage_hooks: &crate::health::DamageHooks::NONE,
        entities: &[],
        player: &mut player,
        scene: &mut scene,
        assets,
        collision_binding: binding,
        resources,
        health: &resources.health,
    };
    w.server_player_pose_tick().unwrap();
    assert_eq!(w.player.dimensions.width, 0.6);
    assert_eq!(w.player.dimensions.height, 1.8);
    // AttributeCommand's base set, as the server runs it.
    let key = w.player.attributes.key("minecraft:scale").unwrap();
    let handle = w
        .player
        .attributes
        .get_instance(Some(key))
        .unwrap()
        .unwrap();
    w.player
        .attributes
        .edit(&handle, |value, observer| {
            value.set_base_value(0.1, observer)
        })
        .unwrap();
    w.server_player_pose_tick().unwrap();
    assert_eq!(w.player.pose, crate::pose::Pose::Standing);
    assert_eq!(w.player.dimensions.width, 0.6 * 0.1);
    assert_eq!(w.player.dimensions.height, 1.8 * 0.1);
    assert_eq!(w.player.dimensions.eye_height, 1.62 * 0.1);
}
/// #3308: a swimmer who boards a boat stops swimming
/// (`Entity.updateSwimming` needs `!isPassenger()`) and `updatePlayerPose`
/// sits them up, eye at 1.62 instead of the swim's 0.4.
#[test]
#[ignore = "daily"]
fn a_passenger_stops_swimming_and_stands() {
    let Some(v) = crate::test_fixtures::vanilla() else {
        return;
    };
    let (assets, render, binding, resources) = (&v.assets, &v.render, &v.collision, &v.motion);
    let mut scene = World::test_scene(assets, render, 2).unwrap();
    let mut player = PlayerMotion::new(resources, Vec3::new(20.5, 10.0, 20.5)).unwrap();
    player.sprinting = true;
    player.swimming = true;
    player.set_pose(crate::pose::Pose::Swimming).unwrap();
    assert_eq!(player.dimensions.eye_height, 0.4);
    let mut w = MotionWorld {
        tag_items: None,
        block_registries: None,
        loop_context: crate::test_resources::server_loop_context(),
        damage_hooks: &crate::health::DamageHooks::NONE,
        entities: &[],
        player: &mut player,
        scene: &mut scene,
        assets,
        collision_binding: binding,
        resources,
        health: &resources.health,
    };
    w.passenger_pose_tick().unwrap();
    assert!(!w.player.swimming);
    assert_eq!(w.player.pose, crate::pose::Pose::Standing);
    assert_eq!(w.player.dimensions.eye_height, 1.62);
}
/// #4509: a cushion seat clips the feet into the floor, so `can_fit_pose`
/// rejects standing and would leave a swim pose; sit up anyway.
#[test]
#[ignore = "daily"]
fn a_swimming_passenger_sits_up_even_when_standing_does_not_fit() {
    let Some(v) = crate::test_fixtures::vanilla() else {
        return;
    };
    let (assets, render, binding, resources) = (&v.assets, &v.render, &v.collision, &v.motion);
    let mut scene = World::test_scene(assets, render, 2).unwrap();
    // Feet inside the floor block, as on a cushion seat (y - 0.35): away
    // from the pyramid the scene's floor tops out at y = 4.
    let mut player = PlayerMotion::new(resources, Vec3::new(20.5, 3.65, 20.5)).unwrap();
    player.swimming = true;
    player.set_pose(crate::pose::Pose::Swimming).unwrap();
    let mut w = MotionWorld {
        tag_items: None,
        block_registries: None,
        loop_context: crate::test_resources::server_loop_context(),
        damage_hooks: &crate::health::DamageHooks::NONE,
        entities: &[],
        player: &mut player,
        scene: &mut scene,
        assets,
        collision_binding: binding,
        resources,
        health: &resources.health,
    };
    assert!(!w.can_fit_pose(crate::pose::Pose::Standing).unwrap());
    w.passenger_pose_tick().unwrap();
    assert!(!w.player.swimming);
    assert_eq!(w.player.pose, crate::pose::Pose::Standing);
}
/// #4427: `!isPassenger()` where the swim flag is made, not only where the
/// pose is chosen. The server's copy of a guest who boards a boat while
/// swimming kept `SWIMMING` through `Entity.baseTick`, so it sat in the seat
/// in the 0.6 box with its eye 0.4 above it, at the waterline, where the
/// boat drowned and suffocated a player whose own screen showed them
/// sitting up. Getting out starts the swim again, so it cannot stick off.
#[test]
#[ignore = "daily"]
fn a_riding_guest_keeps_no_swim_in_the_fluid_phase() {
    // The boxes the flag picks, before the prepared resources below: the
    // swim's eye is the one at the waterline. Nothing here needs assets.
    assert_eq!(crate::pose::Pose::Swimming.dimensions(1.0).eye_height, 0.4);
    assert_eq!(crate::pose::Pose::Standing.dimensions(1.0).eye_height, 1.62);
    let Some(v) = crate::test_fixtures::vanilla() else {
        return;
    };
    let (assets, render, binding, resources) = (&v.assets, &v.render, &v.collision, &v.motion);
    let mut scene = World::test_scene(assets, render, 3).unwrap();
    let water = assets.registry.default_state("minecraft:water").unwrap();
    for y in 4..=6 {
        scene.set(20, y, 20, water).unwrap();
    }
    let mut player = PlayerMotion::new(resources, Vec3::new(20.5, 4.0, 20.5)).unwrap();
    let mut w = MotionWorld {
        tag_items: None,
        block_registries: None,
        loop_context: crate::test_resources::server_loop_context(),
        damage_hooks: &crate::health::DamageHooks::NONE,
        entities: &[],
        player: &mut player,
        scene: &mut scene,
        assets,
        collision_binding: binding,
        resources,
        health: &resources.health,
    };
    // `fluid_base_tick` samples `was_eye_in_water` before it updates the
    // fluids (`motion/fluids.rs:222`), so a fresh body needs one tick
    // before `is_under_water` can answer: the first call records the eye,
    // the second acts on it. Without that warm-up this test panicked as
    // soon as `.local/` existed, so it never ran for the author or CI.
    w.player.sprinting = true;
    w.fluid_base_tick().unwrap();
    w.fluid_base_tick().unwrap();
    assert!(w.player.is_under_water());
    assert!(w.player.swimming);
    // In the boat: `Entity.updateSwimming` keeps no swim for a passenger.
    // This is the assertion that fails on main, where the term is missing.
    w.player.is_passenger = true;
    w.fluid_base_tick().unwrap();
    assert!(!w.player.swimming);
    // Out of the boat the swim starts again.
    w.player.is_passenger = false;
    w.fluid_base_tick().unwrap();
    assert!(w.player.swimming);
}
#[test]
#[ignore = "daily"]
fn a_landing_glide_lasts_a_tick_so_a_jump_keeps_its_speed() {
    let Some(v) = crate::test_fixtures::vanilla() else {
        return;
    };
    let (assets, render, binding, resources) = (&v.assets, &v.render, &v.collision, &v.motion);
    let mut scene = World::test_scene(assets, render, 2).unwrap();
    let mut player = PlayerMotion::new(resources, Vec3::new(20.5, 4.2, 20.5)).unwrap();
    let mut w = MotionWorld {
        tag_items: None,
        block_registries: None,
        loop_context: crate::test_resources::server_loop_context(),
        damage_hooks: &crate::health::DamageHooks::NONE,
        entities: &[],
        player: &mut player,
        scene: &mut scene,
        assets,
        collision_binding: binding,
        resources,
        health: &resources.health,
    };
    w.move_self(&mut MoveGate::new(), Vec3::new(0.0, -1.0, 0.0))
        .unwrap();
    assert!(w.player.ground.on_ground);
    w.player.set_sprinting(true).unwrap();
    w.player.glider = true;
    w.player.fall_flying = true;
    w.player.velocity = Vec3::new(0.0, 0.0, 1.5);
    // The landed glide's extra tick: the jump's sprint boost, no ground friction.
    w.player_movement_tick([0.0, 1.0], true).unwrap();
    assert!(w.player.fall_flying);
    assert!(w.player.velocity.y > 0.3, "jumped: {:?}", w.player.velocity);
    assert!(
        w.player.velocity.z > 1.5,
        "kept its speed: {:?}",
        w.player.velocity
    );
    // Then the predicted clear (an integrated server has no SetEntityData
    // round trip: the client plays it a tick later).
    w.player_movement_tick([0.0, 1.0], true).unwrap();
    assert!(!w.player.fall_flying);
}

/// #7616: on someone else's server the glide flag is `DATA_SHARED_FLAGS_ID`'s.
/// `LivingEntity.updateFallFlying` clears it on the server only and
/// `LocalPlayer` never ends a glide itself, so a client that predicts the
/// clear clears it before the server's `SetEntityData` and the movement of
/// the tick after the landing is air travel where vanilla still glides.
#[test]
#[ignore = "daily"]
fn a_server_client_glides_until_the_servers_flag_clears() {
    let Some(v) = crate::test_fixtures::vanilla() else {
        return;
    };
    let (assets, render, binding, resources) = (&v.assets, &v.render, &v.collision, &v.motion);
    let mut scene = World::test_scene(assets, render, 2).unwrap();
    let mut player = PlayerMotion::new(resources, Vec3::new(20.5, 4.2, 20.5)).unwrap();
    let mut w = MotionWorld {
        tag_items: None,
        block_registries: None,
        loop_context: crate::test_resources::server_loop_context(),
        damage_hooks: &crate::health::DamageHooks::NONE,
        entities: &[],
        player: &mut player,
        scene: &mut scene,
        assets,
        collision_binding: binding,
        resources,
        health: &resources.health,
    };
    w.move_self(&mut MoveGate::new(), Vec3::new(0.0, -1.0, 0.0))
        .unwrap();
    assert!(w.player.ground.on_ground);
    w.player.set_sprinting(true).unwrap();
    w.player.glider = true;
    w.player.fall_flying = true;
    w.player.server_owns_glide = true;
    w.player.velocity = Vec3::new(0.0, 0.0, 1.5);
    // The landing tick's jump, gliding: vy = (0.42 - 0.08 * 0.25) * 0.98.
    w.player_movement_tick([0.0, 1.0], true).unwrap();
    assert!(w.player.fall_flying);
    assert!(
        (w.player.velocity.y - 0.392).abs() < 1e-6,
        "jump: {:?}",
        w.player.velocity
    );
    // The tick after it: the local `canGlide` failed on the landing tick,
    // but no `SetEntityData` has arrived, so the glide goes on — vanilla's
    // `LocalPlayer` glides here too. Its travel is the glide's
    // (0.392 - 0.02) * 0.98, not the air's (0.392 - 0.08) * 0.98.
    w.player_movement_tick([0.0, 1.0], true).unwrap();
    assert!(w.player.fall_flying, "only the server's flag ends a glide");
    assert!(
        (w.player.velocity.y - 0.36456).abs() < 1e-5,
        "glide travel: {:?}",
        w.player.velocity
    );
    // The server's cleared flag (0x80 gone), handled between ticks.
    w.player.fall_flying = false;
    w.player_movement_tick([0.0, 1.0], true).unwrap();
    assert!(!w.player.fall_flying);
    assert!(
        (w.player.velocity.y - 0.2788688).abs() < 1e-5,
        "air travel: {:?}",
        w.player.velocity
    );
}

/// Vanilla sprint is a state, not a held key: `LocalPlayer.aiStep` starts
/// it with the sprint key and stops it only on a vanilla stop condition.
/// Releasing the key while swimming keeps the sprint and its swim speed.
#[test]
#[ignore = "daily"]
fn a_sprint_survives_the_sprint_key_coming_up_while_swimming() {
    let Some(v) = crate::test_fixtures::vanilla() else {
        return;
    };
    let (assets, render, binding, resources) = (&v.assets, &v.render, &v.collision, &v.motion);
    let water = assets.registry.default_state("minecraft:water").unwrap();
    let forward = crate::sprint::Keys {
        forward: true,
        ..Default::default()
    };
    let sprinting = crate::sprint::Keys {
        sprint: true,
        ..forward
    };
    // The same swim with the sprint key held, and with the key released
    // once the sprint has started: the speed must not change.
    let mut swims = Vec::new();
    for release in [false, true] {
        let mut scene = World::test_scene(assets, render, 3).unwrap();
        for x in 19..=21 {
            for y in 4..=8 {
                for z in 19..=31 {
                    scene.set(x, y, z, water).unwrap();
                }
            }
        }
        let mut player = PlayerMotion::new(resources, Vec3::new(20.5, 4.0, 20.5)).unwrap();
        let mut w = MotionWorld {
            tag_items: None,
            block_registries: None,
            loop_context: crate::test_resources::server_loop_context(),
            damage_hooks: &crate::health::DamageHooks::NONE,
            entities: &[],
            player: &mut player,
            scene: &mut scene,
            assets,
            collision_binding: binding,
            resources,
            health: &resources.health,
        };
        let mut speed = Vec::new();
        for tick in 0..12 {
            // The key comes up on the fourth tick, after the sprint has
            // started and the player swims.
            let keys = if release && tick >= 4 {
                forward
            } else {
                sprinting
            };
            w.controlled_simulation_tick(keys).unwrap();
            speed.push(w.player.velocity.z);
        }
        assert!(
            w.player.sprinting,
            "the sprint state survives the sprint key in water"
        );
        assert!(w.player.swimming, "a sprinting player in water swims");
        swims.push(speed);
    }
    assert_eq!(
        swims[0], swims[1],
        "the swim speed must not drop when the sprint key comes up"
    );
}

/// Vanilla: `LivingEntity.jumpFromGround` adds its 0.2 forward impulse
/// while the sprint state holds, so a jump taken after the sprint key
/// comes up is still a sprint jump.
#[test]
#[ignore = "daily"]
fn a_sprint_jump_keeps_its_impulse_when_the_sprint_key_comes_up() {
    let Some(v) = crate::test_fixtures::vanilla() else {
        return;
    };
    let (assets, render, binding, resources) = (&v.assets, &v.render, &v.collision, &v.motion);
    let mut scene = World::test_scene(assets, render, 3).unwrap();
    let mut player = PlayerMotion::new(resources, Vec3::new(20.5, 4.0, 20.5)).unwrap();
    let mut w = MotionWorld {
        tag_items: None,
        block_registries: None,
        loop_context: crate::test_resources::server_loop_context(),
        damage_hooks: &crate::health::DamageHooks::NONE,
        entities: &[],
        player: &mut player,
        scene: &mut scene,
        assets,
        collision_binding: binding,
        resources,
        health: &resources.health,
    };
    let forward = crate::sprint::Keys {
        forward: true,
        ..Default::default()
    };
    let sprinting = crate::sprint::Keys {
        sprint: true,
        ..forward
    };
    for _ in 0..20 {
        w.controlled_simulation_tick(sprinting).unwrap();
    }
    assert!(w.player.ground.on_ground, "the player settles on the floor");
    assert!(w.player.sprinting, "the sprint key starts the sprint");
    let running = w.player.velocity.z;
    // The sprint key comes up and the player jumps.
    w.controlled_simulation_tick(crate::sprint::Keys {
        jump: true,
        ..forward
    })
    .unwrap();
    assert!(
        w.player.sprinting,
        "the sprint state survives the sprint key in the air"
    );
    assert!(
        w.player.velocity.z > running + 0.05,
        "the sprint jump keeps its forward impulse: {:?} vs {running}",
        w.player.velocity
    );
}

/// Vanilla `LocalPlayer.aiStep`: an item in use whose `use_effects` do not
/// allow sprinting (a raised shield) keeps the sprint key, and a
/// double-tap of forward, from starting a sprint; an item that allows it
/// (a spear) does not.
#[test]
#[ignore = "daily"]
fn an_item_in_use_stops_a_sprint_from_starting_unless_it_allows_sprinting() {
    let Some(v) = crate::test_fixtures::vanilla() else {
        return;
    };
    let (assets, render, binding, resources) = (&v.assets, &v.render, &v.collision, &v.motion);
    let mut scene = World::test_scene(assets, render, 3).unwrap();
    let mut player = PlayerMotion::new(resources, Vec3::new(20.5, 4.0, 20.5)).unwrap();
    let mut w = MotionWorld {
        tag_items: None,
        block_registries: None,
        loop_context: crate::test_resources::server_loop_context(),
        damage_hooks: &crate::health::DamageHooks::NONE,
        entities: &[],
        player: &mut player,
        scene: &mut scene,
        assets,
        collision_binding: binding,
        resources,
        health: &resources.health,
    };
    let forward = crate::sprint::Keys {
        forward: true,
        ..Default::default()
    };
    let sprint_key = crate::sprint::Keys {
        sprint: true,
        ..forward
    };
    w.player.item_use_speed = Some(0.2);
    w.player.item_use_slows_sprint = true;
    for _ in 0..10 {
        w.controlled_simulation_tick(sprint_key).unwrap();
    }
    assert!(!w.player.sprinting, "a raised shield stops the sprint key");
    // Forward, off, forward again: the double-tap would sprint.
    for keys in [forward, Default::default(), forward, forward] {
        w.controlled_simulation_tick(keys).unwrap();
    }
    assert!(!w.player.sprinting, "a raised shield stops a double-tap");
    // A spear's use_effects allow sprinting.
    w.player.item_use_speed = Some(1.0);
    w.player.item_use_slows_sprint = false;
    w.controlled_simulation_tick(sprint_key).unwrap();
    assert!(w.player.sprinting, "an item that can_sprint lets it start");
}

/// Vanilla `LocalPlayer.isSprintingPossible`: blindness
/// (`Player.isMobilityRestricted`) keeps the sprint key from starting a
/// sprint and stops a running one (`shouldStopRunSprinting`).
#[test]
#[ignore = "daily"]
fn blindness_stops_a_sprint_and_keeps_one_from_starting() {
    let Some(v) = crate::test_fixtures::vanilla() else {
        return;
    };
    let (assets, render, binding, resources) = (&v.assets, &v.render, &v.collision, &v.motion);
    let mut scene = World::test_scene(assets, render, 3).unwrap();
    let mut player = PlayerMotion::new(resources, Vec3::new(20.5, 4.0, 20.5)).unwrap();
    let mut w = MotionWorld {
        tag_items: None,
        block_registries: None,
        loop_context: crate::test_resources::server_loop_context(),
        damage_hooks: &crate::health::DamageHooks::NONE,
        entities: &[],
        player: &mut player,
        scene: &mut scene,
        assets,
        collision_binding: binding,
        resources,
        health: &resources.health,
    };
    let sprint_key = crate::sprint::Keys {
        forward: true,
        sprint: true,
        ..Default::default()
    };
    w.controlled_simulation_tick(sprint_key).unwrap();
    assert!(w.player.sprinting);
    w.player.mobility_restricted = true;
    w.controlled_simulation_tick(sprint_key).unwrap();
    assert!(!w.player.sprinting, "blindness stops a running sprint");
    for _ in 0..10 {
        w.controlled_simulation_tick(sprint_key).unwrap();
    }
    assert!(
        !w.player.sprinting,
        "blindness keeps the sprint key from starting one"
    );
    w.player.mobility_restricted = false;
    w.controlled_simulation_tick(sprint_key).unwrap();
    assert!(w.player.sprinting);
}

/// Vanilla `Player.getFlyingSpeed`: a flying player moves at the ability
/// speed, doubled while the sprint state holds. The sprint key starts the
/// state; releasing it does not change the speed.
#[test]
#[ignore = "daily"]
fn the_flight_speed_follows_the_sprint_state_not_the_sprint_key() {
    let Some(v) = crate::test_fixtures::vanilla() else {
        return;
    };
    let (assets, render, binding, resources) = (&v.assets, &v.render, &v.collision, &v.motion);
    let mut scene = World::test_scene(assets, render, 3).unwrap();
    let mut player = PlayerMotion::new(resources, Vec3::new(20.5, 10.0, 20.5)).unwrap();
    let mut w = MotionWorld {
        tag_items: None,
        block_registries: None,
        loop_context: crate::test_resources::server_loop_context(),
        damage_hooks: &crate::health::DamageHooks::NONE,
        entities: &[],
        player: &mut player,
        scene: &mut scene,
        assets,
        collision_binding: binding,
        resources,
        health: &resources.health,
    };
    w.player.may_fly = true;
    w.player.flying = true;
    let forward = crate::sprint::Keys {
        forward: true,
        ..Default::default()
    };
    let sprinting = crate::sprint::Keys {
        sprint: true,
        ..forward
    };
    assert_eq!(
        w.flying_speed().unwrap(),
        0.05,
        "a flying player without a sprint moves at the ability speed"
    );
    // The sprint key starts the sprint, and the state doubles the speed.
    w.controlled_simulation_tick(sprinting).unwrap();
    assert!(w.player.sprinting, "the sprint key starts the sprint");
    assert_eq!(
        w.flying_speed().unwrap(),
        0.1,
        "a sprinting player flies at twice the ability speed"
    );
    // Releasing the sprint key keeps the state, so the speed stays.
    w.controlled_simulation_tick(forward).unwrap();
    assert!(
        w.player.sprinting,
        "the sprint state survives the sprint key in the air"
    );
    assert_eq!(
        w.flying_speed().unwrap(),
        0.1,
        "the flight speed follows the sprint state, not the sprint key"
    );
}
/// #9858: `LivingEntity.tick` counts `fallFlyTicks` after `aiStep`, so
/// `updateFallFlying` sees last tick's count plus one: the glider wears
/// on the 20th glide tick, not the 19th.
#[test]
#[ignore = "daily"]
fn a_glider_wears_on_the_twentieth_glide_tick() {
    let Some(v) = crate::test_fixtures::vanilla() else {
        return;
    };
    let (assets, render, binding, resources) = (&v.assets, &v.render, &v.collision, &v.motion);
    let mut scene = World::test_scene(assets, render, 2).unwrap();
    let mut player = PlayerMotion::new(resources, Vec3::new(20.5, 100.0, 20.5)).unwrap();
    player.glider = true;
    player.fall_flying = true;
    let mut w = MotionWorld {
        tag_items: None,
        block_registries: None,
        loop_context: crate::test_resources::server_loop_context(),
        damage_hooks: &crate::health::DamageHooks::NONE,
        entities: &[],
        player: &mut player,
        scene: &mut scene,
        assets,
        collision_binding: binding,
        resources,
        health: &resources.health,
    };
    for tick in 1..=19 {
        w.player_movement_tick([0.0, 0.0], false).unwrap();
        assert!(w.player.fall_flying, "still gliding on tick {tick}");
        assert_eq!(w.player.glider_wear, 0, "no wear by tick {tick}");
    }
    w.player_movement_tick([0.0, 0.0], false).unwrap();
    assert_eq!(
        w.player.glider_wear, 1,
        "the 20th glide tick wears the glider"
    );
    assert_eq!(w.player.fall_fly_ticks, 20);
}
/// #9817: `LivingEntity.travelInAir`: a client (`level.isClientSide()`) whose
/// chunk below is not loaded skips gravity and falls at 0.1 a tick
/// (above `getMinY`), before the 0.98 vertical drag.
#[test]
#[ignore = "daily"]
fn a_client_over_an_unloaded_chunk_falls_at_a_tenth() {
    let Some(v) = crate::test_fixtures::vanilla() else {
        return;
    };
    let (assets, render, binding, resources) = (&v.assets, &v.render, &v.collision, &v.motion);
    for (client_side, want) in [
        (true, -0.1 * f64::from(0.98_f32)),
        (false, -0.0784000015258789),
    ] {
        let mut scene = World::test_scene(assets, render, 2).unwrap();
        // Far outside the test scene's chunks.
        let at = Vec3::new(10_000.5, 20.0, 10_000.5);
        assert!(!scene.chunks.contains_key(&(10_000 >> 4, 10_000 >> 4)));
        let mut player = PlayerMotion::new(resources, at).unwrap();
        player.client_side = client_side;
        MotionWorld {
            tag_items: None,
            block_registries: None,
            loop_context: crate::test_resources::server_loop_context(),
            damage_hooks: &crate::health::DamageHooks::NONE,
            entities: &[],
            player: &mut player,
            scene: &mut scene,
            assets,
            collision_binding: binding,
            resources,
            health: &resources.health,
        }
        .controlled_simulation_tick(Default::default())
        .unwrap();
        assert_eq!(player.velocity.y, want, "client_side={client_side}");
    }
}
/// `LocalPlayer.isSuppressingSlidingDownLadder` is `!abilities.flying && super...()`, where
/// `LivingEntity`'s is `isShiftKeyDown()`: a flying player on the client keeps sliding down a
/// ladder whether it sneaks or not. The server's player (`ServerPlayer` has no override) only
/// looks at the sneak.
#[test]
#[ignore = "daily"]
fn a_flying_client_does_not_stop_sliding_down_a_ladder_by_sneaking() {
    let Some(v) = crate::test_fixtures::vanilla() else {
        return;
    };
    let (assets, render, binding, resources) = (&v.assets, &v.render, &v.collision, &v.motion);
    // (client_side, flying, sneaking, suppressing)
    for (client_side, flying, sneaking, want) in [
        (true, false, true, true),
        (true, false, false, false),
        (true, true, true, false),
        (true, true, false, false),
        (false, false, true, true),
        (false, true, true, true),
        (false, true, false, false),
    ] {
        let mut scene = World::test_scene(assets, render, 2).unwrap();
        let mut player = PlayerMotion::new(resources, Vec3::new(0.5, 64.0, 0.5)).unwrap();
        player.client_side = client_side;
        player.flying = flying;
        player.shift_key_down = sneaking;
        let mut w = MotionWorld {
            tag_items: None,
            block_registries: None,
            loop_context: crate::test_resources::server_loop_context(),
            damage_hooks: &crate::health::DamageHooks::NONE,
            entities: &[],
            player: &mut player,
            scene: &mut scene,
            assets,
            collision_binding: binding,
            resources,
            health: &resources.health,
        };
        assert_eq!(
            w.suppressing_ladder_slide().unwrap(),
            want,
            "client_side={client_side} flying={flying} sneaking={sneaking}"
        );
    }
}

/// `Player.getBlockSpeedFactor`: `!abilities.flying && !isFallFlying() ?
/// super.getBlockSpeedFactor() : 1.0F` (#16176). A creative player flying
/// at y -59.8 over soul sand (its top at -60.125) or gliding there moves as
/// it does over grass; walking on the soul sand it keeps 0.4 of its speed.
#[test]
#[ignore = "daily"]
fn a_flying_or_gliding_player_is_not_slowed_by_soul_sand() {
    let Some(v) = crate::test_fixtures::vanilla() else {
        return;
    };
    let (assets, render, binding, resources) = (&v.assets, &v.render, &v.collision, &v.motion);
    let mut scene = World::test_scene(assets, render, 2).unwrap();
    // How much of a 0.1 step east the move leaves in the velocity.
    let mut kept = |floor: &str, y: f64, flying: bool, gliding: bool| {
        let state = assets.registry.default_state(floor).unwrap();
        scene.set(20, -61, 20, state).unwrap();
        let mut player = PlayerMotion::new(resources, Vec3::new(20.5, y, 20.5)).unwrap();
        (player.may_fly, player.flying) = (flying, flying);
        (player.glider, player.fall_flying) = (gliding, gliding);
        player.velocity = Vec3::new(0.1, 0.0, 0.0);
        let mut w = MotionWorld {
            tag_items: None,
            block_registries: None,
            loop_context: crate::test_resources::server_loop_context(),
            damage_hooks: &crate::health::DamageHooks::NONE,
            entities: &[],
            player: &mut player,
            scene: &mut scene,
            assets,
            collision_binding: binding,
            resources,
            health: &resources.health,
        };
        w.move_self(&mut MoveGate::new(), Vec3::new(0.1, 0.0, 0.0))
            .unwrap();
        w.player.velocity.x / 0.1
    };
    let (soul_sand, grass) = ("minecraft:soul_sand", "minecraft:grass_block");
    assert_eq!(kept(grass, -59.8, true, false), 1.0);
    assert_eq!(kept(soul_sand, -59.8, true, false), 1.0, "flying");
    assert_eq!(kept(soul_sand, -59.8, false, true), 1.0, "gliding");
    let walking = kept(soul_sand, -60.125, false, false);
    assert!((walking - 0.4).abs() < 1.0e-6, "walking: {walking}");
}
