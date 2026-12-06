use super::*;
use crate::game::api_values::TryIntoEngine;
use horizon_core::nbt::{Compound, Tag};
use mod_api::{BlockEntityDataReceivedEvent, BlockEntityPart, BlockEntityUpdateTagEvent, BlockPart};
use std::sync::Mutex;

const DATA: &str = "test:bottle";
const POISON: &str = r#"{id:"minecraft:splash_potion",count:1,components:{
    "minecraft:potion_contents":{potion:"minecraft:poison",custom_color:1973535,
        custom_effects:[{id:"minecraft:poison",duration:123,amplifier:1,show_particles:0b,show_icon:0b}],
        custom_name:"cauldron_probe"},"minecraft:custom_data":{proof:42}}}"#;

#[derive(Default)]
struct CauldronPart(Arc<Mutex<Vec<Compound>>>);
#[mod_api::horizon_part]
impl BlockPart for CauldronPart {}
#[mod_api::horizon_part]
impl BlockEntityPart for CauldronPart {
    fn block_entity_update_tag(&self, event: &mut BlockEntityUpdateTagEvent<'_>) -> Option<Compound> {
        Some(event.entity.nbt.clone())
    }

    fn block_entity_data_received(
        &self,
        host: &dyn mod_api::ClientHost,
        event: &mut BlockEntityDataReceivedEvent<'_>,
    ) {
        self.0.lock().unwrap().push(event.entity.data(host).unwrap());
    }
}

struct Pour;
impl mod_api::Interaction for Pour {
    fn decide(&self, host: &dyn Host, input: &CauldronUse) -> CauldronDecision {
        let level = host.cauldron_level(input.state).unwrap_or(0) + 1;
        assert!(level <= 3);
        CauldronDecision::Success(CauldronPlan {
            block: host.block_state_id(&format!("minecraft:water_cauldron[level={level}]")),
            exchange: host.item_from_snbt(r#"{id:"minecraft:glass_bottle",count:1}"#),
            ..Default::default()
        })
    }

    fn fire(&self, host: &mut dyn ServerHost, input: &CauldronUse, _: &CauldronPlan) -> CauldronFire {
        let level = host.level(&input.dimension.to_string()).unwrap();
        let holder = host.block_entity(level, input.pos).unwrap();
        assert_eq!(holder.kind(host).unwrap().id(host), "test:cauldron_contents");
        let stack = input.held.to_nbt(host).unwrap();
        assert!(holder.replace_data(host, bottle(stack)).unwrap());
        CauldronFire::Applied
    }
}

struct TestMod(CauldronPart);
#[mod_api::__subscriptions]
impl Hooks for TestMod {
    fn register(&self, r: &mut dyn mod_api::Registrar, _: &mod_api::RegistrationContext) {
        let holder = r
            .block_entity_type("cauldron_contents")
            .blocks(&["minecraft:water_cauldron"])
            .build();
        r.block_entity_part(&holder, CauldronPart(self.0.0.clone()))
            .unwrap();
        for block in ["minecraft:cauldron", "minecraft:water_cauldron"] {
            r.block_key(block);
        }
        for item in ["minecraft:splash_potion", "minecraft:lingering_potion"] {
            r.item_key(item);
        }
    }

    fn register_cauldron_interaction(
        &self,
        _: &mod_api::RegistrationContext,
        event: &mut mod_api::RegisterCauldronInteractionEvent<'_>,
    ) {
        for block in ["minecraft:cauldron", "minecraft:water_cauldron"] {
            for item in ["minecraft:splash_potion", "minecraft:lingering_potion"] {
                event
                    .interactions
                    .register(
                        mod_api::__private::block_key(block).unwrap(),
                        mod_api::__private::item_key(item).unwrap(),
                        Arc::new(Pour),
                    )
                    .unwrap();
            }
        }
    }
}

fn bottle(stack: Compound) -> Compound {
    [(DATA.into(), Tag::Compound(stack))].into()
}

fn stack(game: &Game<'_>, snbt: &str) -> (ItemStack, Compound) {
    let host: &dyn Host = game;
    let item = host.item_from_snbt(snbt).unwrap();
    (
        item.try_into_engine(game.items()).unwrap(),
        item.to_nbt(host).unwrap(),
    )
}
