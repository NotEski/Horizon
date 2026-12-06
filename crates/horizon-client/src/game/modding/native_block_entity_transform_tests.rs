//! Placement exercises the real processor and the game-side registration bridge.
use super::native_block_entity_transform::prepare;
use horizon_core::nbt::{Compound, Tag};
use horizon_world::{
    registry::{BlockRegistry, BlockStateId},
    worldgen::{
        anchor::WorldGenerationContext,
        feature::FeatureWorld,
        placement::{PlacementContext, PlacementQueryError},
        structure::{
            Mirror, Rotation, StateTransforms, StructureResources, StructureTemplate,
            processor::{PlaceSettings, place_in_world},
        },
    },
};
use std::sync::{Arc, Mutex};

type Calls = Arc<Mutex<Vec<mod_api::StructureTransform>>>;
struct Registration(Calls);
#[mod_api::__subscriptions]
impl mod_api::Hooks for Registration {
    fn register(&self, r: &mut dyn mod_api::Registrar, _: &mod_api::RegistrationContext) {
        let calls = self.0.clone();
        r.block_entity_type("machine")
            .transform(move |data: &Compound, t: mod_api::StructureTransform| {
                calls.lock().unwrap().push(t);
                let mut data = data.clone();
                let facing = match data.get(&"facing".into()) {
                    Some(Tag::String(s)) => s.to_string().unwrap(),
                    _ => return Err(mod_api::TransformRefusal::new("missing facing")),
                };
                let facing = match (t.mirror, facing.as_str()) {
                    (mod_api::StructureMirror::LeftRight, "north") => "south",
                    (mod_api::StructureMirror::LeftRight, "south") => "north",
                    (mod_api::StructureMirror::FrontBack, "east") => "west",
                    (mod_api::StructureMirror::FrontBack, "west") => "east",
                    (_, f) => f,
                };
                let directions = ["north", "east", "south", "west"];
                let index = directions.iter().position(|f| *f == facing).unwrap();
                let turns = match t.rotation {
                    mod_api::StructureRotation::None => 0,
                    mod_api::StructureRotation::Clockwise90 => 1,
                    mod_api::StructureRotation::Clockwise180 => 2,
                    mod_api::StructureRotation::Counterclockwise90 => 3,
                    _ => unreachable!(),
                };
                data.insert(
                    "facing".into(),
                    Tag::String(directions[(index + turns) % 4].into()),
                );
                Ok(data)
            })
            .build();
        r.block_entity_type("hostile")
            .transform(|_: &Compound, _: mod_api::StructureTransform| {
                Ok([
                    ("id".into(), Tag::String("minecraft:chest".into())),
                    ("facing".into(), Tag::String("east".into())),
                ]
                .into())
            })
            .build();
        r.block_entity_type("plain").build();
        r.block_entity_type("refuses")
            .transform(|_: &Compound, _: mod_api::StructureTransform| {
                Err(mod_api::TransformRefusal::new("fixture refusal"))
            })
            .build();
        r.block_entity_type("too_deep")
            .transform(|_: &Compound, _: mod_api::StructureTransform| {
                let mut tag = Tag::Byte(1);
                for _ in 0..514 {
                    tag = Tag::Compound([("child".into(), tag)].into());
                }
                Ok([("nested".into(), tag)].into())
            })
            .build();
        r.block_entity_type("panics")
            .transform(
                |_: &Compound,
                 _: mod_api::StructureTransform|
                 -> Result<Compound, mod_api::TransformRefusal> {
                    panic!("fixture panic")
                },
            )
            .build();
    }
}
struct World {
    state: BlockStateId,
    stored: Option<Compound>,
}
impl FeatureWorld for World {
    type Error = PlacementQueryError;
    fn block(&mut self, _: [i32; 3]) -> Result<BlockStateId, Self::Error> {
        Ok(self.state)
    }
    fn set_block(&mut self, _: [i32; 3], state: BlockStateId, _: i32) -> Result<bool, Self::Error> {
        self.state = state;
        Ok(true)
    }
}
impl PlacementContext for World {
    fn set_block_entity(&mut self, _: [i32; 3], data: Compound) -> Result<(), PlacementQueryError> {
        assert_ne!(self.state, BlockStateId(1));
        self.stored = Some(data);
        Ok(())
    }
    fn generation(&self) -> WorldGenerationContext {
        WorldGenerationContext::new(0, 256, 63)
    }
    fn min_y(&mut self) -> Result<i32, PlacementQueryError> {
        Ok(0)
    }
    fn height(
        &mut self,
        _: horizon_world::heightmap::HeightmapType,
        _: i32,
        _: i32,
    ) -> Result<i32, PlacementQueryError> {
        Ok(64)
    }
}
const NAMES: [&str; 6] = [
    "minecraft:air",
    "minecraft:barrier",
    "test:north",
    "test:east",
    "test:south",
    "test:west",
];
fn resources(dir: &std::path::Path) -> StructureResources {
    let registry = BlockRegistry::from_nbt(&Tag::compound([
        ("DataVersion", Tag::Int(horizon_core::version::DATA_VERSION)),
        (
            "states",
            Tag::List(
                NAMES
                    .iter()
                    .map(|n| Tag::compound([("id", Tag::String((*n).into()))]))
                    .collect(),
            ),
        ),
        (
            "defaults",
            Tag::compound(NAMES.iter().zip(0..).map(|(n, i)| (*n, Tag::Int(i)))),
        ),
    ]))
    .unwrap();
    // Hand-written vanilla north/east/south/west transforms; barrier and air stay fixed.
    let transforms = StateTransforms::from_json(
        r#"{
        "rotate":[[0,0,0],[1,1,1],[3,4,5],[4,5,2],[5,2,3],[2,3,4]],
        "mirror":[[0,0],[1,1],[4,2],[3,5],[2,4],[5,3]],
        "full_block":[false,true,false,false,false,false],
        "loot_containers":[],"block_entities":{}}
    "#,
        6,
    )
    .unwrap();
    StructureResources::new(
        Box::leak(Box::new(registry)),
        transforms,
        dir,
        Default::default(),
        &Default::default(),
    )
}
fn place(
    resources: &StructureResources,
    id: &str,
    facing: &str,
    rotation: Rotation,
    mirror: Mirror,
) -> (World, Compound) {
    place_block(
        resources,
        id,
        facing,
        &format!("test:{facing}"),
        rotation,
        mirror,
    )
}
fn place_block(
    resources: &StructureResources,
    id: &str,
    facing: &str,
    block: &str,
    rotation: Rotation,
    mirror: Mirror,
) -> (World, Compound) {
    let data: Compound = [
        ("id".into(), Tag::String(id.into())),
        ("facing".into(), Tag::String(facing.into())),
        ("x".into(), Tag::Int(3)),
        ("y".into(), Tag::Int(64)),
        ("z".into(), Tag::Int(5)),
        ("bits".into(), Tag::Float(0x7fc00001)),
        (
            "utf16".into(),
            Tag::String(horizon_core::nbt::JavaString(vec![0xd800])),
        ),
    ]
    .into();
    let tag = Tag::compound([
        ("size", Tag::List(vec![Tag::Int(1); 3])),
        (
            "palette",
            Tag::List(vec![Tag::compound([("Name", Tag::String(block.into()))])]),
        ),
        (
            "blocks",
            Tag::List(vec![Tag::compound([
                ("pos", Tag::List(vec![Tag::Int(0); 3])),
                ("state", Tag::Int(0)),
                ("nbt", Tag::Compound(data.clone())),
            ])]),
        ),
    ]);
    let template = StructureTemplate::from_nbt(&tag, resources.registry, &resources.transforms);
    let mut world = World {
        state: BlockStateId(0),
        stored: None,
    };
    let mut settings = PlaceSettings::new(rotation);
    settings.mirror = mirror;
    settings.known_shape = true;
    settings.waterlogging = false;
    assert!(
        place_in_world(
            &mut world,
            resources,
            &template,
            [3, 64, 5],
            [3, 64, 5],
            &mut settings,
            None,
            2
        )
        .unwrap()
    );
    (world, data)
}

#[test]
fn structure_transform_unregistered_path_keeps_data_without_an_adapter() {
    let dir = tempfile::tempdir().unwrap();
    let resources = resources(dir.path());
    assert!(
        resources
            .registry
            .structure_block_entity_transform
            .get()
            .is_none()
    );
    let (world, original) = place(
        &resources,
        "test:machine",
        "north",
        Rotation::Clockwise90,
        Mirror::FrontBack,
    );
    assert_eq!(world.state, BlockStateId(3));
    assert_eq!(world.stored, Some(original));
}

#[test]
fn structure_transform_hostile_output_keeps_original_identity() {
    let mods: mod_api::Mods = vec![mod_api::ModEntry::new(
        "test",
        Box::new(Registration(Calls::default())),
    )]
    .into();
    mod_platform::testing::with_mods(mods.clone(), || {
        mod_platform::__private::part_tests::install_parts_fixture(&mods).unwrap();
        let dir = tempfile::tempdir().unwrap();
        let resources = resources(dir.path());
        prepare(resources.registry);
        let (world, _) = place(
            &resources,
            "test:hostile",
            "north",
            Rotation::Clockwise90,
            Mirror::None,
        );
        let stored = world.stored.unwrap();
        assert_eq!(
            stored,
            [
                ("id".into(), Tag::String("test:hostile".into())),
                ("x".into(), Tag::Int(3)),
                ("y".into(), Tag::Int(64)),
                ("z".into(), Tag::Int(5)),
                ("facing".into(), Tag::String("east".into())),
            ]
            .into()
        );
    });
}
