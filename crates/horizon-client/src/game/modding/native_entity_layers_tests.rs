//! `register_entity_layers` on the client (arismoko/horizon#860 stage 2): the event tells what renderers this load
//! built and refuses a target that is no living entity type by name; a living type's layers draw
//! over it in the order they were added, a player's are its model's, a type with none draws none,
//! and a failing layer is dropped until a resource reload adds it again.
use super::entity_type_rows::EntityTypeRows;
use super::native_entity_layers::LayerRegistration;
use mod_api::{
    BlockEntityDrawContext, EntityLayers, EntityRenderLayer, EntityRenderState, EntityRenderer,
    LayerTarget, PlayerModel, PosedParts,
};
use std::{
    collections::BTreeMap,
    sync::{
        Arc,
        atomic::{AtomicU32, Ordering},
    },
};

/// A load's entity types: a boat, a zombie, an armour stand, the ender dragon, the player and a mod's
/// living type.
fn rows() -> EntityTypeRows {
    EntityTypeRows::parse(
        br#"{"minecraft:oak_boat": {"width": 1.375},
             "minecraft:zombie": {"attributes": {}},
             "minecraft:armor_stand": {"attributes": {}},
             "minecraft:ender_dragon": {"attributes": {}},
             "minecraft:player": {"attributes": {}},
             "ruby:golem": {"template": "minecraft:zombie", "attributes": {}}}"#,
    )
}

/// The living types drawn as mobs, where layers run: not the armour stand or the ender dragon.
fn routed(id: &str) -> bool {
    ["minecraft:zombie", "ruby:golem"].contains(&id)
}

/// Draws one stone quad a block wide, `height` blocks above the entity's feet; refuses its first
/// `refuse` calls with an `Err`. `calls` counts the calls.
struct Raised {
    height: f32,
    refuse: u32,
    calls: AtomicU32,
    /// The entity id of the last call.
    id: AtomicU32,
}
impl Raised {
    fn new(height: f32) -> Arc<Self> {
        Self::refusing(height, 0)
    }
    fn refusing(height: f32, refuse: u32) -> Arc<Self> {
        Arc::new(Self {
            height,
            refuse,
            calls: AtomicU32::new(0),
            id: AtomicU32::new(u32::MAX),
        })
    }
}
impl EntityRenderLayer for Raised {
    fn submit(
        &self,
        entity: &EntityRenderState,
        _: Option<&PosedParts>,
        draw: &mut dyn BlockEntityDrawContext,
    ) -> Result<(), String> {
        let call = self.calls.fetch_add(1, Ordering::Relaxed);
        self.id.store(entity.id, Ordering::Relaxed);
        let (low, high) = (self.height, self.height + 1.0);
        let corners = [
            [0.0, high, 0.0],
            [0.0, low, 0.0],
            [1.0, low, 0.0],
            [1.0, high, 0.0],
        ];
        draw.quad("block/stone", corners, [0.0, 0.0, 16.0, 16.0], 0xFF_FFFF);
        if call < self.refuse {
            return Err("refused this frame".into());
        }
        Ok(())
    }
}

#[test]
fn the_event_tells_the_renderers_this_load_built() {
    let rows = rows();
    let mut renderers: BTreeMap<String, Arc<dyn EntityRenderer>> = BTreeMap::new();
    struct Nothing;
    impl EntityRenderer for Nothing {
        fn submit(
            &self,
            _: &EntityRenderState,
            _: &mut dyn BlockEntityDrawContext,
        ) -> Result<(), String> {
            Ok(())
        }
    }
    renderers.insert("ruby:golem".into(), Arc::new(Nothing));
    renderers.insert("nope:ghost".into(), Arc::new(Nothing));
    let event = LayerRegistration::new(&rows, &renderers, &routed);
    assert_eq!(
        event.entity_types(),
        [
            "minecraft:armor_stand",
            "minecraft:ender_dragon",
            "minecraft:oak_boat",
            "minecraft:zombie",
            "ruby:golem"
        ]
    );
    assert!(
        event.is_living("minecraft:armor_stand"),
        "living, whatever its route"
    );
    assert!(event.is_living("minecraft:zombie"));
    assert!(event.is_living("ruby:golem"));
    assert!(!event.is_living("minecraft:oak_boat"));
    assert!(!event.is_living("minecraft:player"));
    assert!(!event.is_living("nope:ghost"));
    assert_eq!(
        event.player_models(),
        [PlayerModel::Wide, PlayerModel::Slim]
    );
    assert!(event.has_mod_renderer("ruby:golem"));
    assert!(!event.has_mod_renderer("minecraft:zombie"));
    assert!(!event.has_mod_renderer("nope:ghost"), "no entity type");
}

#[test]
fn a_target_that_is_no_living_entity_type_is_refused_by_name() {
    let rows = rows();
    let renderers = BTreeMap::new();
    let mut event = LayerRegistration::new(&rows, &renderers, &routed);
    let mut add = |target: &str| event.add(LayerTarget::Entity(target.into()), Raised::new(1.0));
    assert_eq!(
        add("minecraft:oak_boat"),
        Err("the entity layer for minecraft:oak_boat is refused: its renderer is not a living entity's, and only those take layers".into())
    );
    assert_eq!(
        add("nope:ghost"),
        Err("the entity layer for nope:ghost is refused: it is no entity type".into())
    );
    assert_eq!(
        add("minecraft:player"),
        Err("the entity layer for minecraft:player is refused: a player takes layers through its model (wide or slim)".into())
    );
    assert_eq!(
        add("minecraft:armor_stand"),
        Err("the entity layer for minecraft:armor_stand is refused: it draws through a route of its own, which does not run layers yet".into())
    );
    assert_eq!(
        add("minecraft:ender_dragon"),
        Err("the entity layer for minecraft:ender_dragon is refused: it draws through a route of its own, which does not run layers yet".into())
    );
    assert_eq!(add("minecraft:zombie"), Ok(()));
    assert_eq!(add("ruby:golem"), Ok(()), "a mod's living type");
    assert_eq!(
        event.add(LayerTarget::Player(PlayerModel::Slim), Raised::new(1.0)),
        Ok(())
    );
}






