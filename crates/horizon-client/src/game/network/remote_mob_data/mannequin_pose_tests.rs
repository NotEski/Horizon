//! A mannequin is drawn in its `pose` (horizon-rust/horizon#21331): crouching
//! bent (Entity.isCrouching is the pose), swimming and fall_flying lying
//! forward (LivingEntity.isVisuallySwimming), sleeping on its back the way its
//! body faces when no bed gives the direction (LivingEntityRenderer.setupRotations).
use super::super::lan;
use super::apply;
use super::tests::fixture_mob;
use horizon_client::lan::data::SyncData;
use horizon_client::mobs::Mob;
use horizon_client::pose::Pose;
use horizon_protocol::entity_data::{Value, serializer};
use horizon_protocol::registry::Builtin;

const POSES: [(&str, Pose); 5] = [
    ("standing", Pose::Standing),
    ("crouching", Pose::Crouching),
    ("swimming", Pose::Swimming),
    ("fall_flying", Pose::FallFlying),
    ("sleeping", Pose::Sleeping),
];

/// A mannequin as a client spawns it, its body turned to `body` degrees.
fn client(body: f32) -> Mob {
    let mut m = fixture_mob("minecraft:mannequin");
    super::client_defaults(&mut m);
    (m.body_yaw, m.previous_body_yaw) = (body, body);
    m
}

/// `tick_entities`' per tick avatar step, long enough for a full swim amount.
fn settle(m: &mut Mob) {
    for _ in 0..12 {
        m.tick_avatar_pose(false);
    }
}

/// The axis the drawn model's height runs along (the model space is flipped,
/// so only the axis is compared, not its sign).
fn model_up(m: &Mob) -> glam::Vec3 {
    horizon_client::mobs::render::base_transform_at(m, 1.0, glam::Mat4::IDENTITY)
        .transform_vector3(glam::Vec3::Y)
        .normalize()
}

/// The drawn state a mannequin in `pose` must have.
fn assert_drawn(m: &Mob, pose: Pose, body: f32, case: &str) {
    assert_eq!(m.extra.avatar_pose, pose, "{case}: the pose arrived");
    assert_eq!(
        m.extra.crouching,
        pose == Pose::Crouching,
        "{case}: the model crouches with the pose"
    );
    let lying_forward = matches!(pose, Pose::Swimming | Pose::FallFlying);
    let swim = if lying_forward { 1.0 } else { 0.0 };
    assert_eq!(m.extra.swim.amount(1.0), swim, "{case}: swim amount");
    let up = model_up(m);
    match pose {
        Pose::Standing | Pose::Crouching => assert!(up.y.abs() > 0.99, "{case}: upright, {up}"),
        Pose::Sleeping => {
            // No bed: the body yaw takes the place of the bed's angle
            // (`sleep_pose`: north 270, south 90, west 0, east 180). The same
            // mannequin in such a bed must lie the same way round.
            let code = match body as i32 {
                270 => 1,
                90 => 2,
                0 => 3,
                180 => 4,
                _ => panic!("{case}: no bed faces {body}"),
            };
            let mut in_bed = m.clone();
            in_bed.extra.ints[1] = code;
            let axes = |m: &Mob| {
                let t =
                    horizon_client::mobs::render::base_transform_at(m, 1.0, glam::Mat4::IDENTITY);
                [glam::Vec3::X, glam::Vec3::Y, glam::Vec3::Z].map(|v| t.transform_vector3(v))
            };
            for (got, want) in axes(m).into_iter().zip(axes(&in_bed)) {
                assert!((got - want).length() < 1.0e-4, "{case}: {got} != {want}");
            }
        }
        _ => assert!(up.y.abs() < 1.0e-4, "{case}: lying forward, {up}"),
    }
}

/// Single player: the integrated server loads the pose from NBT and sends it
/// as `DATA_POSE` (`mob_meta`), and the window's client copy draws it.
#[test]
fn a_mannequin_loaded_with_a_pose_is_drawn_in_it() {
    let kind = fixture_mob("minecraft:mannequin").kind.clone();
    let types = [("minecraft:mannequin".to_string(), kind)].into();
    let sync = SyncData::empty();
    for (body, (name, pose)) in [0.0, 90.0, 180.0, 270.0]
        .into_iter()
        .flat_map(|b| POSES.map(|p| (b, p)))
    {
        let tag = horizon_core::nbt::parse_snbt(&format!(
            "{{id:\"minecraft:mannequin\",pose:\"{name}\"}}"
        ))
        .unwrap()
        .0;
        let server = horizon_client::entity_nbt::mob_from_nbt(&tag, &types, 1, None).unwrap();
        let (mut meta, mut defaults) = (Vec::new(), Vec::new());
        lan::mob_meta_sync(
            &server,
            &sync,
            Vec::new(),
            None,
            0,
            &mut meta,
            &mut defaults,
        );
        let mut m = client(body);
        apply(&mut m, &meta, &Builtin::default(), 99);
        settle(&mut m);
        assert_drawn(&m, pose, body, &format!("nbt {name} at {body}"));
    }
}

/// A server's mannequin: `DATA_POSE` alone sets the drawn pose, and the
/// shared flags' fall-flying bit glides it as it does a player.
#[test]
fn a_servers_mannequin_pose_reaches_its_drawn_state() {
    for (name, pose) in POSES {
        let mut m = client(90.0);
        let values = [(6, serializer::POSE, Value::Id(pose.id()))];
        apply(&mut m, &values, &Builtin::default(), 99);
        settle(&mut m);
        assert_drawn(&m, pose, 90.0, &format!("server {name}"));
        // Back to standing: the pose's drawn state goes with it.
        let values = [(6, serializer::POSE, Value::Id(0))];
        apply(&mut m, &values, &Builtin::default(), 99);
        settle(&mut m);
        assert_drawn(&m, Pose::Standing, 90.0, &format!("server {name} stood up"));
    }
    let mut m = client(0.0);
    let values = [(0, serializer::BYTE, Value::Byte(-128))];
    apply(&mut m, &values, &Builtin::default(), 99);
    assert!(m.extra.fall_flying, "Entity.isFallFlying from flag 7");
}
