//! The criteria that only ask where the player is are asked again when anything they answer from
//! changes: the biome there (`/fillbiome`), the block, the dimension, the grants, the tree
//! (`/reload` makes another with the data packs' tags); and never skipped when they ask for a
//! structure.
use super::*;

fn criterion(location: &str) -> String {
    format!(
        r#"{{"criteria": {{"c": {{"trigger": "minecraft:location", "conditions": {{"player":
        {{"type": "minecraft:entity_properties", "entity": "this",
        "predicate": {{"minecraft:location": {location}}}}}}}}}}}}}"#
    )
}

#[test]
fn only_biome_and_dimension_criteria_are_remembered() {
    let ask = |location: &str| {
        let v: Value = serde_json::from_str(&criterion(location)).unwrap();
        asks_only_where(&v["criteria"]["c"]["conditions"])
    };
    assert!(ask(r#"{"biomes": "minecraft:plains"}"#));
    assert!(ask(
        r##"{"biomes": "#minecraft:is_forest", "dimension": "minecraft:overworld"}"##
    ));
    assert!(ask(r#"{"dimension": "minecraft:the_nether"}"#));
    assert!(!ask(r#"{"structures": "minecraft:village_plains"}"#));
    assert!(!ask(
        r#"{"biomes": "minecraft:plains", "structures": "minecraft:village_plains"}"#
    ));
    assert!(!ask(r#"{"block": {"blocks": "minecraft:stone"}}"#));
    assert!(!ask(r#"{"light": {"light": 5}}"#));
    assert!(!ask("{}"));
}

/// A `/reload` whose packs add no advancement leaves the tree as it was, but the biome tags the
/// criteria read may be others: a memo made before it is not used after it.
#[test]
fn a_reload_that_keeps_the_tree_forgets_the_memo() {
    let tree = Arc::new(Tree::default());
    let mut adv = AdvState::default();
    let memo = LocationMemo {
        tree: tree.clone(),
        reloads: adv.reloads,
        dimension: "minecraft:overworld".into(),
        biome: 3,
        rest: Vec::new(),
    };
    assert!(memo.is(&tree, adv.reloads, "minecraft:overworld", 3));
    adv.reset_tree();
    assert!(!memo.is(&tree, adv.reloads, "minecraft:overworld", 3));
}
