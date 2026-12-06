use super::*;
use mod_api::Hooks;
struct Reader;
#[mod_api::__subscriptions]
impl Hooks for Reader {
    fn loot_condition(&self, event: &mut mod_api::LootConditionEvent<'_>) {
        assert_eq!(event.ctx.queried_table_id, "minecraft:blocks/short_grass");
        let stack = event.ctx.queried_stack.as_ref().unwrap();
        assert_eq!(
            mod_api::__private::item_key_id(stack.item()).unwrap(),
            "minecraft:stick"
        );
        assert_eq!(stack.count(), 3);
        assert_eq!(stack.damage(), 2);
        event.holds = true;
    }
}
#[test]
fn queried_parameters_reach_native_mod_condition() {
    crate::game::api_values::prepare_stack_boundary_tests();
    let ctx = engine::LootContext {
        queried_table_id: Some("minecraft:blocks/short_grass".into()),
        queried_stack: Some(engine::LootStack {
            item: "minecraft:stick".into(),
            count: 3,
            damage: 2,
            enchantments: vec![],
            potion: None,
            map: false,
            exploration: None,
            ominous_amplifier: None,
            stew_effects: vec![],
            names: vec![],
            components: vec![],
        }),
        entity: None,
        damage: None,
        player: None,
        tool: None,
        block: None,
        luck: 0.0,
        biome: None,
        seed: 7,
        place: None,
    };
    mod_platform::testing::with_mods(
        vec![mod_api::ModEntry::new("reader", Box::new(Reader))].into(),
        || {
            let mut holds = false;
            dispatch_loot_condition(
                "test:query",
                &serde_json::Value::Null,
                &ctx,
                &mut holds,
                &Tags,
            );
            assert!(holds);
        },
    );
}

struct Tags;
impl engine::LootTags for Tags {
    fn members(&self, _: &str, _: &str) -> Vec<String> {
        vec![]
    }
}
