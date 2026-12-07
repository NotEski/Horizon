//! Vanilla's floating kick (`tick_floating`) for a client that can't fall: one whose last move
//! before a teleport or a respawn hovered, and one on its loading screen or in a chunk it wasn't
//! sent yet.
use super::ground_claim_tests::air_only;
use super::pending_move_tests::with_input_context;
use super::*;
use horizon_world::{
    block_collision::BlockCollisionRegistry, collision::CachedCollisionRegistry,
    registry::BlockStateId,
};
use std::sync::Arc;

/// Guest 0 hovers until it is kicked or `ticks` pass: whether it was kicked.
fn kicked_after(hub: &mut Hub, ticks: u32) -> bool {
    let mut events = Vec::new();
    for _ in 0..ticks {
        hub.tick_floating(0, &mut events);
    }
    !events.is_empty()
}

#[test]
fn a_teleport_or_a_respawn_ends_the_floating_of_the_move_before() {
    // `/rtp` (a command's teleport), a plugin's, an End gateway's and a respawn, each taken after
    // 79 ticks of hovering: the moves until the client confirms are dropped, so the floating of
    // the last one went on into the 81st tick.
    let teleports: [fn(&mut Hub); 4] = [
        |hub| hub.teleport_command(0, [1000.5, 64.0, 1000.5], [false; 3]),
        |hub| hub.teleport(0, Some([1000.5, 64.0, 1000.5])),
        |hub| hub.teleport_keeping_motion(0, [1000.5, 64.0, 1000.5]),
        |hub| with_input_context(|ctx| hub.respawn(0, [0.5, 64.0, 0.5], None, ctx)),
    ];
    for (k, teleport) in teleports.into_iter().enumerate() {
        let (mut hub, _rx) = hub_with_a_guest();
        hub.guests.update(0, |g| {
            g.client_is_floating = true;
            g.above_ground_ticks = 79;
        });
        teleport(&mut hub);
        assert!(!hub.guests[0].client_is_floating, "teleport {k}");
        assert!(!kicked_after(&mut hub, 100), "teleport {k}");
    }
    // A teleport sent again (a refused move) is no `teleportTo`: the flying ticks go on.
    let (mut hub, _rx) = hub_with_a_guest();
    hub.guests.update(0, |g| {
        g.client_is_floating = true;
        g.above_ground_ticks = 79;
    });
    hub.resend_teleport(0, None);
    assert!(kicked_after(&mut hub, 2));
}

#[test]
fn a_client_that_cant_fall_yet_is_not_floating() {
    let (registry, table) = air_only();
    let cached = CachedCollisionRegistry::from_nbt(&table, &registry).unwrap();
    let collision = BlockCollisionRegistry::new(Arc::new(cached)).unwrap();
    let mut world = World::new(BlockStateId(0), 0);
    world
        .chunks
        .insert((0, 0), Arc::new(crate::chunk::Chunk::empty(0, 0)));
    let (mut next_entity, border) = (2, crate::worldborder::WorldBorder::default());
    let ctx = TickCtx {
        sea_level: 63,
        world: &mut world,
        entities: &[],
        next_entity: &mut next_entity,
        spawn: [0.5, 64.0, 0.5],
        spawn_angle: [0.0; 2],
        spawn_dimension: "minecraft:overworld",
        difficulty: 2,
        difficulty_locked: false,
        clock_rate: 1.0,
        tick_rate: 20.0,
        tick_frozen: false,
        tick_steps: Default::default(),
        collision: Some(&collision),
        border: &border,
        streaming: None,
    };
    // A survival guest standing still in the air at (0.5, 64, 0.5): on its loading screen, in a
    // chunk it wasn't sent, and, once neither, floating.
    for (loading, sent, floating) in [
        (true, true, false),
        (false, false, false),
        (false, true, true),
    ] {
        let (mut hub, _rx) = hub_with_a_guest();
        hub.guests.update(0, |g| {
            g.position = [0.5, 64.0, 0.5];
            g.loading = loading;
            if sent {
                g.sent_chunks.insert((0, 0));
            }
        });
        let mut events = Vec::new();
        let at = [0.5, 64.0, 0.5];
        hub.position_change(
            0,
            at,
            (0.0, 0.0),
            0,
            (true, true),
            Hearing::Heard,
            &ctx,
            &mut events,
        );
        let g = &hub.guests[0];
        assert_eq!(
            g.client_is_floating, floating,
            "loading {loading}, sent {sent}"
        );
    }
}
