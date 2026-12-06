use super::*;
use horizon_world::loot::PackOverlay;
use horizon_world::native_load_context::{DataLoadOrigin, LoadContext, LoadInputs, LoopSide};
fn load() -> LoadContext {
    LoadContext::new(
        DataLoadOrigin::ServerDataLoad,
        std::sync::Arc::new(LoadInputs::new(Default::default(), Default::default())),
        [],
    )
}

fn recipe(items: &Items, json: Value) -> crate::crafting::Recipes {
    let root = tempfile::tempdir().unwrap();
    crate::crafting::Recipes::from_sources(
        root.path(),
        items,
        &PackOverlay::NONE,
        vec![("fixture:second_review".into(), json)],
        &load(),
    )
    .unwrap()
}
#[test]
fn difference_preserves_component_base_candidates_and_concrete_base_test() {
    let items = Items::empty();
    let json = serde_json::json!({"type":"neoforge:difference","base":{"type":"neoforge:components","items":"minecraft:diamond_sword","components":{"minecraft:damage":5}},"subtracted":"minecraft:stone"});
    let ingredient = Ingredient::parse(&json, &items).unwrap();
    assert_eq!(ingredient.order, ["minecraft:diamond_sword"]);
    let loaded = recipe(
        &items,
        serde_json::json!({"type":"minecraft:crafting_shapeless","ingredients":[json],"result":{"id":"minecraft:diamond"}}),
    );
    assert_eq!(loaded.crafting.len(), 1);
    let load = load();
    let ctx = load.loop_context(LoopSide::Server, []);
    let mut stack = ItemStack::new("minecraft:diamond_sword", 1);
    assert!(!ingredient.test_in(&ctx, &stack));
    stack.damage = 5;
    assert!(ingredient.test_in(&ctx, &stack));
}
#[test]
fn mod_owned_recipe_type_skips_engine_component_validation() {
    mod_platform::testing::with_recipe_types(&["fixture:owned"], || {
        let loaded = recipe(
            &Items::empty(),
            serde_json::json!({"type":"fixture:owned","ingredients":[{"type":"neoforge:components","items":"minecraft:stone","components":{"!fixture:not_registered":{}}}]}),
        );
        assert_eq!(loaded.by_type["fixture:owned"].len(), 1);
    });
}
#[test]
fn cooking_tests_non_simple_candidates_outside_default_list_in_recipe_order() {
    let items = Items::empty();
    // At default damage 0 this difference lists only stone, but damage 5 sword passes.
    let ingredient = serde_json::json!({"type":"neoforge:difference","base":["minecraft:diamond_sword","minecraft:stone"],"subtracted":{"type":"neoforge:components","items":"minecraft:diamond_sword","components":{"minecraft:damage":0}}});
    let mut items = items;
    items.component_defaults = std::sync::Arc::new(std::collections::HashMap::from([(
        "minecraft:diamond_sword".into(),
        crate::json_nbt::json_to_compound(
            serde_json::json!({"minecraft:damage":0})
                .as_object()
                .unwrap(),
        )
        .unwrap(),
    )]));
    let root = tempfile::tempdir().unwrap();
    let load = load();
    let ctx = load.loop_context(LoopSide::Server, []);
    let loaded=crate::crafting::Recipes::from_sources(root.path(),&items,&PackOverlay::NONE,vec![
        ("a_complex".into(),serde_json::json!({"type":"minecraft:smelting","ingredient":ingredient,"result":{"id":"minecraft:diamond"},"experience":0.0,"cookingtime":20})),
        ("b_simple".into(),serde_json::json!({"type":"minecraft:smelting","ingredient":"minecraft:diamond_sword","result":{"id":"minecraft:emerald"},"experience":0.0,"cookingtime":20}))],&load).unwrap();
    assert_eq!(loaded.cooking[0].ingredient.order, ["minecraft:stone"]);
    let mut stack = ItemStack::new("minecraft:diamond_sword", 1);
    stack.damage = 5;
    assert_eq!(
        &*loaded
            .cook(&ctx, "minecraft:smelting", &stack)
            .unwrap()
            .result
            .item,
        "minecraft:diamond"
    );
    stack.damage = 0;
    assert_eq!(
        &*loaded
            .cook(&ctx, "minecraft:smelting", &stack)
            .unwrap()
            .result
            .item,
        "minecraft:emerald"
    );
}
#[test]
fn custom_display_empty_tag_loads_with_an_empty_display_list() {
    let ingredient=Ingredient::parse(&serde_json::json!({"type":"neoforge:custom_display","base":"minecraft:apple","display":{"type":"minecraft:tag","tag":"#minecraft:missing"}}),&Items::empty()).unwrap();
    assert!(ingredient.shown.as_ref().unwrap().is_empty());
    let load = load();
    let ctx = load.loop_context(LoopSide::Server, []);
    assert!(ingredient.test_in(&ctx, &ItemStack::new("minecraft:apple", 1)));
}
