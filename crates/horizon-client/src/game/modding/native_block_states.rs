//! Block state ids and names, and item tags, for native mods:
//! registry queries with no level, so they answer anywhere a host is given.
use super::Game;
use horizon_client::command::{Reader, args::Registries, block};
use horizon_client::items::ItemStack;
use horizon_world::chunk::BlockState;
use horizon_world::fluid::{FluidKind, FluidState as EngineFluidState};
use horizon_world::level::{fluid_drip_particle, fluid_explosion_resistance, fluid_randomly_ticks};
use horizon_world::registry::{BlockRegistry, BlockStateId};
use mod_api::{
    BlockEntityTypeKey, BlockKey, BlockSoundType, BlockStateRange, EffectKey, EnchantmentKey,
    EntityTypeKey, FluidDefinition, FluidKey, FluidState, FluidStateError, FluidTypeProperties,
    ItemKey, MenuKey, StateConstraint, StateMatchError, StateProperty,
};
use std::sync::{Arc, Mutex};

impl Game<'_> {
    /// The exported definition of a world fluid, or a tank-only identity.
    pub(super) fn fluid_state_definition(&self, fluid: FluidKey) -> Option<FluidDefinition> {
        let id = mod_api::__private::fluid_id(fluid)?;
        let Some(definition) = self.res.behaviours().fluid_definitions().get(id) else {
            return Some(FluidDefinition::TankOnly);
        };
        let default = super::native_world_read::api_fluid_state(definition.default)?;
        let properties = definition
            .properties
            .iter()
            .map(|(name, values)| StateProperty::new(name.clone(), values.clone()))
            .collect();
        Some(FluidDefinition::World {
            default,
            properties,
        })
    }

    /// A registered fluid's type properties: its block's light and name for a world fluid,
    /// vanilla's `FluidTags.WATER` and `FluidTags.LAVA` behaviours by its family. None for a
    /// key the registry doesn't hold.
    pub(super) fn fluid_type_properties(&self, fluid: FluidKey) -> Option<FluidTypeProperties> {
        let id = mod_api::__private::fluid_id(fluid)?;
        let behaviours = self.res.behaviours();
        let block = behaviours.fluid_definitions().get(id).map(|definition| {
            self.res
                .facts()
                .get(behaviours.legacy_block(definition.default))
        });
        let description_id = match &block {
            Some(block) => description_id("block", &block.name)?,
            None => description_id("fluid_type", id)?,
        };
        let kind = FluidKind::from_name(id);
        let water = kind.is_some_and(|kind| kind.same_family(FluidKind::Water));
        let lava = kind.is_some_and(|kind| kind.same_family(FluidKind::Lava));
        Some(FluidTypeProperties {
            description_id,
            light_level: block.map_or(0, |block| block.emission),
            fall_distance_modifier: match (water, lava) {
                (true, _) => 0.0,
                (_, true) => 0.5,
                _ => 1.0,
            },
            can_push_entity: water || lava,
            can_swim: water,
            can_drown: water,
            can_extinguish: water,
            can_hydrate: water,
            supports_boating: water,
            explosion_resistance: kind.map_or(0.0, fluid_explosion_resistance),
            randomly_ticks: kind.is_some_and(fluid_randomly_ticks),
            drip_particle: kind.and_then(fluid_drip_particle).map(str::to_owned),
        })
    }

    /// `FluidState.createLegacyBlock` for `state`, through the one table the engine converts
    /// fluid states with. None for a state no fluid can be in: no world form, an amount above
    /// 8, a zero amount for anything but the empty fluid, or a source that isn't full.
    pub(super) fn fluid_legacy_block(&self, state: FluidState) -> Option<mod_api::BlockStateId> {
        let kind = super::native_world_read::engine_fluid_kind(state.fluid)?;
        let engine = EngineFluidState::new(kind, state.amount, state.falling);
        let consistent = match kind {
            FluidKind::Empty => state.amount == 0,
            _ if engine.is_source() => state.amount == 8,
            _ => (1..=8).contains(&state.amount),
        };
        consistent.then(|| mod_api::BlockStateId(self.res.behaviours().legacy_block(engine).0))
    }

    /// Validate fluid constraints against the exported property definition.
    pub(super) fn fluid_state_validate(
        &self,
        fluid: FluidKey,
        constraints: &[StateConstraint],
    ) -> Result<(), FluidStateError> {
        let definition = mod_api::__private::fluid_id(fluid)
            .and_then(|id| self.res.behaviours().fluid_definitions().get(id))
            .ok_or(FluidStateError::NoWorldState)?;
        for (index, constraint) in constraints.iter().enumerate() {
            if constraints[..index]
                .iter()
                .any(|previous| previous.name == constraint.name)
            {
                return Err(FluidStateError::Duplicate(index as u32));
            }
            match_state_properties(
                &definition.properties,
                true,
                |_, _| true,
                std::slice::from_ref(constraint),
            )
            .map_err(|error| match error {
                StateMatchError::UnknownProperty(_) => {
                    FluidStateError::UnknownProperty(index as u32)
                }
                StateMatchError::InvalidValue(_) => FluidStateError::InvalidValue(index as u32),
                _ => unreachable!("StateMatchError: unhandled variant"),
            })?;
        }
        Ok(())
    }
    /// Resolve a registered fluid identifier.
    pub(super) fn fluid_key(&self, id: &str) -> Option<FluidKey> {
        mod_api::__private::fluid_key(id)
    }
    /// The canonical block id retained by the load-owned registration slot. An invalid slot
    /// is a boundary error, including when a wasm guest supplies it.
    pub(super) fn block_key_id(&self, key: BlockKey) -> String {
        mod_api::__private::block_key_id(key)
            .expect("invalid block key slot")
            .to_owned()
    }
    /// The canonical item id retained by the load-owned registration slot.
    pub(super) fn item_key_id(&self, key: ItemKey) -> String {
        mod_api::__private::item_key_id(key)
            .expect("invalid item key slot")
            .to_owned()
    }
    /// The canonical effect id retained by the load-owned registration slot.
    pub(super) fn effect_key_id(&self, key: EffectKey) -> String {
        mod_api::__private::effect_key_id(key)
            .expect("invalid effect key slot")
            .to_owned()
    }

    /// The canonical fluid id retained by the completed registry.
    pub(super) fn fluid_key_id(&self, key: FluidKey) -> String {
        mod_api::__private::fluid_id(key)
            .expect("invalid fluid key slot")
            .to_owned()
    }
    /// The key of a block in the completed registry.
    pub(super) fn block_key(&self, id: &str) -> Option<BlockKey> {
        mod_api::__private::block_key(id)
    }
    /// The key of an effect in the completed registry.
    pub(super) fn effect_key(&self, id: &str) -> Option<EffectKey> {
        mod_api::__private::effect_key(id)
    }
    /// The canonical block entity type id retained by the load-owned slot.
    pub(super) fn block_entity_type_key_id(&self, key: BlockEntityTypeKey) -> String {
        mod_api::__private::block_entity_type_name(key)
            .expect("invalid block entity type key slot")
            .to_owned()
    }
    /// Every block key in registry order, mod blocks after vanilla's.
    pub(super) fn block_keys(&self) -> Vec<BlockKey> {
        mod_api::__private::block_keys()
    }
    /// Every item key in registry order, mod items after vanilla's.
    pub(super) fn item_keys(&self) -> Vec<ItemKey> {
        mod_api::__private::item_keys()
    }
    /// Every entity-type key in registry order.
    pub(super) fn entity_type_keys(&self) -> Vec<EntityTypeKey> {
        mod_api::__private::entity_type_keys()
    }
    /// Every menu-type key in registry order.
    pub(super) fn menu_keys(&self) -> Vec<MenuKey> {
        mod_api::__private::menu_keys()
    }
    /// Every enchantment key in registry order.
    pub(super) fn enchantment_keys(&self) -> Vec<EnchantmentKey> {
        mod_api::__private::enchantment_keys()
    }
    /// The canonical entity type id retained by the load-owned slot.
    pub(super) fn entity_type_key_id(&self, key: EntityTypeKey) -> String {
        mod_api::__private::entity_type_key_id(key).expect("invalid entity type key slot")
    }
    /// The canonical menu type id retained by the load-owned slot.
    pub(super) fn menu_key_id(&self, key: MenuKey) -> String {
        mod_api::__private::menu_key_id(key).expect("invalid menu key slot")
    }
    /// The canonical enchantment id retained by the load-owned slot.
    pub(super) fn enchantment_key_id(&self, key: EnchantmentKey) -> String {
        mod_api::__private::enchantment_key_id(key).expect("invalid enchantment key slot")
    }

    /// The state `name` names, read as `/setblock` reads a block
    /// (`BlockStateParser.parseForBlock`): `minecraft:oak_stairs[facing=east]`,
    /// `stone` for `minecraft:stone`, the properties left out at their
    /// default. Its id is vanilla's `Block.getId`. None for an unknown block,
    /// a property it doesn't have or a value it can't take, or block NBT
    /// (`{...}`); and, as `/setblock`'s argument, for anything after the
    /// block.
    pub(super) fn block_state_id(&self, name: &str) -> Option<BlockStateId> {
        parse(&self.pack.block_registries, self.pack.assets.registry, name)
    }
    /// The state `state` as `/setblock` takes it back
    /// (`BlockStateParser.serialize`): its block, then each property in
    /// name order, `minecraft:oak_stairs[facing=east,half=bottom,...]`, or
    /// the block alone for one with no properties. None for an id no state
    /// has (`Block.stateById` gives air for one).
    pub(super) fn block_state_string(&self, state: BlockStateId) -> Option<String> {
        self.pack.assets.registry.state(state).map(serialize)
    }
    /// The default state of `block` (`minecraft:oak_stairs`, or `oak_stairs`):
    /// `Block.defaultBlockState`, the one a block takes when nothing else
    /// says. None for an unknown block.
    pub(super) fn block_state_default(&self, block: BlockKey) -> Option<BlockStateId> {
        super::api_values::default_state(block)
    }
    /// `BlockState.canBeReplaced()`: whether placing a block where this state stands
    /// replaces it (air, grass, water, snow layers). None for an unknown state.
    pub(super) fn block_state_replaceable(&self, state: BlockStateId) -> Option<bool> {
        self.pack.assets.registry.state(state)?;
        Some(self.res.facts().get(state).replaceable)
    }
    /// `BlockBehaviour.Properties.destroyTime`, as `BlockState.getDestroySpeed` reads it:
    /// stone 1.5, obsidian 50, bedrock -1 (it can't be broken). None for an unknown state.
    pub(super) fn block_state_destroy_speed(&self, state: BlockStateId) -> Option<f32> {
        self.pack.assets.registry.state(state)?;
        Some(self.res.facts().get(state).hardness)
    }
    /// The explosion resistance the block of this state declares (`Block.getExplosionResistance`):
    /// stone 6, obsidian 1200, bedrock 3,600,000. None for an unknown state.
    pub(super) fn block_state_explosion_resistance(&self, state: BlockStateId) -> Option<f32> {
        self.pack.assets.registry.state(state)?;
        Some(self.res.facts().get(state).explosion_resistance)
    }
    /// `BlockState.getSoundType()`: its volume, pitch and the sound events for breaking,
    /// stepping on, placing, hitting and falling on it. None for an unknown state.
    pub(super) fn block_state_sound(&self, state: BlockStateId) -> Option<BlockSoundType> {
        self.pack.assets.registry.state(state)?;
        Some(horizon_client::block_sounds::own(
            &self.res.facts().get(state).sounds,
        ))
    }
    /// `BlockState.hasBlockEntity()`. None for an unknown state.
    pub(super) fn block_state_has_block_entity(&self, state: BlockStateId) -> Option<bool> {
        self.pack.assets.registry.state(state)?;
        Some(self.res.facts().get(state).block_entity)
    }
    /// `block_state_block_entity_type`: the factory the game uses to make the block entity of a
    /// block of this state (`BlockEntity::for_block`, the same call placement makes), named by
    /// `save::block_entity_id` (a barrel or trapped chest stays its own type). None for an unknown
    /// state and for a state whose block has no block entity.
    pub(super) fn block_state_block_entity_type(&self, state: BlockStateId) -> Option<String> {
        let name = &self.pack.assets.registry.state(state)?.name;
        let entity = crate::containers::BlockEntity::for_block(name)?;
        let kind = crate::save::block_entity_id(&entity, name);
        (!kind.is_empty()).then(|| kind.to_owned())
    }
    /// `BlockState.getMapColor`: the state's `MapColor.id`, 0 for none. None for an unknown state.
    pub(super) fn block_state_map_color(&self, state: BlockStateId) -> Option<u8> {
        self.pack.assets.registry.state(state)?;
        Some(self.res.facts().get(state).map_color)
    }
    /// The immutable local ordinals of `block`, independent of current world ID order.
    pub(super) fn block_states_of(&self, block: BlockKey) -> Option<BlockStateRange> {
        mod_api::__private::block_state_range(block).ok()
    }

    /// The properties of a resolved block, copied for the mod as plain data.
    pub(super) fn block_state_definition(&self, block: BlockKey) -> Option<Vec<StateProperty>> {
        let default = super::api_values::default_state(block)?;
        let state = self.pack.assets.registry.state(default)?;
        let properties = self.pack.block_registries.blocks.get(&state.name)?;
        Some(
            properties
                .iter()
                .map(|(name, values)| StateProperty::new(name.clone(), values.clone()))
                .collect(),
        )
    }

    /// Match against the existing command registry definitions without allocating on the call.
    pub(super) fn block_state_matches(
        &self,
        state: BlockStateId,
        block: BlockKey,
        constraints: &[StateConstraint],
    ) -> Option<Result<bool, StateMatchError>> {
        let default = super::api_values::default_state(block)?;
        let registry = self.pack.assets.registry;
        let target = registry.state(default)?;
        let state = registry.state(state)?;
        let definition = self.pack.block_registries.blocks.get(&target.name)?;
        Some(match_state_properties(
            definition,
            state.name == target.name,
            |name, value| {
                state
                    .properties
                    .get(name)
                    .is_some_and(|actual| actual == value)
            },
            constraints,
        ))
    }

    /// `Item.getCraftingRemainder`: Horizon currently stores the remainder's
    /// item id, so the result is a single plain stack.
    pub(super) fn item_crafting_remainder(&self, stack: &ItemStack) -> Option<ItemStack> {
        crate::crafting::CraftingRemainder::crafting_remainder(self.res.items(), stack)
    }

    pub(in crate::game) fn crafting_remainder(&self, stack: &ItemStack) -> Option<ItemStack> {
        let mut remainder = self.item_crafting_remainder(stack);
        if !self.options.execution_role.is_client()
            && mod_api::__private::item_listens(mod_api::HookId::CraftingRemainder, &stack.item)
        {
            self.native_crafting_remainder(stack, &mut remainder);
        }
        remainder.filter(|value| value.count > 0)
    }

    pub(in crate::game) fn craft_grid_remainders(&self, recipe: &str) -> Vec<Option<ItemStack>> {
        self.recipes().remainders(
            recipe,
            &self.craft_grid[..self.craft_size * self.craft_size],
            self.craft_size,
            &|s| self.crafting_remainder(s),
        )
    }

    /// `Block.asItem`: the block's item name, including air for a block with
    /// no item; None if the block name is unknown.
    pub(super) fn block_item(&self, block: BlockKey) -> Option<mod_api::ItemKey> {
        let behaviours = self.res.behaviours();
        let id = super::api_values::behavior_block(block, behaviours)?;
        mod_api::__private::item_key(&behaviours.block_data(id).item)
    }

    /// `BlockItem.getBlock`: the block `item` places. The behaviour table
    /// keeps one binding per item that places a block (`wheat_seeds` to
    /// `wheat`), and the state table names it.
    pub(super) fn item_block(&self, item: ItemKey) -> Option<BlockKey> {
        let behaviours = self.res.behaviours();
        let id = mod_api::__private::item_key_id(item)?;
        let block = behaviours.item_binding(id)?.block;
        mod_api::__private::block_key(&behaviours.table.info(block).name)
    }
}

pub(super) fn match_state_properties(
    definition: &[(String, Vec<String>)],
    same_type: bool,
    has_value: impl Fn(&str, &str) -> bool,
    constraints: &[StateConstraint],
) -> Result<bool, StateMatchError> {
    let mut matches = same_type;
    for (index, constraint) in constraints.iter().enumerate() {
        let Some((_, values)) = definition.iter().find(|(name, _)| name == &constraint.name) else {
            return Err(StateMatchError::UnknownProperty(index as u32));
        };
        if !values.contains(&constraint.value) {
            return Err(StateMatchError::InvalidValue(index as u32));
        }
        matches &= has_value(&constraint.name, &constraint.value);
    }
    Ok(matches)
}

/// The command registries' block table of `registry` alone, built once: what
/// the parser checks properties against, whether a world is open or not.
pub(super) fn block_registries(registry: &'static BlockRegistry) -> Arc<Registries> {
    static CACHE: Mutex<Vec<(usize, Arc<Registries>)>> = Mutex::new(Vec::new());
    let key = std::ptr::from_ref(registry) as usize;
    let mut cache = CACHE.lock().unwrap_or_else(|e| e.into_inner());
    if let Some((_, reg)) = cache.iter().find(|(cached, _)| *cached == key) {
        return reg.clone();
    }
    let reg = Arc::new(Registries {
        blocks: (*super::chat::block_properties(registry)).clone(),
        ..Registries::default()
    });
    cache.push((key, reg.clone()));
    reg
}

/// `BlockStateParser.parseForBlock` of the whole of `name`, NBT included, as
/// `/setblock` reads it; a state with NBT has no id.
pub(super) fn parse(
    reg: &Registries,
    registry: &BlockRegistry,
    name: &str,
) -> Option<BlockStateId> {
    let mut reader = Reader::new(name);
    let input = block::parse(&mut reader, reg, false).ok()?;
    if reader.can_read() || input.nbt.is_some() {
        return None;
    }
    let state = BlockState {
        name: input.id,
        properties: input.properties.into_iter().collect(),
    };
    registry.resolve(&state).ok()
}

/// `BlockStateParser.serialize`: the block, then `[key=value,...]` in the
/// state definition's (name) order.
pub(super) fn serialize(state: &BlockState) -> String {
    if state.properties.is_empty() {
        return state.name.clone();
    }
    let properties: Vec<String> = state
        .properties
        .iter()
        .map(|(key, value)| format!("{key}={value}"))
        .collect();
    format!("{}[{}]", state.name, properties.join(","))
}

/// `Util.makeDescriptionId`: `<kind>.<namespace>.<path>`, `/` in the path as `.`.
fn description_id(kind: &str, id: &str) -> Option<String> {
    let (namespace, path) = id.split_once(':')?;
    Some(format!("{kind}.{namespace}.{}", path.replace('/', ".")))
}

impl crate::crafting::CraftingRemainder for Game<'_> {
    fn crafting_remainder(&self, stack: &ItemStack) -> Option<ItemStack> {
        Game::crafting_remainder(self, stack)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Air, a stair with two properties (its default `facing=north,half=bottom`)
    /// and wheat with an integer `age`, as `parse` reads them.
    fn blocks() -> (Arc<Registries>, &'static BlockRegistry) {
        let facts = br#"{"defaults":{"minecraft:air":0,"minecraft:oak_stairs":1,"minecraft:wheat":5},"states":[
            ["air",true,false,"","minecraft:air"],
            ["s",false,false,"",{"id":"minecraft:oak_stairs","properties":{"facing":"north","half":"bottom"}}],
            ["s",false,false,"",{"id":"minecraft:oak_stairs","properties":{"facing":"north","half":"top"}}],
            ["s",false,false,"",{"id":"minecraft:oak_stairs","properties":{"facing":"east","half":"bottom"}}],
            ["s",false,false,"",{"id":"minecraft:oak_stairs","properties":{"facing":"east","half":"top"}}],
            ["w",false,false,"",{"id":"minecraft:wheat","properties":{"age":"0"}}],
            ["w",false,false,"",{"id":"minecraft:wheat","properties":{"age":"1"}}]
        ]}"#;
        let registry = Box::leak(Box::new(
            BlockRegistry::from_facts_json(&facts[..]).unwrap(),
        ));
        (block_registries(registry), registry)
    }

    #[test]
    fn description_ids_write_a_path_separator_as_a_dot() {
        assert_eq!(
            super::description_id("fluid_type", "ruby:molten/iron").as_deref(),
            Some("fluid_type.ruby.molten.iron")
        );
        assert_eq!(super::description_id("block", "no_namespace"), None);
    }

    #[test]
    fn block_property_constraints_validate_and_match_partial_states() {
        let (reg, registry) = blocks();
        let target = registry.state(BlockStateId(1)).unwrap();
        let definition = &reg.blocks["minecraft:oak_stairs"];
        let check = |id, constraints: &[StateConstraint]| {
            let state = registry.state(BlockStateId(id)).unwrap();
            match_state_properties(
                definition,
                target.name == state.name,
                |name, value| {
                    state
                        .properties
                        .get(name)
                        .is_some_and(|actual| actual == value)
                },
                constraints,
            )
        };
        let east = StateConstraint::new("facing", "east");
        assert_eq!(check(4, std::slice::from_ref(&east)), Ok(true));
        assert_eq!(check(1, std::slice::from_ref(&east)), Ok(false));
        assert_eq!(check(0, std::slice::from_ref(&east)), Ok(false));
        assert_eq!(
            check(4, &[StateConstraint::new("shape", "straight")]),
            Err(StateMatchError::UnknownProperty(0))
        );
        assert_eq!(
            check(4, &[StateConstraint::new("facing", "up")]),
            Err(StateMatchError::InvalidValue(0))
        );
        assert_eq!(check(4, &[]), Ok(true));
        assert_eq!(definition.len(), 2);
        assert!(
            definition
                .iter()
                .any(|(name, values)| name == "half" && values.contains(&"top".to_owned()))
        );
    }

    #[test]
    fn a_state_name_reads_as_setblock_reads_it_and_round_trips() {
        let (reg, registry) = blocks();
        let id = |name: &str| parse(&reg, registry, name);
        assert_eq!(id("minecraft:air"), Some(BlockStateId(0)));
        assert_eq!(id("oak_stairs"), Some(BlockStateId(1)));
        assert_eq!(
            id("oak_stairs[half=top,facing=east]"),
            Some(BlockStateId(4))
        );
        assert_eq!(
            id("minecraft:oak_stairs[facing=east]"),
            Some(BlockStateId(3))
        );
        // IntegerProperty.getValue: Integer.parseInt.
        assert_eq!(id("wheat[age=01]"), Some(BlockStateId(6)));
        for state in 0..7 {
            let text = serialize(registry.state(BlockStateId(state)).unwrap());
            assert_eq!(id(&text), Some(BlockStateId(state)), "{text}");
        }
        assert_eq!(
            serialize(registry.state(BlockStateId(4)).unwrap()),
            "minecraft:oak_stairs[facing=east,half=top]"
        );
        assert_eq!(
            serialize(registry.state(BlockStateId(0)).unwrap()),
            "minecraft:air"
        );
    }

    #[test]
    fn a_state_name_that_does_not_read_has_no_id() {
        let (reg, registry) = blocks();
        for name in [
            "minecraft:nothing",
            "oak_stairs[shape=straight]",
            "oak_stairs[facing=up]",
            "oak_stairs[facing=east,facing=north]",
            "wheat[age=2]",
            "oak_stairs{}",
            "oak_stairs extra",
            "#minecraft:stairs",
            "",
        ] {
            assert_eq!(parse(&reg, registry, name), None, "{name:?}");
        }
    }

    #[test]
    fn a_block_key_resolves_its_default_state() {
        use mod_platform::__private::part_tests;
        let (_, registry) = blocks();
        mod_platform::__private::install(Default::default());
        crate::game::api_values::register_game_keys([
            "minecraft:oak_stairs".to_owned(),
            "minecraft:wheat".to_owned(),
        ]);
        crate::game::api_values::resolve_block_definitions(registry).unwrap();
        assert_eq!(
            crate::game::api_values::default_state(part_tests::block_key("oak_stairs")).unwrap(),
            BlockStateId(1)
        );
        assert_eq!(
            crate::game::api_values::default_state(part_tests::block_key("minecraft:wheat"))
                .unwrap(),
            BlockStateId(5)
        );
        // A valid key has no mapping on a different owning thread. Raw unknown slots are
        // refused by the generated host boundary, not revalidated by typed operations.
        let key = part_tests::block_key("minecraft:wheat");
        assert!(
            std::thread::spawn(move || crate::game::api_values::default_state(key))
                .join()
                .unwrap()
                .is_none()
        );
    }
}


