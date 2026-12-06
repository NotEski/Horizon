use horizon_core::geometry::Vec3;
use std::sync::Arc;

#[test]
fn hostile_mobs_in_non_entity_ticking_chunks_do_not_despawn() {
    if std::env::var_os("HORIZON_TEST_RESOURCES").is_none() {
        return;
    }
    let mut game = crate::game::native_machines::tests::server_game();
    game.build_registries();
    game.set_allow_commands(true);
    // The unopened fixture starts in Peaceful, which refuses /summon zombie.
    assert!(game.run_command("difficulty normal"));
    game.player = Some(
        horizon_client::motion::PlayerMotion::new(game.motion, Vec3::new(0.5, 65.0, 0.5))
            .unwrap(),
    );
    game.settings.simulation_distance = 4;
    game.settings.render_distance = 24;
    let cx = 20;
    let pos_x = (cx * 16 + 8) as f64;
    game.world.chunks.insert(
        (cx, 0),
        Arc::new(horizon_client::chunk::Chunk::empty(cx, 0)),
    );
    assert!(game.run_command(&format!(
        "summon zombie {pos_x} 65.0 8.5 {{UUID:[I;16553,0,0,1],PersistenceRequired:0b}}"
    )));
    let mob_id = game
        .mobs
        .iter()
        .find(|m| game.persist.uuid_of(m.id) == Some([16553, 0, 0, 1]))
        .map(|m| m.id)
        .expect("zombie spawned");

    // The unopened server has no ticket levels yet. Establish the player's
    // real loading/simulation boundary before ticking the distant zombie.
    game.update_chunk_tickets();
    assert!(game.entity_ticking_area()(0, 0));
    assert!(game.world.loaded(pos_x as i32, 8));
    assert!(!game.entity_ticking_area()(pos_x as i32, 8));

    game.tick_creature_entities().unwrap();

    assert!(
        game.mobs.iter().any(|m| m.id == mob_id),
        "hostile mob in non-entity-ticking chunk must not despawn (#16553)"
    );
}
