//! A level whose terrain a mod's chunk generator writes, with the vanilla stages it asks for
//! ([`VanillaStages`]): the noise generator's pipeline over the level's noise settings and biome
//! source, with the mod's terrain in place of `NoiseBasedChunkGenerator.doFill`. The material
//! rule and the carvers run after it as `buildTerrain` runs them after its fill, and the
//! structures and features as the base `ChunkGenerator` runs them.
use super::*;
use crate::worldgen::mod_generators::{ChunkAccess, ModChunkGenerator, VanillaStages};
use crate::worldgen::terrain::TerrainError;

/// A mod's terrain and the stages its level runs. `stages.structures` is off when the world's
/// structures are.
pub(super) struct ModTerrain {
    /// The registered generator's id, for the refusals.
    id: String,
    level: Box<str>,
    generator: Arc<dyn ModChunkGenerator>,
    pub(super) stages: VanillaStages,
}

impl ModTerrain {
    /// The fill of `buildTerrain`: the mod's blocks in `chunk`, which is air, within the noise's
    /// `min_y` and `height` as the noise fill writes, and the worldgen heightmaps the noise fill
    /// keeps (`ChunkStatus.NOISE`'s), which the material rule and the carvers read.
    pub(super) fn fill(
        &self,
        chunk: &mut TerrainChunk<'_, GenBlockStates>,
        registry: &'static BlockRegistry,
        seed: i64,
        [min_y, height]: [i32; 2],
    ) -> Result<(), TerrainError> {
        self.generator.build_terrain(&mut Filling {
            chunk,
            registry,
            level: &self.level,
            seed,
            min_y,
            height,
        });
        chunk.prime_heightmaps(&[HeightmapType::OceanFloorWg, HeightmapType::WorldSurfaceWg])
    }
}

/// The proto chunk as a mod's generator writes it: its noise range only.
struct Filling<'a, 'r> {
    chunk: &'a mut TerrainChunk<'r, GenBlockStates>,
    registry: &'static BlockRegistry,
    level: &'a str,
    seed: i64,
    min_y: i32,
    height: i32,
}

impl ChunkAccess for Filling<'_, '_> {
    fn registry(&self) -> &'static BlockRegistry {
        self.registry
    }
    fn pos(&self) -> ChunkPos {
        self.chunk.position()
    }
    fn level(&self) -> &str {
        self.level
    }
    fn seed(&self) -> i64 {
        self.seed
    }
    fn min_y(&self) -> i32 {
        self.min_y
    }
    fn height(&self) -> i32 {
        self.height
    }
    fn state(&self, name: &str) -> BlockStateId {
        super::super::structure::legacy::block_state(self.registry, name, &[])
    }
    fn state_with(&self, name: &str, properties: &[(&str, &str)]) -> BlockStateId {
        super::super::structure::legacy::block_state(self.registry, name, properties)
    }
    fn set_block(&mut self, [x, y, z]: [i32; 3], state: BlockStateId) -> bool {
        let pos = self.chunk.position();
        x >> 4 == pos.x
            && z >> 4 == pos.z
            && (self.min_y..self.min_y + self.height).contains(&y)
            && self.chunk.set_block_raw(x, y, z, state).is_ok()
    }
}

impl<R: RandomSource + 'static> Pipeline<R>
where
    R::Positional: Clone + Send + Sync,
{
    /// The pipeline of a mod's level: `terrain` in place of the noise, and decoration with the
    /// biomes' placed features only when it asks for them, and none when it asks for neither
    /// structures nor features. A stage the world's data cannot supply (no structure set, no
    /// placed features, a placed feature the game cannot place) refuses the level, naming the
    /// generator.
    pub(super) fn with_mod_terrain(
        mut self,
        terrain: Option<ModTerrain>,
    ) -> Result<Self, GeneratorError> {
        let Some(terrain) = terrain else {
            return Ok(self);
        };
        let (id, stages) = (terrain.id.as_str(), terrain.stages);
        if stages.structures && self.structures.is_none() {
            return Err(resource(format!(
                "chunk generator {id} asks for structures, but the world has no structure sets"
            )));
        }
        if !stages.features {
            // The structure pieces still place in FEATURES, so the decoration stays without them.
            self.decoration = if stages.structures {
                super::super::generator_decoration::Decoration::new_with(
                    &self.data,
                    &self.source,
                    Some(super::super::generator_decoration::FlatDecoration::NONE),
                )?
                .map(Arc::new)
            } else {
                None
            };
        }
        let asked = if stages.features {
            "features"
        } else {
            "structures"
        };
        if (stages.structures || stages.features) && self.decoration.is_none() {
            return Err(resource(format!(
                "chunk generator {id} asks for {asked}, but the world has no placed features"
            )));
        }
        if let Some(decoration) = self.decoration.as_ref().filter(|_| stages.features) {
            let unsupported = decoration.unsupported();
            if !unsupported.is_empty() {
                let features: Vec<String> = unsupported
                    .iter()
                    .map(|(name, error)| format!("{name} ({error})"))
                    .collect();
                return Err(resource(format!(
                    "chunk generator {id} asks for features the game cannot place: {}",
                    features.join(", ")
                )));
            }
        }
        self.mod_terrain = Some(terrain);
        Ok(self)
    }
}

impl OverworldGenerator {
    /// A level whose stem names `generator`, a mod's that asks for vanilla stages: its terrain,
    /// then those stages, over the stem's noise settings and biome source. `structures` is the
    /// world's `generate_structures`. A level whose stem names no noise settings, or ones the
    /// world lacks, is refused naming the generator and the settings.
    pub fn for_mod(
        data: Arc<GeneratorData>,
        seed: i64,
        level: &str,
        stem: &Value,
        generator: Arc<dyn ModChunkGenerator>,
        structures: bool,
    ) -> Result<Self, GeneratorError> {
        let id = stem["generator"]["type"].as_str().unwrap_or_default();
        match &stem["generator"]["settings"] {
            Value::String(name) if !data.settings.contains_key(name) => {
                return Err(resource(format!(
                    "chunk generator {id} runs vanilla stages over the unknown noise settings {name}"
                )));
            }
            Value::String(_) | Value::Object(_) => {}
            _ => {
                return Err(resource(format!(
                    "chunk generator {id} runs vanilla stages, but its level names no noise settings"
                )));
            }
        }
        let mut stages = generator.vanilla_stages();
        stages.structures &= structures;
        let terrain = ModTerrain {
            id: id.to_owned(),
            level: level.into(),
            generator,
            stages,
        };
        Self::from_stem(data, seed, stem, stages.structures, None, Some(terrain))
    }
}

#[cfg(test)]
mod tests {}
