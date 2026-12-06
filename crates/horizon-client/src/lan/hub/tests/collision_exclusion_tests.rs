//! arismoko/horizon#3717: a mod's collision exclusions on both sides of a guest's moves. Its client walks through
//! a wall where the boxes are, and the server checks each of those moves through its own copy of
//! the same boxes: it accepts them, and refuses the move into the wall once the boxes are gone.
use super::*;

/// The opening: the wall's block column at x 22, z 20, from the floor up two blocks.
const OPENING: [[f64; 6]; 1] = [[22.0, 5.0, 20.0, 23.0, 7.0, 21.0]];

#[test]
fn a_change_of_level_and_a_respawn_clear_a_guests_exclusions() {
    let (mut hub, _rx) = hub_with_a_guest();
    let mut world = World::new(horizon_world::registry::BlockStateId(0), 0);
    let mut next_entity = 2;
    let border = crate::worldborder::WorldBorder::default();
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
        collision: None,
        border: &border,
        streaming: None,
    };
    let boxes = |hub: &Hub| hub.guests[0].collision_exclusions.boxes().len();
    hub.guests
        .update(0, |g| g.collision_exclusions.set(&OPENING))
        .unwrap();
    assert_eq!(boxes(&hub), 1);
    hub.change_level(0, [100.5, 49.0, 0.5], 0.0, None, false, 0, &ctx);
    assert_eq!(boxes(&hub), 0, "a change of level");
    hub.guests
        .update(0, |g| g.collision_exclusions.set(&OPENING))
        .unwrap();
    hub.respawn(0, [0.5, 64.0, 0.5], None, &ctx);
    assert_eq!(boxes(&hub), 0, "a respawn");
}
