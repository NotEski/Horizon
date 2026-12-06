//! A level's world settings through a `LevelRef`
//! (docs/modding/src/how-to/native-mods.md, "Entity and level handles", #7387): the seed,
//! difficulty and game rules on the server, and weather on both sides.
//! Stale handles return `None`.
use super::{Dim, Game};
use horizon_client::command::vanilla::DIFFICULTIES;
use horizon_client::world::World;
use horizon_client_core::gamerules::Value as GameRuleValue;
use horizon_core::position::BlockPos;
use horizon_core::random::LegacyRandom;
use horizon_world::registry::BlockStateId;
use mod_api::{
    BoolGameRuleKey, FeatureFlags, LevelDimensionShape, LevelDimensionType, LevelReadError,
    LevelRef,
};
use std::sync::Arc;
use {horizon_core::dimension::Dimension as LevelDimension, horizon_world::level::LevelAccess};

fn weather_for_level(
    shape: horizon_client::chunk::LevelShape,
    is_end: bool,
    levels: (f32, f32),
) -> (f32, f32) {
    if shape.sky_light && !shape.has_ceiling && !is_end {
        levels
    } else {
        (0.0, 0.0)
    }
}

fn weather_for_world(world: &World, is_end: bool) -> (f32, f32) {
    weather_for_level(world.shape, is_end, world.weather.levels(1.0))
}

/// `Level.isRaining` and `isThundering` from the rain and thunder levels.
fn weather_flags((rain, thunder): (f32, f32)) -> (bool, bool) {
    (rain > 0.2, thunder > 0.9)
}

/// A read-only view of one level's column for `Level.isRainingAt`, so a level parked
/// while the server ticks another answers like the one in place.
struct RainView<'a> {
    world: &'a World,
    facts: &'a horizon_client::blocks::BlockFacts,
    biomes: &'a horizon_client::biome::Biomes,
    dimension: LevelDimension,
    raining: bool,
    /// `LevelAccess::random` asks for a generator; the read draws none.
    random: LegacyRandom,
}

impl horizon_world::level::BlockEntityNeighbors for RainView<'_> {}

impl LevelAccess for RainView<'_> {
    fn block_state(&self, pos: BlockPos) -> BlockStateId {
        self.world.block(pos.x, pos.y, pos.z)
    }
    fn set_raw(&mut self, _pos: BlockPos, _state: BlockStateId) -> Option<BlockStateId> {
        None
    }
    fn is_loaded(&self, pos: BlockPos) -> bool {
        self.world.loaded(pos.x, pos.z)
    }
    fn random(&mut self) -> &mut LegacyRandom {
        &mut self.random
    }
    fn game_time(&self) -> i64 {
        self.world.game_time
    }
    fn min_y(&self) -> i32 {
        self.world.shape.min_y
    }
    fn max_y(&self) -> i32 {
        self.world.shape.max_y()
    }
    fn sky_light(&self, pos: BlockPos) -> i32 {
        i32::from(self.world.light(pos.x, pos.y, pos.z) >> 4)
    }
    fn world_surface(&self, x: i32, z: i32) -> i32 {
        self.world.world_surface(x, z, |s| self.facts.is_air(s))
    }
    fn biome_name(&self, pos: BlockPos) -> Option<&str> {
        let chunk = self.world.chunks.get(&(pos.x >> 4, pos.z >> 4))?;
        Some(&self.biomes.get(chunk.biome(pos.x, pos.y, pos.z)).name)
    }
    fn is_raining(&self) -> bool {
        self.raining
    }
    fn dimension(&self) -> LevelDimension {
        self.dimension
    }
}

impl Game<'_> {
    /// The attribute stack a level reads (`Level.environmentAttributes`): its environment, its
    /// rain and thunder levels and its day clock's time.
    fn level_environment_in(
        &self,
        world: &World,
        dimension: Dim,
    ) -> (&horizon_client::environment::Environment, (f32, f32), i64) {
        // A client of a server has the environment its server's type made for a mod's level.
        let environment = match self
            .remote
            .as_ref()
            .and_then(|r| r.level_environment.as_ref())
        {
            Some(own) => own,
            None => match dimension {
                Dim::Overworld => self.res.environment(),
                Dim::Extra(_) => horizon_client::environment::Environment::for_level(
                    dimension.id(),
                    self.res.environment(),
                ),
                Dim::Nether => self.res.nether_environment(),
                Dim::End => self.res.end_environment(),
            },
        };
        let weather = weather_for_level(
            world.shape,
            dimension == Dim::End,
            self.world.weather.levels(1.0),
        );
        let day_time = self.command_clock_time(&self.level_clock_name(dimension));
        (environment, weather, day_time)
    }

    /// `Level.getSkyDarken`: the same dimension, time and weather calculation used by gameplay.
    pub(super) fn sky_darken_in(&self, world: &World, dimension: Dim) -> i32 {
        let (environment, (rain, thunder), day_time) = self.level_environment_in(world, dimension);
        horizon_client::environment::sky_darken(environment, day_time, rain, thunder)
    }

    /// `level.environmentAttributes().getValue(attribute, pos)` of a server level, active or
    /// parked, for a float attribute: the level's stack with the one biome at `pos` (no
    /// interpolator). None on a client, for a stale level, an unknown id or another type.
    pub(super) fn level_environment_float(
        &self,
        level: LevelRef,
        attribute: &str,
        pos: [f64; 3],
    ) -> Option<f32> {
        if !self.is_logical_server() {
            return None;
        }
        let world = self.native_level_read_world(level)?;
        let (environment, weather, _) =
            self.level_environment_in(world, Dim::from_id(level.dimension_id()));
        // `Mth.floor` of each coordinate, as the biome layer reads the position.
        let block = pos.map(|v| v.floor() as i32);
        let biomes = world_biomes!(self);
        let map = |zoomed: bool| {
            let info = biomes.get(self.native_biome_index(level, block, zoomed)?);
            Some(environment.biome(&info.name).unwrap_or(&info.attributes))
        };
        let id = attribute.strip_prefix("minecraft:").unwrap_or(attribute);
        // Each timeline reads the clock it names, 0 for one the world has not met.
        let clock = |name: &str| self.command_clock_time(name);
        match environment.value_at(id, &clock, weather, map(false), map(true))? {
            horizon_world::environment_attributes::Value::Float(value) => Some(value),
            _ => None,
        }
    }

    /// `Level.getSkyDarken` for an active or parked level, without switching dimensions.
    pub(super) fn level_get_sky_darken(&self, level: LevelRef) -> Option<i32> {
        let world = self.native_level_read_world(level)?;
        if level.dimension() == self.native_level_key() {
            return Some(self.sky_darken());
        }
        Some(self.sky_darken_in(world, Dim::from_id(level.dimension_id())))
    }

    /// The enabled feature flags as this side knows them: a client's are the server's, sent at
    /// join; a server's are its world's `enabled_features`.
    pub(super) fn enabled_feature_ids(&self) -> &Arc<[String]> {
        self.remote
            .as_ref()
            .map_or(&self.level.enabled_features, |remote| &remote.features)
    }
    /// Dimension shape of a loaded server level, including parked levels.
    pub(super) fn level_dimension_shape(&self, level: LevelRef) -> Option<LevelDimensionShape> {
        let shape = self.native_level_world(level)?.shape;
        Some(LevelDimensionShape::new(
            shape.min_y,
            shape.height,
            shape.logical_height,
            shape.sky_light,
            shape.has_ceiling,
        ))
    }

    /// The level's dimension type with its gameplay attributes, from the facts the game uses.
    pub(super) fn level_dimension_type(&self, level: LevelRef) -> Option<LevelDimensionType> {
        use horizon_world::dimension_type::{CardinalLight, Skybox};
        use horizon_world::worldgen::value_provider::IntProvider;
        self.native_level_read_world(level)?;
        let key = horizon_core::LevelKey::parse(level.dimension_id()).ok()?;
        let facts = self.dimension_facts_for(key);
        Some(LevelDimensionType {
            id: facts.id.clone(),
            min_y: facts.height.min_y,
            height: facts.height.height,
            logical_height: facts.height.logical_height,
            has_skylight: facts.height.has_skylight,
            has_ceiling: facts.height.has_ceiling,
            has_fixed_time: facts.has_fixed_time,
            has_ender_dragon_fight: facts.has_ender_dragon_fight,
            coordinate_scale: facts.coordinate_scale,
            ambient_light: facts.ambient_light,
            infiniburn: facts.infiniburn.clone(),
            monster_spawn_light_level: match facts.monster_spawn_light_level {
                IntProvider::Constant(n) => Some((n, n)),
                IntProvider::Uniform { min, max } => Some((min, max)),
                _ => None,
            },
            monster_spawn_block_light_limit: facts.monster_spawn_block_light_limit,
            skybox: match facts.skybox {
                Skybox::None => "none".to_owned(),
                Skybox::Overworld => "overworld".to_owned(),
                Skybox::End => "end".to_owned(),
            },
            cardinal_light: match facts.cardinal_light {
                CardinalLight::Default => "default".to_owned(),
                CardinalLight::Nether => "nether".to_owned(),
            },
            water_evaporates: facts.water_evaporates,
            fast_lava: facts.fast_lava,
            respawn_anchor_works: facts.respawn_anchor_works,
            nether_portal_spawns_piglin: facts.nether_portal_spawns_piglin,
            piglins_zombify: facts.piglins_zombify,
            snow_golem_melts: facts.snow_golem_melts,
            can_start_raid: facts.can_start_raid,
            sky_light_level: facts.sky_light_level,
            timelines: facts.timelines.clone(),
            default_clock: facts.default_clock.clone(),
            bed_can_sleep: facts.bed_rule.can_sleep.name().to_owned(),
            bed_can_set_spawn: facts.bed_rule.can_set_spawn.name().to_owned(),
            bed_destroy_on_use: facts.bed_rule.destroy_on_use,
            bed_destroy_on_leave: facts.bed_rule.destroy_on_leave,
            straw_bed_can_sleep: facts.straw_bed_rule.can_sleep.name().to_owned(),
            straw_bed_can_set_spawn: facts.straw_bed_rule.can_set_spawn.name().to_owned(),
            straw_bed_destroy_on_use: facts.straw_bed_rule.destroy_on_use,
            straw_bed_destroy_on_leave: facts.straw_bed_rule.destroy_on_leave,
        })
    }

    /// The sea level the game uses for the level (`Dim::sea_level`). None as the host call says.
    pub(super) fn level_sea_level(&self, level: LevelRef) -> Option<i32> {
        self.native_level_world(level)?;
        Some(Dim::sea_level_of_id(level.dimension_id()))
    }

    /// The world's seed (`WorldOptions.seed`), as `/seed` shows it.
    pub(super) fn level_seed(&self, level: LevelRef) -> Option<i64> {
        self.native_level_world(level)?;
        Some(self.level.seed)
    }
    /// The difficulty (`Level.getDifficulty`): `peaceful`, `easy`, `normal`
    /// or `hard`, as `/difficulty` names it.
    pub(super) fn level_difficulty(&self, level: LevelRef) -> Option<&'static str> {
        self.native_level_world(level)?;
        DIFFICULTIES.get(usize::from(self.ui.difficulty)).copied()
    }
    /// `ServerLevel.getCurrentDifficultyAt(pos)` in the level the handle names, in place or
    /// parked.
    pub(super) fn level_local_difficulty(
        &self,
        level: LevelRef,
        pos: [i32; 3],
    ) -> Option<mod_api::Difficulty> {
        let world = self.native_level_world(level)?;
        let at = pos.map(f64::from);
        Some(super::creatures::local_difficulty_in(world, at).into())
    }
    /// Read a registered boolean game rule.
    pub(super) fn level_game_rule_bool(
        &self,
        level: LevelRef,
        key: BoolGameRuleKey,
    ) -> Option<bool> {
        self.native_level_world(level)?;
        self.ui
            .rules
            .bool_slot(mod_api::__private::game_rule_bool_slot(key)?)
    }
    /// Read a registered integer game rule.
    pub(super) fn level_game_rule_int(
        &self,
        level: LevelRef,
        key: mod_api::IntGameRuleKey,
    ) -> Option<i32> {
        self.native_level_world(level)?;
        self.ui
            .rules
            .int_slot(mod_api::__private::game_rule_int_slot(key)?)
    }
    /// Game rule `rule` (`minecraft:keep_inventory` or `keep_inventory`), as
    /// `/gamerule` queries it: None for an unknown rule.
    pub(super) fn level_game_rule(
        &self,
        level: LevelRef,
        rule: &str,
    ) -> Result<Option<GameRuleValue>, LevelReadError> {
        self.native_level_world_result(level)?;
        Ok(self.ui.rules.get(rule))
    }
    /// `/gamerule <rule> <value>` from a mod: the world's rule changes, `game_rule_changed`
    /// fires with no actor and the clients get the rules. The rule already at `value` is true
    /// with nothing fired; an unknown rule, a value of the other kind or out of range is false.
    pub(super) fn level_set_game_rule(
        &mut self,
        level: LevelRef,
        rule: &str,
        value: GameRuleValue,
    ) -> bool {
        if self.native_level_world(level).is_none() {
            return false;
        }
        let Some(rule) = self.ui.rules.rule(rule).cloned() else {
            return false;
        };
        let fits = match (rule.default, value) {
            (GameRuleValue::Bool(_), GameRuleValue::Bool(_)) => true,
            (GameRuleValue::Int(_), GameRuleValue::Int(v)) => (rule.min..=rule.max).contains(&v),
            _ => false,
        };
        if fits && self.ui.rules.get(&rule.name) != Some(value) {
            self.set_game_rule(&rule, value, None);
        }
        fits
    }
    /// `/time set <time>` in the level a handle names, on its default clock: `time_skip`
    /// (cause `mod`) may keep the old time; the clock's partial tick restarts.
    pub(super) fn level_set_clock_time(&mut self, level: LevelRef, time: i64) -> bool {
        if time < 0 || self.native_level_world(level).is_none() {
            return false;
        }
        let dim = Dim::from_id(level.dimension_id());
        if self.dimension_type_of(dim).default_clock.is_none() {
            return false;
        }
        let clock = self.level_clock_name(dim);
        let total = self.command_clock_time(&clock);
        if total == time {
            return true;
        }
        let mut cancel = false;
        self.native_time_skip(level.dimension_id(), total, time, "mod", &mut cancel);
        if cancel {
            return false;
        }
        self.set_command_clock_time(&clock, time);
        self.command_clock_state(&clock).partial = 0.0;
        true
    }
    /// Every game rule the world has (`GameRules`) with its current value, by `minecraft:` id
    /// (`max_minecart_speed` only with minecart improvements): None for a stale handle and on
    /// a client.
    pub(super) fn level_game_rules(
        &self,
        level: LevelRef,
    ) -> Result<Vec<(String, GameRuleValue)>, LevelReadError> {
        self.native_level_world_result(level)?;
        let rules = &self.ui.rules;
        Ok(rules
            .available_rules()
            .filter_map(|r| Some((r.name.clone(), rules.get(&r.name)?)))
            .collect())
    }
    /// The rain and thunder levels, each 0.0 to 1.0 (`Level.getRainLevel`,
    /// `getThunderLevel` at partial tick 1.0): both 0 in a level with no weather.
    /// Reads any open server level or the client's current synchronized level;
    /// None for a stale handle, an unavailable level or a client not logged in.
    pub(super) fn level_weather(&self, level: LevelRef) -> Option<(f32, f32)> {
        let world = self.native_level_read_world(level)?;
        Some(weather_for_world(
            world,
            level.dimension() == Dim::End.key(),
        ))
    }
    /// Whether it rains (`Level.isRaining`: a rain level above 0.2).
    pub(super) fn level_is_raining(&self, level: LevelRef) -> Option<bool> {
        let world = self.native_level_world(level)?;
        Some(
            weather_flags(weather_for_world(
                world,
                level.dimension() == Dim::End.key(),
            ))
            .0,
        )
    }
    /// `Level.isRainingAt(pos)` in the level a handle names, the one in place or a parked one:
    /// it rains there and `pos` is under open sky in a biome that rains. None for a stale
    /// handle, on a client, and where `pos` is not loaded or outside the world's height; a
    /// read never loads a chunk.
    pub(super) fn level_is_raining_at(&self, level: LevelRef, pos: [i32; 3]) -> Option<bool> {
        let world = self.native_level_world(level)?;
        if !world.is_loaded_at(pos[0], pos[1], pos[2]) {
            return None;
        }
        let view = RainView {
            world,
            facts: self.res.facts(),
            biomes: world_biomes!(self),
            dimension: Dim::from_id(level.dimension_id()).level(),
            raining: self.level_is_raining(level)?,
            random: LegacyRandom::new(0),
        };
        Some(
            self.res
                .behaviours()
                .is_raining_at(&view, BlockPos::new(pos[0], pos[1], pos[2])),
        )
    }
    /// `LevelReader.enabledFeatures` of the level a handle names. Every level of a world shares
    /// the world's flags. None for a stale handle and on a client.
    pub(super) fn level_enabled_features(&self, level: LevelRef) -> Option<FeatureFlags> {
        self.native_level_world(level)?;
        Some(FeatureFlags::new(self.enabled_feature_ids().clone()))
    }
    /// Whether it thunders (`Level.isThundering`: a thunder level above 0.9).
    pub(super) fn level_is_thundering(&self, level: LevelRef) -> Option<bool> {
        let world = self.native_level_world(level)?;
        Some(
            weather_flags(weather_for_world(
                world,
                level.dimension() == Dim::End.key(),
            ))
            .1,
        )
    }
}

#[cfg(test)]
mod tests {
    
    
    
    
    
    



    #[test]
    fn weather_requires_skylight_no_ceiling_and_not_end() {
        use horizon_client::chunk::LevelShape;
        let rain = (1.0, 0.5);
        assert_eq!(
            super::weather_for_level(LevelShape::OVERWORLD, false, rain),
            rain
        );
        assert_eq!(
            super::weather_for_level(LevelShape::NETHER, false, rain),
            (0.0, 0.0)
        );
        assert_eq!(
            super::weather_for_level(LevelShape::END, true, rain),
            (0.0, 0.0)
        );
        let mut skyless = LevelShape::OVERWORLD;
        skyless.sky_light = false;
        assert_eq!(super::weather_for_level(skyless, false, rain), (0.0, 0.0));
        assert_eq!(
            super::weather_for_level(LevelShape::OVERWORLD.with_ceiling(true), false, rain),
            (0.0, 0.0)
        );
    }

    #[test]
    fn rain_and_thunder_start_above_vanillas_thresholds() {
        assert_eq!(super::weather_flags((0.2, 0.0)), (false, false));
        assert_eq!(super::weather_flags((0.21, 0.9)), (true, false));
        assert_eq!(super::weather_flags((1.0, 0.95)), (true, true));
    }
}
