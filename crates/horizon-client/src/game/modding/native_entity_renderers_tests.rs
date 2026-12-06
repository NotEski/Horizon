//! `register_entity_renderers` on the client (arismoko/horizon#860's acceptance): a content mod's thrown type with
//! a renderer draws that renderer's geometry in place of its flying item, one without keeps its
//! item, a vanilla boat is unchanged, the later registration for a type wins, an unknown type is
//! refused by name, and a resource reload keeps the registered renderer in use.
use super::native_entity_renderers::EntityRendererTable;
use horizon_client::projectiles::ThrownType;
use mod_api::{BlockEntityDrawContext, EntityRenderState, EntityRenderer};
use std::{
    collections::BTreeMap,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};

/// Draws one stone quad a block wide, `height` blocks above the entity; `drew` says whether it was
/// asked and the sprite was there.
struct Raised {
    height: f32,
    drew: AtomicBool,
}
impl Raised {
    fn new(height: f32) -> Arc<Self> {
        Arc::new(Self {
            height,
            drew: AtomicBool::new(false),
        })
    }
}
impl EntityRenderer for Raised {
    fn submit(
        &self,
        _: &EntityRenderState,
        draw: &mut dyn BlockEntityDrawContext,
    ) -> Result<(), String> {
        let drew = raised_quad(draw, self.height);
        self.drew.store(drew, Ordering::Relaxed);
        Ok(())
    }
}


/// One stone quad a block wide, `height` blocks above the entity; whether the sprite was there.
fn raised_quad(draw: &mut dyn BlockEntityDrawContext, height: f32) -> bool {
    let (low, high) = (height, height + 1.0);
    let corners = [
        [0.0, high, 0.0],
        [0.0, low, 0.0],
        [1.0, low, 0.0],
        [1.0, high, 0.0],
    ];
    draw.quad("block/stone", corners, [0.0, 0.0, 16.0, 16.0], 0xFF_FFFF)
}

static TYPES: [ThrownType; 2] = [
    ThrownType {
        id: "ruby:bolt",
        item: "minecraft:snowball",
        damage: 0.0,
        slot: 0,
    },
    ThrownType {
        id: "ruby:dart",
        item: "minecraft:snowball",
        damage: 0.0,
        slot: 1,
    },
];

/// Resolves `ids`, each with a renderer of its own, against [`TYPES`] and the entity types
/// `minecraft:oak_boat`, `ruby:bolt` and `ruby:dart`.
fn resolve(ids: &[&str]) -> (EntityRendererTable, Vec<String>) {
    let registered: BTreeMap<String, Arc<dyn EntityRenderer>> = ids
        .iter()
        .map(|id| {
            (
                (*id).to_owned(),
                Raised::new(1.0) as Arc<dyn EntityRenderer>,
            )
        })
        .collect();
    EntityRendererTable::resolve(&registered, &TYPES, &Default::default(), |id| {
        ["minecraft:oak_boat", "ruby:bolt", "ruby:dart"].contains(&id)
    })
}

#[test]
fn a_registered_thrown_type_resolves_to_its_slot_and_an_unregistered_one_to_none() {
    let (table, _) = resolve(&["ruby:bolt"]);
    assert!(table.thrown(&TYPES[0]).is_some());
    assert!(table.thrown(&TYPES[1]).is_none());
}

#[test]
fn a_registration_for_an_unknown_entity_type_is_refused_by_name() {
    let (table, unknown) = resolve(&["nope:ghost", "ruby:bolt"]);
    assert_eq!(unknown, ["nope:ghost"]);
    assert!(
        table.thrown(&TYPES[0]).is_some(),
        "the known one still resolves"
    );
}

#[test]
fn a_registration_for_a_vanilla_type_is_kept_silently() {
    let (_, unknown) = resolve(&["minecraft:oak_boat"]);
    assert_eq!(unknown, Vec::<String>::new());
}





