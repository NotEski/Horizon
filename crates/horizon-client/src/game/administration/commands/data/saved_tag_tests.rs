use super::*;
use crate::game::{Audio, Options, Progress, Settings, load_resources};
use horizon_client::motion::PlayerMotion;
use horizon_core::geometry::Vec3;

/// A server-side game that runs commands, its world in a scratch folder.
pub(super) fn with_command_game(name: &str, test: impl FnOnce(&mut Game<'_>)) {
    let root = std::path::PathBuf::from(std::env::var_os("HORIZON_TEST_RESOURCES").unwrap());
    let settings = Settings::default();
    let loaded = load_resources(
        horizon_assets::resource_source::ResourceRoot::directory(root.clone()),
        Vec::new(),
        None,
        &root,
        &settings,
        std::time::Instant::now(),
        false,
        crate::game::execution_role::ExecutionRole::IntegratedServer,
        &Progress::new(),
        &mut |_, _| unreachable!(),
    )
    .unwrap();
    let mut options = Options::parse(std::iter::empty()).unwrap().unwrap();
    options.resources = root.clone();
    options.execution_role = crate::game::execution_role::ExecutionRole::IntegratedServer;
    let mut game = Game::new(
        &loaded.resources,
        loaded.pack,
        loaded.gui.unwrap(),
        options,
        settings,
        Audio::silent(&horizon_assets::resource_source::ResourceSource::directory(
            root.clone(),
        )),
        None,
    )
    .unwrap();
    let scratch = std::env::temp_dir().join(format!(
        "horizon-saved-{name}-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    std::fs::create_dir_all(&scratch).unwrap();
    game.world_root = scratch.clone();
    game.player = Some(PlayerMotion::new(game.motion, Vec3::new(10.5, 200.0, 0.5)).unwrap());
    game.reset_entity_residency();
    game.native_lifecycle
        .begin_open(mod_api::Authority::IntegratedServer);
    crate::game::native_entity_refs::tests::bind_local_player(&mut game, 1, 1);
    game.build_registries();
    game.set_allow_commands(true);
    test(&mut game);
    drop(game);
    std::fs::remove_dir_all(scratch).unwrap();
}

/// `/data get` on a cloud that was never saved shows `Entity.saveWithoutId`'s
/// common fields, as 26.3 prints them (#13057).
#[test]
#[ignore = "daily"]
fn a_live_area_effect_cloud_reads_with_the_common_entity_fields() {
    with_command_game("cloud", |game| {
        assert!(game.run_command("summon area_effect_cloud 4.5 200 4.5 {UUID:[I;328,0,0,3]}"));
        let target = game.target_with_uuid([328, 0, 0, 3]).unwrap();
        let read = game.data_of(&DataRef::Entity(target)).unwrap();
        let zero = Tag::Double(0);
        assert_eq!(read.get("Motion"), Some(&Tag::List(vec![zero.clone(); 3])));
        assert_eq!(read.get("fall_distance"), Some(&zero));
        assert_eq!(read.get("Air"), Some(&Tag::Short(300)));
        assert_eq!(read.get("OnGround"), Some(&Tag::Byte(0)));
        assert_eq!(read.get("Invulnerable"), Some(&Tag::Byte(0)));
        assert_eq!(read.get("PortalCooldown"), Some(&Tag::Int(0)));
    });
}

