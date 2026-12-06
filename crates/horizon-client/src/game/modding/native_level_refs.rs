//! A level's blocks, height and time through a `LevelRef`
//! (docs/modding/src/how-to/native-mods.md, "Entity and level handles", #7387). Server reads
//! reach any loaded level; both-side reads also reach the client's current level.
//! A handle of an earlier open or an unloaded block reads `None` (or `false`).
use super::Game;
use horizon_client::{
    mobs::spawn_rules,
    streaming::Streaming,
    ticket_levels::{self, ChunkTickets},
    world::World,
};
use horizon_core::{
    geometry::Direction,
    position::{BlockPos, ChunkPos},
};
use horizon_items::items::ItemStack;
use horizon_world::registry::BlockStateId;
use mod_api::world::mod_chunk_tickets::ModTicket;
use mod_api::{
    BlockHit, BlockTransformPreview, ChunkDeltaCursor, ChunkDeltas, ChunkRef, ChunkStatus,
    ChunkTicket, ClipBlock, ClipFluid, DimensionKey, FullChunkStatus, Hand, LevelRef, LightLayer,
    MapState, PlayerRef, RespawnData, TicketController, Vec3,
};

fn block_pos([x, y, z]: [i32; 3]) -> BlockPos {
    BlockPos::new(x, y, z)
}

/// Whether chunk `pos` lies inside the world (`/forceload`'s 30 million block bound).
fn chunk_in_world(pos: [i32; 2]) -> bool {
    const LIMIT: i32 = 30_000_000 >> 4;
    pos.iter().all(|c| (-LIMIT..LIMIT).contains(c))
}

/// Whether the mod running owns `controller`: a mod uses only the controllers it registered.
fn calling_mod_owns(controller: TicketController) -> bool {
    controller
        .owner()
        .is_some_and(|owner| mod_api::content::crash::current_native_mod() == Some(owner))
}

/// The stored light of `layer` at `pos` in `world`, as the game's own light query reads it.
pub(super) fn world_brightness(world: &World, layer: LightLayer, pos: [i32; 3]) -> i32 {
    let light = world.light(pos[0], pos[1], pos[2]);
    i32::from(match layer {
        LightLayer::Block => light & 15,
        LightLayer::Sky => light >> 4,
    })
}

/// A mod's registry id or `#tag`, namespaced as a command argument is.
fn normalized_selector(id: &str) -> String {
    use horizon_client::command::args::normalized;
    match id.strip_prefix('#') {
        Some(tag) => format!("#{}", normalized(tag)),
        None => normalized(id).into_owned(),
    }
}

/// Bound the synchronous generator work before constructing its spiral or height vector.
fn biome_search_within_budget(parameters: mod_api::BiomeSearch, height: i32) -> bool {
    if parameters.radius < 0
        || parameters.horizontal_step <= 0
        || parameters.vertical_step <= 0
        || height <= 0
    {
        return false;
    }
    let rings = parameters.radius as u64 / parameters.horizontal_step as u64;
    let width = 2 * rings + 1;
    // Clamping the origin into the build interval cannot increase this height count.
    let heights = (height as u64 - 1) / parameters.vertical_step as u64 + 1;
    width
        .checked_mul(width)
        .and_then(|columns| columns.checked_mul(heights))
        .is_some_and(|samples| samples <= mod_api::BiomeSearch::MAX_SAMPLES)
}

impl Game<'_> {
    pub(super) fn level_add_water_ticket(
        &mut self,
        level: LevelRef,
        min: [i32; 3],
        max: [i32; 3],
    ) -> Option<mod_api::WaterTicket> {
        let owner = mod_api::content::crash::current_native_mod()?;
        let owner_index = mod_api::__private::mod_index(owner)?;
        if !mod_api::__private::mod_index_on(owner_index) {
            return None;
        }
        self.native_level_world(level)?;
        let world = if level.dimension() == self.dim.key() {
            &mut self.world
        } else {
            self.levels.parked_world_mut_of(level.dimension_id())?
        };
        world
            .water_tickets
            .add(owner, min, max, || {
                mod_api::__private::mod_index_on(owner_index)
            })
            .map(|id| mod_api::WaterTicket::new(level, id))
    }

    pub(super) fn water_ticket_remove(&mut self, ticket: mod_api::WaterTicket) -> bool {
        let Some(owner) = mod_api::content::crash::current_native_mod() else {
            return false;
        };
        let Some(owner_index) = mod_api::__private::mod_index(owner) else {
            return false;
        };
        if !mod_api::__private::mod_index_on(owner_index) {
            return false;
        }
        let level = ticket.level();
        if self.native_level_world(level).is_none() {
            return false;
        }
        let world = if level.dimension() == self.dim.key() {
            &mut self.world
        } else if let Some(world) = self.levels.parked_world_mut_of(level.dimension_id()) {
            world
        } else {
            return false;
        };
        world.water_tickets.remove(owner, ticket.id())
    }

    pub(super) fn level_has_water_ticket(&self, level: LevelRef, pos: [i32; 3]) -> bool {
        self.native_level_world(level)
            .is_some_and(|world| world.water_tickets.contains(pos))
    }

    /// `ServerLevel.findClosestBiome3d`, using the same generator query as `/locate biome`.
    pub(super) fn level_find_closest_biome(
        &self,
        level: LevelRef,
        biome: &str,
        parameters: mod_api::BiomeSearch,
    ) -> Option<mod_api::BiomeSearchResult> {
        let world = self.native_level_world(level)?;
        if !biome_search_within_budget(parameters, world.shape.max_y() - world.shape.min_y) {
            return None;
        }
        let terrain = if level.dimension() == self.dim.key() {
            self.end.locator()
        } else {
            self.levels.parked_locator_of(level.dimension_id())
        }?;
        let selector = normalized_selector(biome);
        let allowed = |name: &str| self.biome_matches(&selector, name);
        let query = horizon_world::worldgen::generator::BiomeSearch {
            allowed: &allowed,
            origin: parameters.origin,
            radius: parameters.radius,
            horizontal: parameters.horizontal_step,
            vertical: parameters.vertical_step,
            // Resident columns are padded to the Overworld's storage span.
            // BiomeSource searches use the dimension's build range instead.
            min_y: world.shape.min_y,
            max_y: world.shape.max_y() - 1,
        };
        terrain
            .find_closest_biome(&query)
            .map(|(biome, position)| mod_api::BiomeSearchResult::new(biome, position))
    }

    /// `ServerLevel.findNearestMapStructure` without skipping known starts, through
    /// the generator search `/locate structure` runs.
    pub(super) fn level_find_nearest_structure(
        &self,
        level: LevelRef,
        structure: &str,
        parameters: mod_api::StructureSearch,
    ) -> Option<mod_api::StructureSearchResult> {
        self.native_level_world(level)?;
        // Inside the world the placement cells' chunks stay far from overflowing.
        if !(0..=mod_api::StructureSearch::MAX_RADIUS).contains(&parameters.radius)
            || !horizontal_in_bounds(parameters.origin)
        {
            return None;
        }
        let terrain = if level.dimension() == self.dim.key() {
            self.end.locator()
        } else {
            self.levels.parked_locator_of(level.dimension_id())
        }?;
        let names = self.structure_names(&normalized_selector(structure));
        terrain
            .locate(&names, parameters.origin, parameters.radius)
            .map(|(structure, position)| mod_api::StructureSearchResult::new(structure, position))
    }

    /// `StructureManager.getStructureAt` and `getStructureWithPieceAt`: the starts the chunk
    /// at `pos` refers to whose box holds it, through the read the location predicate uses.
    pub(super) fn level_structures_at(
        &self,
        level: LevelRef,
        pos: [i32; 3],
    ) -> Option<Vec<mod_api::StructureAt>> {
        let world = self.native_level_world(level)?;
        // The starts behind the chunk's references come from the terrain that locates them, and
        // only from those it holds: a mod's read loads no chunk and builds no start. A level that
        // can't resolve a reference can't say which structures are there, which isn't "none".
        let locator = || {
            if level.dimension() == self.dim.key() {
                self.end.locator()
            } else {
                self.levels.parked_locator_of(level.dimension_id())
            }
        };
        Some(
            super::structures::cached_structures_reaching_in(world, &locator, pos)?
                .into_iter()
                .map(|reach| mod_api::StructureAt::new(reach.name, reach.in_box, reach.in_piece))
                .collect(),
        )
    }

    /// `LevelReader.getBiome`: the noise cell selected by this level's BiomeManager zoom.
    /// Unlike a generating server query, an absent selected column returns None.
    fn native_read_biome(&self, level: LevelRef, pos: [i32; 3]) -> Option<String> {
        let biome = self.native_biome_index(level, pos, true)?;
        Some(world_biomes!(self).get(biome).name.clone())
    }

    /// The biome at `pos` in the world's biome table: `zoomed`, `LevelReader.getBiome` through
    /// the level's biome zoom; otherwise the noise biome of the block's quart
    /// (`BiomeManager.getNoiseBiomeAtPosition`). None for a stale level or an unloaded column.
    pub(super) fn native_biome_index(
        &self,
        level: LevelRef,
        pos: [i32; 3],
        zoomed: bool,
    ) -> Option<u16> {
        let world = self.native_level_read_world(level)?;
        let [qx, qy, qz] = if zoomed {
            let streaming = if level.dimension() == self.native_level_key() {
                &self.streaming
            } else {
                self.levels.parked_streaming_of(level.dimension_id())?
            };
            streaming.biome_zoom.quart_at_block(block_pos(pos))
        } else {
            pos.map(|v| v >> 2)
        };
        let chunk = world.chunks.get(&(qx >> 2, qz >> 2))?;
        // ChunkAccess clamps to the dimension's height, not our padded storage.
        // Clamp before conversion to preserve signed block-coordinate extremes.
        let min_qy = world.shape.min_y >> 2;
        let max_qy = (world.shape.max_y() - 1) >> 2;
        let y = qy.clamp(min_qy, max_qy) << 2;
        Some(chunk.biome(qx << 2, y, qz << 2))
    }

    /// The authoritative server's `LevelReader.getBiome`, including parked levels.
    pub(super) fn level_biome_at(&self, level: LevelRef, pos: [i32; 3]) -> Option<String> {
        if !self.is_logical_server() {
            return None;
        }
        self.native_read_biome(level, pos)
    }

    /// The client's current copy of `LevelReader.getBiome`, never an authoritative server read.
    pub(super) fn level_client_biome(&self, level: LevelRef, pos: [i32; 3]) -> Option<String> {
        if self.is_logical_server() {
            return None;
        }
        self.native_read_biome(level, pos)
    }

    /// A biome's natural spawners by category from the world's biome table.
    pub(super) fn level_biome_spawners(
        &self,
        level: LevelRef,
        biome: &str,
    ) -> Option<Vec<mod_api::world::biome::BiomeSpawners>> {
        self.native_level_read_world(level)?;
        world_biomes!(self).spawners(biome)
    }

    /// A biome's own sky, fog and water colours from the world's biome table.
    pub(super) fn level_biome_effects(
        &self,
        level: LevelRef,
        biome: &str,
    ) -> Option<mod_api::world::biome::BiomeEffects> {
        self.native_level_read_world(level)?;
        world_biomes!(self).effects(biome)
    }

    /// Whether a biome is in a biome tag, by the world's live tag tables.
    pub(super) fn level_biome_in_tag(
        &self,
        level: LevelRef,
        biome: &str,
        tag: &str,
    ) -> Option<bool> {
        self.native_level_read_world(level)?;
        if !world_biomes!(self).contains(biome) {
            return None;
        }
        let features = self.res.behaviours().live_features()?;
        Some(features.biome_in_tag(biome, tag.strip_prefix('#').unwrap_or(tag)))
    }

    /// A biome's `Biome.ClimateSettings` from the world's biome table, data packs included.
    pub(super) fn level_biome_properties(
        &self,
        level: LevelRef,
        biome: &str,
    ) -> Option<mod_api::BiomeProperties> {
        self.native_level_read_world(level)?;
        world_biomes!(self).properties(biome)
    }

    /// `ServerLevel.getLogicalHeight`: the dimension's logical height, not its build height.
    pub(super) fn level_logical_height(&self, level: LevelRef) -> Option<i32> {
        Some(self.native_level_read_world(level)?.shape.logical_height)
    }

    /// `BlockGetter.getBlockFloorHeight` with an empty collision context.
    /// Uses the normal dynamic shapes, querying below only when this shape is empty.
    pub(super) fn level_block_floor_height(
        &self,
        level: LevelRef,
        [x, y, z]: [i32; 3],
    ) -> Option<f64> {
        let world = self.native_level_read_world(level)?;
        if !world.loaded(x, z) || !world.shape.contains_y(y) {
            return None;
        }
        let here = self.block_collision_shape_in(world, [x, y, z]);
        let below = if here.is_empty() {
            self.block_collision_shape_in(world, [x, y.checked_sub(1)?, z])
        } else {
            horizon_core::geometry::VoxelShape::empty()
        };
        Some(horizon_core::geometry::block_floor_height(&here, || &below))
    }

    /// The border of a resident server level, through the handle's lifetime check.
    pub(super) fn level_world_border(&self, level: LevelRef) -> Option<[f64; 4]> {
        self.native_level_world(level)?;
        Some(self.border.bounds())
    }
    /// The world a handle names now, or None for a stale or foreign one.
    pub(super) fn native_level_world(&self, level: LevelRef) -> Option<&World> {
        self.native_level_world_result(level).ok()
    }
    /// The single residency boundary for typed server-level reads.
    pub(super) fn native_level_world_result(
        &self,
        level: LevelRef,
    ) -> Result<&World, mod_api::LevelReadError> {
        if !self.is_logical_server() {
            return Err(mod_api::LevelReadError::Unavailable);
        }
        if !self.level_handle_current(level) {
            return Err(mod_api::LevelReadError::Stale);
        }
        if level.dimension() == self.dim.key() {
            return Ok(&self.world);
        }
        self.levels
            .parked_world_of(level.dimension_id())
            .ok_or(mod_api::LevelReadError::Stale)
    }
    /// The world a handle names for a read that works on both sides: the
    /// server's level, or on a client the one it shows (`Minecraft.level`, its
    /// copy of the server's). None for a stale handle or another dimension.
    pub(super) fn native_level_read_world(&self, level: LevelRef) -> Option<&World> {
        if self.is_logical_server() {
            return self.native_level_world(level);
        }
        (self.remote.as_ref().is_some_and(|r| r.logged_in)
            && self.level_handle_current(level)
            && level.dimension() == self.native_level_key())
        .then_some(&self.world)
    }
    /// Find a loaded chunk in an open server level.
    pub(super) fn chunk(&self, level: LevelRef, pos: [i32; 2]) -> Option<ChunkRef> {
        self.native_level_world(level)?
            .chunks
            .contains_key(&(pos[0], pos[1]))
            .then_some(mod_api::__private::game::chunk_ref(level, pos))
    }
    /// Every loaded chunk of an open server level as handles, ordered by chunk x then z. None
    /// for a stale handle or on a client. Loads nothing.
    pub(super) fn level_loaded_chunks(&self, level: LevelRef) -> Option<Vec<ChunkRef>> {
        let mut positions: Vec<(i32, i32)> = self
            .native_level_world(level)?
            .chunks
            .keys()
            .copied()
            .collect();
        positions.sort_unstable();
        Some(
            positions
                .into_iter()
                .map(|(x, z)| mod_api::__private::game::chunk_ref(level, [x, z]))
                .collect(),
        )
    }
    /// Read the current client level's residency and content journal without loading any chunk.
    pub(super) fn level_chunk_deltas(
        &self,
        level: LevelRef,
        since: Option<ChunkDeltaCursor>,
    ) -> Option<ChunkDeltas> {
        if self.native_client_level()? != level {
            return None;
        }
        let chunks = &self.world.chunks;
        let now = chunks.touch_cursor();
        let cursor = ChunkDeltaCursor::new(level, now);
        let touched = since
            .and_then(|since| since.for_level(level))
            .filter(|&(_, seq)| seq <= now.1)
            .and_then(|since| chunks.touched_since(since));
        let loaded = |&(x, z)| mod_api::__private::built::chunk_delta([x, z], true);
        let full = touched.is_none();
        let mut changes: Vec<_> = match touched {
            Some(keys) => keys.map(loaded).collect(),
            None => chunks.keys().map(loaded).collect(),
        };
        changes.sort_unstable_by_key(|delta| delta.pos);
        if !full {
            changes.dedup_by_key(|delta| delta.pos);
            for delta in &mut changes {
                let [x, z] = delta.pos;
                delta.loaded = chunks.contains_key(&(x, z));
            }
        }
        Some(mod_api::__private::built::chunk_deltas(cursor, full, changes))
    }
    /// Whether this chunk is loaded; false on a client or for a stale handle.
    pub(super) fn chunk_loaded(&self, chunk: ChunkRef) -> bool {
        self.chunk(chunk.level(), chunk.pos()).is_some()
    }
    /// The status of a loaded chunk. Proto chunks are not exposed here.
    pub(super) fn chunk_status(&self, chunk: ChunkRef) -> Option<ChunkStatus> {
        self.chunk(chunk.level(), chunk.pos())
            .map(|_| ChunkStatus::Full)
    }
    /// Ticket state belongs to the same resident server level as the chunk, not necessarily
    /// the level being ticked. Looking at a parked chunk does not switch the level in.
    fn resident_chunk_ticket_sources(
        &self,
        level: LevelRef,
        chunk: (i32, i32),
    ) -> Option<(&ChunkTickets, &Streaming)> {
        if !self.is_logical_server() || !self.level_handle_current(level) {
            return None;
        }
        if level.dimension() == self.dim.key() {
            return self
                .world
                .chunks
                .contains_key(&chunk)
                .then_some((&self.tickets, &self.streaming));
        }
        self.levels
            .parked_of(level.dimension_id())?
            .resident_chunk_ticket_sources(chunk)
    }
    /// `ChunkHolder.getFullStatus`: the loading track alone determines a resident chunk's status.
    pub(super) fn chunk_full_status(&self, chunk: ChunkRef) -> Option<FullChunkStatus> {
        let [x, z] = chunk.pos();
        let (tickets, _) = self.resident_chunk_ticket_sources(chunk.level(), (x, z))?;
        Some(match tickets.loading_level(x, z) {
            ..=ticket_levels::ENTITY_TICKING => FullChunkStatus::EntityTicking,
            ticket_levels::BLOCK_TICKING => FullChunkStatus::BlockTicking,
            ticket_levels::FULL => FullChunkStatus::Full,
            _ => FullChunkStatus::Inaccessible,
        })
    }
    /// Direct tickets only: the scheduler's sources and the individual owners of its forced input.
    pub(super) fn chunk_tickets(&self, chunk: ChunkRef) -> Option<Vec<ChunkTicket>> {
        let [x, z] = chunk.pos();
        let pos = (x, z);
        let (tickets, streaming) = self.resident_chunk_ticket_sources(chunk.level(), pos)?;
        let mut direct = Vec::new();
        let mut push = |kind: &str, level| direct.push(ChunkTicket::new(kind.into(), level));
        tickets.visit_direct_tickets(pos, &mut push);
        let forced_level = i32::from(ticket_levels::ENTITY_TICKING);
        if streaming.commanded().contains(&pos) {
            push("forced", forced_level);
        }
        for controller in streaming
            .mod_tickets()
            .controllers_at(pos)
            .filter_map(TicketController::from_slot)
        {
            push(controller.id(), forced_level);
        }
        direct.sort_unstable_by(|a, b| (&a.kind, a.level).cmp(&(&b.kind, b.level)));
        Some(direct)
    }
    /// The section Y coordinates (bottom up) of a loaded chunk whose palette may hold
    /// any state of `block` (`PalettedContainer.maybeHas`). None on a client, for a
    /// stale handle, or when the chunk is not loaded.
    pub(super) fn chunk_sections_with_block(
        &self,
        chunk: ChunkRef,
        block: mod_api::BlockKey,
    ) -> Option<Vec<i32>> {
        let world = self.native_level_world(chunk.level())?;
        let [cx, cz] = chunk.pos();
        let loaded = world.chunks.get(&(cx, cz))?;
        let name = block.id(self);
        if name.is_empty() {
            return Some(Vec::new());
        }
        let registry = self.pack.assets.registry;
        let min_section = loaded.min_y() >> 4;
        Some(
            loaded
                .sections
                .iter()
                .enumerate()
                .filter(|(_, section)| {
                    section.blocks.maybe_has(|v| {
                        registry
                            .state(BlockStateId(v))
                            .is_some_and(|s| s.name == name)
                    })
                })
                .map(|(index, _)| min_section + index as i32)
                .collect(),
        )
    }
    /// A handle for chunk `pos` of an open level, loaded or not, so a mod can
    /// force an unloaded chunk. None for a stale handle, on a client, and for
    /// a chunk outside the world (`ChunkPos` past 30 million blocks).
    pub(super) fn level_chunk_ref(&self, level: LevelRef, pos: [i32; 2]) -> Option<ChunkRef> {
        self.native_level_world(level)?;
        chunk_in_world(pos).then_some(ChunkRef::new(level, pos))
    }
    /// The streaming of the level a handle names now, or None for a stale or
    /// foreign one.
    fn native_level_streaming(&self, level: LevelRef) -> Option<&Streaming> {
        self.native_level_world(level)?;
        if level.dimension() == self.dim.key() {
            return Some(&self.streaming);
        }
        self.levels.parked_streaming_of(level.dimension_id())
    }
    /// Whether `/forceload` holds the chunk (`ServerLevel.getForcedChunks`),
    /// loaded or not; a mod's own ticket on it does not count. None for a stale handle or on a client.
    pub(super) fn chunk_forced(&self, chunk: ChunkRef) -> Option<bool> {
        let [x, z] = chunk.pos();
        Some(
            self.native_level_streaming(chunk.level())?
                .commanded()
                .contains(&(x, z)),
        )
    }
    /// `/forceload add` or `remove` of one chunk (`ServerLevel.setChunkForced`):
    /// true when the forced set changed. A forced chunk is kept loaded and
    /// entity ticking, saved with the level, and the level keeps ticking
    /// without a player. This is the world's own `/forceload` state, not a
    /// ticket the mod owns: the chunk stays forced across restarts, and after
    /// the mod is unloaded or removed, until `set_forced(false)` or
    /// `/forceload remove` clears it. Adding a newly forced chunk loads it
    /// before returning, as vanilla does.
    /// False for a stale handle, on a client, and for a level the server
    /// has not opened.
    pub(super) fn chunk_set_forced(&mut self, chunk: ChunkRef, forced: bool) -> bool {
        if self.native_level_streaming(chunk.level()).is_none() {
            return false;
        }
        let [x, z] = chunk.pos();
        if chunk.level().dimension() == self.dim.key() {
            self.streaming
                .set_forced_loaded(&mut self.world, x, z, forced)
        } else {
            self.levels
                .force_parked_chunk(chunk.level().dimension_id(), x, z, forced)
                .unwrap_or(false)
        }
    }
    /// The mods validate the chunk tickets `dim`'s level loaded from its save,
    /// controller by controller (`LoadingValidationCallback.validateTickets`),
    /// and the survivors take hold. Tickets a mod added since the load (in
    /// `level_load`, say) are not candidates, and a controller registered
    /// without a validator keeps all of its tickets. Nothing is built while no
    /// mod listens.
    pub(super) fn validate_mod_chunk_tickets(&mut self, dim: super::Dim) {
        let mut loaded = self.streaming.take_loaded_tickets();
        if !loaded.is_empty() && mod_api::__private::listened(mod_api::HookId::ValidateTickets) {
            let mut controllers: Vec<u32> = loaded.iter().map(|t| t.controller).collect();
            controllers.sort_unstable();
            controllers.dedup();
            for slot in controllers {
                let Some(controller) = TicketController::from_slot(slot) else {
                    continue;
                };
                let Some(owner) = controller.owner().filter(|_| controller.validates()) else {
                    continue;
                };
                let (own, rest): (Vec<_>, Vec<_>) =
                    loaded.into_iter().partition(|t| t.controller == slot);
                let mut validation =
                    mod_api::world::mod_chunk_tickets::ControllerTickets::new(owner, own.clone());
                self.native_validate_tickets(dim.id(), controller, &mut validation);
                let removed = validation.into_removed();
                loaded = rest;
                loaded.extend(own.into_iter().filter(|t| !removed.contains(t)));
            }
        }
        for ticket in loaded {
            self.streaming.set_mod_forced(ticket, true);
        }
    }
    /// The chunk ticket of `controller` for `owner` on `chunk`
    /// (`TicketController.forceChunk`): true when the controller's tickets
    /// changed. The controller must be the calling mod's own.
    /// A chunk stays forced, entity ticking and saved, and its level keeps
    /// ticking, while any ticket or `/forceload` holds it. With
    /// `natural_spawning` the chunk joins the spawning chunks (inhabited
    /// time, thunder, a spawn attempt) while it lies in the spawning area of a
    /// player (`ChunkMap.collectSpawningChunks`); the local mob cap still lets
    /// mobs spawn only with a non-spectator within 128 blocks. One
    /// owner holds a plain and a natural-spawning ticket on a chunk apart. Tickets are
    /// scoped by (controller, owner, chunk), so two owners in one chunk, or
    /// two controllers, release separately. They are saved in
    /// `data/horizon/mod_chunk_tickets.dat` under the controller's id; when
    /// the world loads, those of a controller no loaded mod registers are
    /// discarded. False outside a mod's hook, for another mod's controller, on
    /// a client, for a chunk outside the world and for a level the server has
    /// not opened.
    pub(super) fn chunk_set_mod_forced(
        &mut self,
        chunk: ChunkRef,
        controller: TicketController,
        owner: mod_api::TicketOwner,
        forced: bool,
        natural_spawning: bool,
    ) -> bool {
        let [x, z] = chunk.pos();
        let ticket = ModTicket {
            controller: controller.slot(),
            owner,
            chunk: (x, z),
            natural_spawning,
        };
        self.mod_ticket_streaming(chunk, controller)
            .is_some_and(|streaming| streaming.set_mod_forced(ticket, forced))
    }
    /// A runtime-only ticket of `controller` for `operation` on `chunk`, as
    /// `chunk_set_mod_forced` holds a saved one, with the same refusals. Kept
    /// apart from the saved tickets: never written, never validated, never
    /// listed by `level_mod_forced_chunks`, and gone when its level closes.
    pub(super) fn chunk_set_transient_forced(
        &mut self,
        chunk: ChunkRef,
        controller: TicketController,
        operation: u128,
        forced: bool,
        natural_spawning: bool,
    ) -> bool {
        let [x, z] = chunk.pos();
        let ticket = horizon_client::mod_chunk_tickets::TransientTicket {
            controller: controller.slot(),
            operation,
            chunk: (x, z),
            natural_spawning,
        };
        self.mod_ticket_streaming(chunk, controller)
            .is_some_and(|streaming| streaming.set_transient_forced(ticket, forced))
    }
    /// The streaming of `chunk`'s level for a ticket of `controller`: None
    /// outside the calling mod's own controller, for a chunk outside the
    /// world and for a level the server has not opened.
    fn mod_ticket_streaming(
        &mut self,
        chunk: ChunkRef,
        controller: TicketController,
    ) -> Option<&mut Streaming> {
        if !calling_mod_owns(controller) {
            return None;
        }
        if self.native_level_streaming(chunk.level()).is_none() || !chunk_in_world(chunk.pos()) {
            return None;
        }
        let dimension = chunk.level().dimension_id();
        if dimension == self.dim.id() {
            Some(&mut self.streaming)
        } else {
            self.levels.parked_streaming_of_mut(dimension)
        }
    }

    /// The chunk tickets `controller` holds in the level, as (owner, chunk
    /// position, natural_spawning), in order. None for a stale handle, on a
    /// client, outside a mod's hook and for another mod's controller.
    pub(super) fn level_mod_forced_chunks(
        &self,
        level: LevelRef,
        controller: TicketController,
    ) -> Option<Vec<(mod_api::TicketOwner, [i32; 2], bool)>> {
        if !calling_mod_owns(controller) {
            return None;
        }
        let tickets = self.native_level_streaming(level)?.mod_tickets();
        Some(
            tickets
                .of_controller(controller.slot())
                .map(|t| (t.owner, [t.chunk.0, t.chunk.1], t.natural_spawning))
                .collect(),
        )
    }
    /// The level's force-loaded chunks (`/forceload query`), sorted as
    /// the command lists them. None for a stale handle or on a client.
    pub(super) fn level_forced_chunks(&self, level: LevelRef) -> Option<Vec<[i32; 2]>> {
        let mut forced: Vec<(i32, i32)> = self
            .native_level_streaming(level)?
            .commanded()
            .iter()
            .copied()
            .collect();
        forced.sort_unstable_by_key(|&(x, z)| ChunkPos::new(x, z).pack());
        Some(forced.into_iter().map(|(x, z)| [x, z]).collect())
    }
    /// The block state ID at `pos` (`Level.getBlockState`), without formatting a string.
    /// None for a chunk that isn't loaded or a `y` outside the world. On a client, the state
    /// the server sent for a column the client holds, of its own level or a viewed one.
    pub(super) fn level_block_state(&self, level: LevelRef, pos: [i32; 3]) -> Option<BlockStateId> {
        let world = self.native_level_view_world(level)?;
        let [x, y, z] = pos;
        world.is_loaded_at(x, y, z).then(|| world.block(x, y, z))
    }
    /// Preview a held tool's transformation without changing the block or stack. The existing
    /// block-tool hook fires with `simulated` true; listeners must not mutate the level in a
    /// simulation. The player must be live in the level in place, and the block must be loaded;
    /// parked levels cannot provide the hook's level context. A stale handle, invalid face,
    /// unavailable player or level, or no transformation returns None.
    pub(super) fn level_block_transform(
        &self,
        level: LevelRef,
        player: PlayerRef,
        hand: Hand,
        stack: &ItemStack,
        pos: [i32; 3],
        hit: BlockHit,
    ) -> Option<BlockTransformPreview> {
        use super::native_server::PlayerRead;
        let world = self.native_level_read_world(level)?;
        if level.dimension() != self.dim.key()
            || !world.is_loaded_at(pos[0], pos[1], pos[2])
            || !matches!(
                hit.face,
                [1, 0, 0] | [-1, 0, 0] | [0, 1, 0] | [0, -1, 0] | [0, 0, 1] | [0, 0, -1]
            )
        {
            return None;
        }
        let (offhand, sneaking) = match self.player_handle_read(player)? {
            PlayerRead::Acting { .. } if self.dim.key() == level.dimension() => {
                (self.offhand.as_ref(), self.keys.held(super::Mapping::Sneak))
            }
            PlayerRead::Guest(guest) if guest.dimension == level.dimension_id() => {
                (guest.offhand.as_ref(), guest.sneaking)
            }
            _ => return None,
        };
        let blocking = !sneaking && offhand.is_some_and(|s| self.blocks_attacks(s).is_some());
        let hit = super::Hit {
            pos,
            face: hit.face,
            point: hit.point,
            inside: hit.inside,
        };
        let (state, sound, loot, durability, particle, _) = self.block_transform_in(
            stack,
            &hit,
            super::TransformContext {
                world,
                player: Some(player.entity().id()),
                hand,
                blocking,
                simulated: true,
            },
        )?;
        use crate::game::api_values::TryIntoApi;
        Some(BlockTransformPreview::new(
            state.try_into_api().ok()?,
            sound,
            loot,
            durability,
            particle,
        ))
    }
    /// `FluidState.getFlow` at `pos`: the current that pushes an entity there, after the
    /// `fluid_flow` hook, as entities feel it. Zero where no fluid flows. None as for
    /// `block_state`.
    pub(super) fn level_fluid_flow(&self, level: LevelRef, pos: [i32; 3]) -> Option<Vec3> {
        let world = self.native_level_read_world(level)?;
        let [x, y, z] = pos;
        world.is_loaded_at(x, y, z).then(|| {
            let flow = horizon_client::entities::fluid_flow(
                world,
                &self.res.motion().fluids,
                &self.loop_context,
                block_pos(pos),
            );
            Vec3::new(flow.x, flow.y, flow.z)
        })
    }
    /// The block at `pos` without its properties: `minecraft:oak_stairs`.
    /// None as for `block_state`. API 381.
    pub(super) fn level_block(&self, level: LevelRef, pos: [i32; 3]) -> Option<mod_api::BlockKey> {
        self.level_block_state(level, pos)
            .and_then(|state| mod_api::__private::block_key(&self.res.facts().get(state).name))
    }
    /// Property `key` of the block state at `pos` (`BlockState.getValue`):
    /// `east` for `facing`. None for a block without it, or as for
    /// `block_state`. API 381.
    pub(super) fn level_block_property(
        &self,
        level: LevelRef,
        pos: [i32; 3],
        key: &str,
    ) -> Option<String> {
        let state = self.level_block_state(level, pos)?;
        self.pack
            .assets
            .registry
            .state(state)?
            .properties
            .get(key)
            .cloned()
    }
    /// Whether this is the level in place: the one the server ticks now, whose block entities
    /// the game's own capabilities read and write and whose capabilities
    /// `LevelRef::capability` looks up. False for a level parked while the server ticks
    /// another (its blocks can still be read), for a handle of an earlier open, and on a
    /// client.
    pub(super) fn level_in_place(&self, level: LevelRef) -> bool {
        self.is_logical_server()
            && self.level_handle_current(level)
            && self.dim.key() == level.dimension()
    }
    /// `f` over the game's own `SignalGetter` for the level in place, as the level's blocks
    /// and mods' parts answer it; `None` for another level, a stale handle or a client.
    /// A shared borrow also lends Parts their restricted read-only level host. Comparator
    /// outputs and moving-piston state come from this level's live tick state.
    fn native_level_signals<R>(
        &self,
        level: LevelRef,
        f: impl FnOnce(
            &horizon_world::level::Signals<'_, super::native_level_signals::ReadLevel<'_, '_>>,
        ) -> R,
    ) -> Option<R> {
        if !self.level_in_place(level) {
            return None;
        }
        let view = super::native_level_signals::ReadLevel { game: self, level };
        Some(f(&self.res.behaviours().signals(&view, &self.block_ticks)))
    }
    /// How strongly the block at `pos` powers the block on its `direction` side, power it
    /// conducts included (`SignalGetter.getSignal(pos, direction)`, as a block reads its
    /// neighbour `pos` that lies `direction` from it), 0 to 15. None for another level, a stale
    /// handle or a client. Takes a shared host and opens no transaction.
    pub(super) fn level_signal(
        &self,
        level: LevelRef,
        pos: [i32; 3],
        direction: Direction,
    ) -> Option<i32> {
        self.native_level_signals(level, |s| s.signal(block_pos(pos), direction))
    }
    /// The strong power alone that the block at `pos` gives that way
    /// (`SignalGetter.getDirectSignal(pos, direction)`), 0 to 15. None as for `signal`.
    pub(super) fn level_direct_signal(
        &self,
        level: LevelRef,
        pos: [i32; 3],
        direction: Direction,
    ) -> Option<i32> {
        self.native_level_signals(level, |s| s.direct_signal(block_pos(pos), direction))
    }
    /// The strongest strong power reaching the block at `pos` from its six neighbours
    /// (`SignalGetter.getDirectSignalTo`), 0 to 15. None as for `signal`.
    pub(super) fn level_direct_signal_to(&self, level: LevelRef, pos: [i32; 3]) -> Option<i32> {
        self.native_level_signals(level, |s| s.direct_signal_to(block_pos(pos)))
    }
    /// The strongest power reaching the block at `pos` from its six neighbours
    /// (`SignalGetter.getBestNeighborSignal`, what a dispenser or a piston reads), 0 to 15.
    /// None as for `signal`.
    pub(super) fn level_best_neighbor_signal(&self, level: LevelRef, pos: [i32; 3]) -> Option<i32> {
        self.native_level_signals(level, |s| s.best_neighbor_signal(block_pos(pos)))
    }
    /// Whether any neighbour powers the block at `pos` (`SignalGetter.hasNeighborSignal`),
    /// asking no side past the first that does. False where `signal` is None.
    pub(super) fn level_has_neighbor_signal(&self, level: LevelRef, pos: [i32; 3]) -> bool {
        self.native_level_signals(level, |s| s.has_neighbor_signal(block_pos(pos)))
            .unwrap_or(false)
    }
    /// `BlockState.isRedstoneConductor(level, pos)` for the block at `pos`, through the redstone
    /// engine's own query so the two never disagree. None for a position that isn't loaded, and
    /// as for `signal`.
    pub(super) fn level_is_redstone_conductor(
        &self,
        level: LevelRef,
        pos: [i32; 3],
    ) -> Option<bool> {
        let state = self.level_block_state(level, pos)?;
        self.native_level_signals(level, |s| s.is_redstone_conductor(state, block_pos(pos)))
    }
    /// Whether `pos` is inside the world's height and its chunk is loaded
    /// (`Level.isLoaded`, which is false outside `isInValidBounds`): a block
    /// read or write there finds the world. False on a client or for a stale
    /// handle: the position is not loaded here. On a client, a chunk it holds is loaded
    /// (`ClientLevel.hasChunkAt`). API 381.
    pub(super) fn level_is_loaded(&self, level: LevelRef, pos: [i32; 3]) -> bool {
        self.native_level_read_world(level)
            .is_some_and(|w| w.is_loaded_at(pos[0], pos[1], pos[2]))
    }
    /// The stored light of one layer at `pos` (`BlockAndLightGetter.getBrightness`), 0 to 15.
    /// None as for `block_state`: a position that isn't loaded has no light to read.
    pub(super) fn level_brightness(
        &self,
        level: LevelRef,
        layer: LightLayer,
        pos: [i32; 3],
    ) -> Option<i32> {
        // On a client, the level it shows or a level the server opened for viewing. On a server,
        // the level in place or parked (`native_level_world`).
        let world = self.native_level_view_world(level)?;
        world
            .is_loaded_at(pos[0], pos[1], pos[2])
            .then(|| world_brightness(world, layer, pos))
    }
    /// `BlockAndTintGetter.canSeeSky`: the sky light at `pos` is full. None as for
    /// `level_brightness`.
    pub(super) fn level_can_see_sky(&self, level: LevelRef, pos: [i32; 3]) -> Option<bool> {
        Some(self.level_brightness(level, LightLayer::Sky, pos)? >= 15)
    }
    /// `LevelReader.canSeeSkyFromBelowWater`: at and above the level's sea level `canSeeSky`;
    /// below it, the sky seen at sea level and nothing on the way down that dampens light but
    /// water, lava and bubble columns. The spawn rules' own scan. None on a client, for a stale
    /// handle and for a position that isn't loaded.
    pub(super) fn level_can_see_sky_from_below_water(
        &self,
        level: LevelRef,
        pos: [i32; 3],
    ) -> Option<bool> {
        let world = self.native_level_world(level)?;
        let [x, y, z] = pos;
        if !world.is_loaded_at(x, y, z) {
            return None;
        }
        let sea = self.level_sea_level(level)?;
        let facts = self.res.facts();
        Some(spawn_rules::sky_from_below_water(
            sea,
            y,
            |y| world_brightness(world, LightLayer::Sky, [x, y, z]) >= 15,
            |y| spawn_rules::lets_the_sky_through(facts, world.block(x, y, z)),
        ))
    }
    /// `LevelLightEngine.checkBlock` at `pos`, queued with the level's light edits: the next
    /// update asks a `dynamic_light` block's parts again (`ask_edited_light_emission`) and
    /// relights the cell, which `LightTables::differs` lets through for such a state set to
    /// itself. A check already queued there since the last ask queues nothing, as vanilla's
    /// queue is a set. False off the level in place, for a stale handle, on a client and for a
    /// position that isn't loaded.
    pub(super) fn level_check_light(&mut self, level: LevelRef, pos: [i32; 3]) -> bool {
        if !self.native_level_write_allowed(level, pos) || self.dim.key() != level.dimension() {
            return false;
        }
        let [x, y, z] = pos;
        let edits = &self.world.light_edits;
        if let Some(&i) = self.world.light_checks.get(&(x, y, z))
            && edits.get(i).is_some_and(|edit| edit.0 == (x, y, z))
        {
            return true;
        }
        self.world.light_checks.insert((x, y, z), edits.len());
        let state = self.world.block(x, y, z).0;
        self.world.light_edits.push(((x, y, z), state, state));
        true
    }
    /// The capability generation at `pos`, in an active or parked level. None for a stale
    /// handle, a client, an unloaded position and one outside build height.
    pub(super) fn level_capability_generation(
        &self,
        level: LevelRef,
        [x, y, z]: [i32; 3],
    ) -> Option<u64> {
        let world = self.native_level_world(level)?;
        (world.loaded(x, z) && world.shape.contains_y(y))
            .then(|| world.capability_generations.get((x, y, z)))
    }
    /// Moves the capability generation at `pos` on, at the root commit inside a transaction.
    /// False off the level in place, for a stale handle, on a client and for a position that
    /// isn't loaded.
    pub(super) fn level_invalidate_capabilities(
        &mut self,
        level: LevelRef,
        [x, y, z]: [i32; 3],
    ) -> bool {
        if !self.level_in_place(level)
            || !self.world.loaded(x, z)
            || !self.world.shape.contains_y(y)
        {
            return false;
        }
        self.after_commit(super::transactions::After::Capabilities((x, y, z)));
        true
    }
    /// `LivingEntity.hasLineOfSight`'s clip between two points (collider shapes, no fluids):
    /// whether it misses. None as for `level_clip`.
    pub(super) fn level_line_of_sight(
        &self,
        level: LevelRef,
        from: [f64; 3],
        to: [f64; 3],
    ) -> Option<bool> {
        let hit = self.level_clip(level, from, to, ClipBlock::Collider, ClipFluid::None)?;
        Some(hit.miss)
    }
    /// Whether `level` is a current handle on the server: what the world's own data (its
    /// respawn data and maps, shared by its levels) needs.
    fn native_world_data_allowed(&self, level: LevelRef) -> bool {
        self.is_logical_server() && self.level_handle_current(level)
    }
    /// `LevelData.getRespawnData`: the world spawn and its facing. None on a client, for a
    /// stale handle, and before the world has chosen its spawn.
    pub(super) fn level_respawn_data(&self, level: LevelRef) -> Option<RespawnData> {
        if !self.native_world_data_allowed(level) {
            return None;
        }
        let [yaw, pitch] = self.level.world_spawn_angle;
        Some(RespawnData {
            pos: self.level.world_spawn?,
            yaw,
            pitch,
        })
    }
    /// `/setworldspawn`'s write (`set_world_spawn`), for the Overworld's handle. False for
    /// another level, a stale handle, a client, a non-finite angle and a position outside the
    /// spawnable bounds.
    pub(super) fn level_set_respawn_data(
        &mut self,
        level: LevelRef,
        pos: [i32; 3],
        yaw: f32,
        pitch: f32,
    ) -> bool {
        if !self.native_world_data_allowed(level)
            || level.dimension() != DimensionKey::OVERWORLD
            || !(yaw.is_finite() && pitch.is_finite())
            || self.level_in_spawnable_bounds(level, pos) != Some(true)
        {
            return false;
        }
        self.set_world_spawn(pos, [yaw, pitch]);
        true
    }
    /// Map `id`'s saved data as it stands (`with_map`). None on a client, for a stale handle
    /// and for a map nothing made.
    pub(super) fn level_map_data(&self, level: LevelRef, id: i32) -> Option<MapState> {
        if !self.native_world_data_allowed(level) {
            return None;
        }
        self.with_map(id, |map| MapState {
            center: map.center,
            scale: map.scale,
            dimension: map.dimension.clone(),
            locked: map.locked,
            tracking: map.tracking,
            unlimited: map.unlimited,
            colors: map.colors.clone(),
        })
    }
    /// Repaint map `id` (`MapData::paint`). False for another length, a stale handle, a
    /// client, a map nothing made and a map whose pixels are all as given.
    pub(super) fn level_set_map_data(&mut self, level: LevelRef, id: i32, colors: &[u8]) -> bool {
        if !self.native_world_data_allowed(level) {
            return false;
        }
        self.map(id)
            .and_then(|map| map.paint(colors))
            .unwrap_or(false)
    }
    /// `MapItemSavedData.setLocked` for a mod's call (`set_locked`). False on a client, for a
    /// stale handle and a map nothing made; true otherwise, the flag set as given.
    pub(super) fn level_set_map_locked(&mut self, level: LevelRef, id: i32, locked: bool) -> bool {
        if !self.native_world_data_allowed(level) {
            return false;
        }
        match self.map(id) {
            Some(map) => {
                map.set_locked(locked);
                true
            }
            None => false,
        }
    }
    /// `MapItem.create` for a mod's call: a new map in `level`'s dimension, centred on `center`
    /// as given, at `scale` with `colors`. None on a client, for a stale handle, a scale over 4
    /// and a colour list that is not 128 by 128.
    pub(super) fn level_new_map(
        &mut self,
        level: LevelRef,
        center: [i32; 2],
        scale: u8,
        colors: &[u8],
    ) -> Option<i32> {
        if !self.native_world_data_allowed(level) || scale > 4 || colors.len() != 128 * 128 {
            return None;
        }
        let mut data = crate::game::maps::MapData::fresh(0.0, 0.0, scale, level.dimension_id());
        data.center = center;
        data.colors.copy_from_slice(colors);
        Some(self.new_map_id(data))
    }
    /// Queue the level to be saved at the start of the next server tick. False for a stale
    /// handle and on a client.
    pub(super) fn level_request_save(&mut self, level: LevelRef) -> bool {
        if self.native_level_world(level).is_none() {
            return false;
        }
        self.levels
            .request_save(super::Dim::from_id(level.dimension_id()));
        true
    }
    /// The due tick path for the block at `pos` now (`Behaviours::due_block_tick`). False for
    /// a refused write, a stale or parked handle, a client and an unloaded or out-of-height
    /// position.
    pub(super) fn level_block_tick(&mut self, level: LevelRef, pos: [i32; 3]) -> bool {
        if !self.native_level_tick_allowed(level, pos) {
            return false;
        }
        let at = block_pos(pos);
        self.with_level(|b, level, ticks| b.due_block_tick(level, ticks, at));
        let _ = self.process_level_events();
        true
    }
    /// The flow step of the fluid at `pos` now (`Behaviours::scheduled_fluid_tick`, the body of
    /// a due fluid tick). False as for `level_block_tick`.
    pub(super) fn level_fluid_tick(&mut self, level: LevelRef, pos: [i32; 3]) -> bool {
        if !self.native_level_tick_allowed(level, pos) {
            return false;
        }
        let at = block_pos(pos);
        self.with_level(|b, level, ticks| b.scheduled_fluid_tick(level, ticks, at));
        let _ = self.process_level_events();
        true
    }
    /// `tickChunk`'s random tick of `pos` now (`Behaviours::random_tick`). False as for
    /// `level_block_tick`.
    pub(super) fn level_block_random_tick(&mut self, level: LevelRef, pos: [i32; 3]) -> bool {
        if !self.native_level_tick_allowed(level, pos) {
            return false;
        }
        let at = block_pos(pos);
        self.with_level(|b, level, ticks| b.random_tick(level, ticks, at));
        let _ = self.process_level_events();
        true
    }
    /// Whether a tick may run at `pos`: a current handle of the level in place on the server,
    /// a loaded position inside the build height.
    fn native_level_tick_allowed(&self, level: LevelRef, pos: [i32; 3]) -> bool {
        self.native_world_data_allowed(level)
            && self.dim.key() == level.dimension()
            && self.world.loaded(pos[0], pos[2])
            && self.world.shape.contains_y(pos[1])
    }
    /// `ServerLevel.findLightningTargetAround` (`lightning_target`) for the column at `pos`,
    /// in the level in place. None for another level, a stale handle, a client and an
    /// unloaded column.
    pub(super) fn level_lightning_target(
        &mut self,
        level: LevelRef,
        pos: [i32; 3],
    ) -> Option<[i32; 3]> {
        if !self.native_world_data_allowed(level) || self.dim.key() != level.dimension() {
            return None;
        }
        self.lightning_target(pos[0], pos[2])
    }
    /// The lowest block `y` and the height of the level
    /// (`LevelHeightAccessor.getMinY`, `getHeight`). Reads any loaded server level
    /// or the client's current level. None for a stale handle, before client login,
    /// or for a dimension unavailable on this side. Does not load chunks. API 381.
    pub(super) fn level_height(&self, level: LevelRef) -> Option<(i32, i32)> {
        self.native_level_read_world(level)
            .map(|w| (w.shape.min_y, w.shape.height))
    }
    /// `Level.isInWorldBounds`: `pos` within 30,000,000 blocks on x and z and inside the level's
    /// build height. None as for `level_height`. Does not load chunks.
    pub(in crate::game) fn level_in_world_bounds(
        &self,
        level: LevelRef,
        pos: [i32; 3],
    ) -> Option<bool> {
        let (min_y, height) = self.level_height(level)?;
        Some(horizontal_in_bounds(pos) && pos[1] >= min_y && pos[1] < min_y.saturating_add(height))
    }
    /// `Level.isInSpawnableBounds`: 30,000,000 blocks on x and z, 20,000,000 on y. None as for
    /// `level_height`. Does not load chunks.
    pub(in crate::game) fn level_in_spawnable_bounds(
        &self,
        level: LevelRef,
        pos: [i32; 3],
    ) -> Option<bool> {
        self.native_level_read_world(level)?;
        Some(horizontal_in_bounds(pos) && (-20_000_000..20_000_000).contains(&pos[1]))
    }
    /// The ticks the server has run (`Level.getGameTime`), shared by every
    /// level as in vanilla. API 381.
    pub(super) fn level_game_time(&self, level: LevelRef) -> Option<i64> {
        self.native_level_read_world(level)?;
        Some(self.world.game_time)
    }
    /// The time of day in ticks (`Level.getOverworldClockTime`), shared by
    /// every level; it keeps counting past 24000. On a client, the synchronized
    /// Overworld clock, advanced at its server-supplied rate, even when the
    /// displayed dimension has a different default clock. API 381.
    pub(super) fn level_day_time(&self, level: LevelRef) -> Option<i64> {
        self.native_level_read_world(level)?;
        if self.is_logical_server() {
            Some(self.command_clock_time("minecraft:overworld"))
        } else {
            self.remote.as_ref().map(|r| r.overworld_clock_time())
        }
    }
    /// The time of the level's own clock (its dimension type's `default_clock`) in ticks: what the
    /// level's sky, spawning and beds go by, and what `/time` sets there. None for a level without
    /// a default clock, a stale handle and a client.
    pub(in crate::game) fn level_clock_time(&self, level: LevelRef) -> Option<i64> {
        self.native_level_read_world(level)?;
        if !self.is_logical_server() {
            return None;
        }
        let dim = super::Dim::from_id(level.dimension_id());
        self.dimension_type_of(dim).default_clock.as_ref()?;
        Some(self.command_clock_time(&self.level_clock_name(dim)))
    }
}

/// `Level.isInWorldBoundsHorizontal`: x and z inside the 30,000,000-block limit.
fn horizontal_in_bounds(pos: [i32; 3]) -> bool {
    (-30_000_000..30_000_000).contains(&pos[0]) && (-30_000_000..30_000_000).contains(&pos[2])
}

#[cfg(test)]
mod tests {
    
    use super::super::native_entity_refs::tests::with_game;
    
    

    #[test]
    fn biome_search_budget_bounds_columns_and_heights_before_sampling() {
        use mod_api::BiomeSearch;
        let allowed = |radius, horizontal, vertical, height| {
            super::biome_search_within_budget(
                BiomeSearch::new([i32::MIN, i32::MAX, i32::MAX], radius, horizontal, vertical),
                height,
            )
        };
        assert!(allowed(0, 1, i32::MAX, 384));
        assert!(allowed(i32::MAX, i32::MAX, i32::MAX, 384));
        assert!(allowed(127, 1, i32::MAX, 256));
        assert!(!allowed(128, 1, i32::MAX, 256));
        assert!(allowed(15, 1, 4, 256));
        assert!(!allowed(16, 1, 4, 256));
        assert!(!allowed(i32::MAX, 1, 1, i32::MAX));
        for (radius, horizontal, vertical, height) in [
            (-1, 1, 1, 384),
            (0, 0, 1, 384),
            (0, -1, 1, 384),
            (0, 1, 0, 384),
            (0, 1, -1, 384),
            (0, 1, 1, 0),
        ] {
            assert!(!allowed(radius, horizontal, vertical, height));
        }
    }


    /// A stone floor under chunk (0, 0) at `y - 1` and the standing level `y` returned, with
    /// `fluids` placed `dy` blocks above it: each a block id and its `level` property (0 is a
    /// source).
    fn pool(game: &mut super::super::Game<'_>, fluids: &[([i32; 3], &str, &str)]) -> i32 {
        use horizon_client::chunk::Chunk;
        use std::sync::Arc;

        game.world
            .chunks
            .insert((0, 0), Arc::new(Chunk::empty(0, 0)));
        let registry = game.pack.assets.registry;
        let stone = registry.default_state("minecraft:stone").unwrap();
        let y = game.world.bottom_y() + 1;
        for x in 0..16 {
            for z in 0..16 {
                game.world.set(x, y - 1, z, stone).unwrap();
            }
        }
        for &([x, dy, z], name, level) in fluids {
            let mut state = registry
                .state(registry.default_state(name).unwrap())
                .unwrap()
                .clone();
            state.properties.insert("level".into(), level.into());
            game.world
                .set(x, y + dy, z, registry.resolve(&state).unwrap())
                .unwrap();
        }
        y
    }

    /// Vanilla's fluid facts at a position, each against a value worked out by hand: water's 5
    /// and lava's 30 ticks (10 where lava flows fast), an empty fluid's 0, a source 8/9 high
    /// under air and a full block under water, flowing water of level 5 a third high, the
    /// camera's full block under a sturdy ceiling, and what water and lava replace.
    #[test]
    #[ignore = "daily"]
    fn fluid_queries_answer_vanilla_values_at_a_position() {
        use mod_api::{Direction, Host};

        with_game(|game| {
            let level = game.level(game.dim.id()).unwrap();
            let y = pool(
                game,
                &[
                    ([1, 0, 1], "minecraft:water", "0"),
                    ([1, 0, 4], "minecraft:water", "0"),
                    ([1, 1, 4], "minecraft:water", "0"),
                    ([1, 0, 7], "minecraft:water", "5"),
                    ([1, 0, 10], "minecraft:lava", "0"),
                    ([1, 0, 12], "minecraft:lava", "5"),
                ],
            );
            let stone = game.pack.assets.registry.default_state("minecraft:stone");
            game.world.set(1, y + 1, 1, stone.unwrap()).unwrap();
            let (water, flowing_water, lava, flowing_lava, empty) = {
                let host: &dyn Host = game;
                let key = |id| host.fluid_key(id).unwrap();
                (
                    key("minecraft:water"),
                    key("minecraft:flowing_water"),
                    key("minecraft:lava"),
                    key("minecraft:flowing_lava"),
                    key("minecraft:empty"),
                )
            };
            let tank_only = game.fluid_key("horizon:definition_test").unwrap();
            let host: &dyn Host = game;
            let at = |x, y, z| [x, y, z];

            // `Fluid.getTickDelay`: water 5 and lava 30 in the Overworld, a flowing form as its source.
            for (fluid, delay) in [
                (water, 5),
                (flowing_water, 5),
                (lava, 30),
                (flowing_lava, 30),
                (empty, 0),
            ] {
                assert_eq!(
                    level.fluid_tick_delay(host, fluid, at(1, y, 1)),
                    Some(delay)
                );
            }
            assert_eq!(level.fluid_tick_delay(host, tank_only, at(1, y, 1)), None);
            assert_eq!(level.fluid_tick_delay(host, water, at(16, y, 0)), None);
            let height = level.height(host).unwrap();
            assert_eq!(
                level.fluid_tick_delay(host, water, at(1, height.0, 1)),
                Some(5)
            );
            assert_eq!(
                level.fluid_tick_delay(host, water, at(1, height.0 - 1, 1)),
                None
            );

            // The surface: 8/9 under air, a full block under the same fluid, `amount / 9` flowing.
            let ninth = |n: f32| n / 9.0;
            assert_eq!(level.fluid_height(host, at(1, y, 4)), Some(1.0));
            assert_eq!(level.fluid_height(host, at(1, y + 1, 4)), Some(ninth(8.0)));
            assert_eq!(level.fluid_height(host, at(1, y, 7)), Some(ninth(3.0)));
            assert_eq!(level.fluid_height(host, at(1, y, 9)), Some(0.0));
            assert_eq!(level.fluid_height(host, at(16, y, 0)), None);
            // The camera sees a source under a sturdy block as full, and nothing else differently.
            assert_eq!(level.fluid_height_for_camera(host, at(1, y, 1)), Some(1.0));
            assert_eq!(level.fluid_height(host, at(1, y, 1)), Some(ninth(8.0)));
            assert_eq!(
                level.fluid_height_for_camera(host, at(1, y + 1, 4)),
                Some(ninth(8.0))
            );
            assert_eq!(
                level.fluid_height_for_camera(host, at(1, y, 7)),
                Some(ninth(3.0))
            );

            // Water gives way to lava flowing down only, lava to water from 4/9 of a block high.
            let replaced = |fluid, x, z, direction| {
                level.fluid_can_be_replaced_with(host, at(x, y, z), fluid, direction)
            };
            assert_eq!(replaced(lava, 1, 1, Direction::Down), Some(true));
            assert_eq!(replaced(lava, 1, 1, Direction::East), Some(false));
            assert_eq!(replaced(water, 1, 1, Direction::Down), Some(false));
            assert_eq!(replaced(flowing_water, 1, 10, Direction::East), Some(true));
            assert_eq!(replaced(flowing_water, 1, 12, Direction::East), Some(false));
            assert_eq!(replaced(lava, 1, 10, Direction::East), Some(false));
            assert_eq!(replaced(water, 1, 9, Direction::Up), Some(true));
            assert_eq!(replaced(tank_only, 1, 9, Direction::Up), Some(false));
            assert_eq!(
                level.fluid_can_be_replaced_with(host, at(16, y, 0), water, Direction::Down),
                None
            );
        });
    }


    
    use mod_api::{
        self,
    };

    thread_local! {
        /// What each validation was shown: its controller, then the block positions.
        static SEEN: std::cell::RefCell<Vec<(&'static str, Vec<[i32; 3]>)>> =
            const { std::cell::RefCell::new(Vec::new()) };
    }



}

#[cfg(test)]
mod environment_read_tests {
    use crate::game::{Dim, native_entity_refs::tests::with_game};
    use horizon_client::chunk::Chunk;
    use mod_api::{BiomeSearch, LevelRef, WorldEpoch};
    use std::sync::Arc;

    /// The nearest stronghold lies on vanilla's first ring: 3 strongholds at
    /// `4 * 32 + (nextDouble - 0.5) * 32 * 2.5` chunks from the origin, 88 to 168
    /// (`ConcentricRingsStructurePlacement` with distance 32), each then moved
    /// to a biome it may start in within 112 blocks.
    #[test]
    #[ignore = "daily"]
    fn nearest_structure_uses_the_named_generator_without_loading_resident_chunks() {
        use horizon_client::vanillagen::{TerrainResources, VanillaTerrain};
        use mod_api::StructureSearch;

        with_game(|game| {
            let directory = game.options.resources.join("worldgen");
            let terrain = VanillaTerrain::for_dimension(
                TerrainResources {
                    data: Some(&game.pack.data_changes),
                    dir: &directory,
                    registry: game.pack.assets.registry,
                    biomes: world_biomes!(game),
                    item_data: &game.res.core.item_data,
                },
                12345,
                "minecraft:overworld",
            )
            .unwrap();
            game.end.set_locator(Some(Arc::new(terrain)));
            let overworld = game.level("minecraft:overworld").unwrap();
            let before = (game.world.chunks.len(), game.streaming.pending());
            let search = StructureSearch::new([0, 64, 0], 100);
            let found = overworld
                .find_nearest_structure(game, "minecraft:stronghold", search)
                .expect("every Overworld has strongholds");
            assert_eq!(found.structure, "minecraft:stronghold");
            let [x, y, z] = found.position;
            assert_eq!(y, 0, "the start chunk's corner at y 0");
            assert_eq!((x.rem_euclid(16), z.rem_euclid(16)), (0, 0));
            // `findBiomeHorizontal` then moves each ring position up to 112 blocks.
            let chunks = f64::from(x.div_euclid(16)).hypot(f64::from(z.div_euclid(16)));
            assert!((81.0..=175.0).contains(&chunks), "{chunks} chunks out");
            assert_eq!(
                overworld.find_nearest_structure(game, "stronghold", search),
                Some(found.clone()),
                "an id without a namespace is minecraft's"
            );
            assert_eq!(
                overworld.find_nearest_structure(game, "#minecraft:eye_of_ender_located", search),
                Some(found.clone()),
                "a tag searches its members"
            );
            assert_eq!(
                overworld.find_nearest_structure(
                    game,
                    "minecraft:stronghold",
                    StructureSearch::new([x, 64, z], 0)
                ),
                Some(found.clone()),
                "from the start itself"
            );
            for structure in ["minecraft:fortress", "minecraft:no_such_structure"] {
                assert_eq!(
                    overworld.find_nearest_structure(game, structure, search),
                    None,
                    "{structure} does not generate here"
                );
            }
            for parameters in [
                StructureSearch::new([0, 64, 0], -1),
                StructureSearch::new([0, 64, 0], StructureSearch::MAX_RADIUS + 1),
                StructureSearch::new([0, 64, 0], i32::MAX),
                StructureSearch::new([i32::MAX, 64, 0], 100),
                StructureSearch::new([0, 64, i32::MIN], 100),
                StructureSearch::new([30_000_000, 64, 0], 0),
            ] {
                assert_eq!(
                    overworld.find_nearest_structure(game, "minecraft:stronghold", parameters),
                    None,
                    "{parameters:?} is refused"
                );
            }
            assert!(
                overworld
                    .find_nearest_structure(
                        game,
                        "minecraft:stronghold",
                        StructureSearch::new([29_999_999, i32::MIN, -30_000_000], 0)
                    )
                    .is_some(),
                "the world's edge and any height are searched"
            );
            assert_eq!(before, (game.world.chunks.len(), game.streaming.pending()));
            let stale = LevelRef::new(
                WorldEpoch::new(overworld.epoch().get() + 1),
                overworld.dimension(),
            );
            assert_eq!(
                stale.find_nearest_structure(game, "minecraft:stronghold", search),
                None
            );
        });
    }

    /// API results over original fixture worlds, compared with independently recorded vanilla calls.
    #[test]
    #[ignore = "daily"]
    fn level_environment_reads_match_vanilla_vectors() {
        use horizon_client::vanillagen::{TerrainResources, VanillaTerrain};
        use serde_json::{Value, json};
        use std::collections::HashMap;

        let fixture = |name: &str, variable: &str| {
            let path = std::env::var_os(variable)
                .map(std::path::PathBuf::from)
                .unwrap_or_else(|| {
                    std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                        .join("../../tests/fixtures")
                        .join(name)
                });
            std::fs::read_to_string(&path)
                .unwrap_or_else(|error| panic!("{}: {error}", path.display()))
                .lines()
                .filter(|line| !line.trim().is_empty())
                .map(|line| serde_json::from_str::<Value>(line).unwrap())
                .collect::<Vec<_>>()
        };
        let inputs = fixture("level_environment_reads.jsonl", "HORIZON_LEVEL_READ_CASES");
        let expected = fixture(
            "level_environment_reads_expected.jsonl",
            "HORIZON_LEVEL_READ_EXPECTED",
        );
        assert!(inputs.len() >= 476);
        assert_eq!(inputs.len(), expected.len());
        let position =
            |value: &Value| std::array::from_fn::<_, 3, _>(|i| value[i].as_i64().unwrap() as i32);
        with_game(|game| {
            let mut generators = HashMap::new();
            for (input, expected) in inputs.iter().zip(&expected) {
                assert_eq!(input["name"], expected["name"]);
                let dimension = input["dimension"].as_str().unwrap_or("minecraft:overworld");
                let dim = Dim::from_id(dimension);
                if game.dim != dim {
                    game.enter_level(dim).unwrap();
                }
                let kind = input["kind"].as_str().unwrap();
                match kind {
                    "biome" => {
                        game.world.chunks.clear();
                        let ids = ["minecraft:plains", "minecraft:desert", "minecraft:forest"]
                            .map(|name| world_biomes!(game).id(name));
                        for column in input["loaded"].as_array().unwrap() {
                            let (cx, cz) = (
                                column[0].as_i64().unwrap() as i32,
                                column[1].as_i64().unwrap() as i32,
                            );
                            let mut chunk = Chunk::empty(cx, cz);
                            for y in 0..chunk.sections.len() as i32 * 4 {
                                for x in 0..4 {
                                    for z in 0..4 {
                                        let qy = (chunk.min_y() >> 2) + y;
                                        let index =
                                            ((cx * 4 + x) * 31 + qy * 7 + (cz * 4 + z) * 17)
                                                .rem_euclid(3);
                                        chunk.set_biome_cell(x, y, z, ids[index as usize]);
                                    }
                                }
                            }
                            game.world.chunks.insert((cx, cz), Arc::new(chunk));
                        }
                        game.streaming.biome_zoom = horizon_core::biome::BiomeZoom::new(
                            input["zoom_seed"].as_i64().unwrap(),
                        );
                    }
                    "floor" => {
                        game.world.chunks.clear();
                        game.world
                            .chunks
                            .insert((0, 0), Arc::new(Chunk::empty(0, 0)));
                        for (field, y) in [("here", 100), ("below", 99)] {
                            let state = game
                                .pack
                                .assets
                                .registry
                                .default_state(input[field].as_str().unwrap())
                                .unwrap();
                            game.world.set(8, y, 8, state).unwrap();
                        }
                    }
                    "sky" => {
                        game.world.day_time = input["time"].as_i64().unwrap();
                        let rain = input["rain"].as_f64().unwrap() as f32;
                        let thunder = input["thunder"].as_f64().unwrap() as f32;
                        game.world.weather.rain_level = (rain, rain);
                        game.world.weather.thunder_level = (thunder, thunder);
                    }
                    "search" => {
                        let seed = input["seed"].as_i64().unwrap();
                        let key = (dimension.to_owned(), seed);
                        let generator = generators.entry(key).or_insert_with(|| {
                            let directory = game.options.resources.join("worldgen");
                            let terrain = VanillaTerrain::for_dimension(
                                TerrainResources {
                                    data: Some(&game.pack.data_changes),
                                    dir: &directory,
                                    registry: game.pack.assets.registry,
                                    biomes: world_biomes!(game),
                                    item_data: &game.res.core.item_data,
                                },
                                seed,
                                dimension,
                            )
                            .unwrap();
                            Arc::new(terrain)
                        });
                        game.end.set_locator(Some(generator.clone()));
                    }
                    "logical_height" => {}
                    other => panic!("unknown fixture {other}"),
                }
                let level = game.level(dimension).unwrap();
                let before = (game.world.chunks.len(), game.streaming.pending());
                let value = match kind {
                    "biome" => json!(level.biome_at(game, position(&input["position"]))),
                    "floor" => json!(level.block_floor_height(game, [8, 100, 8]).map(|height| {
                        if height == f64::NEG_INFINITY {
                            json!("-Infinity")
                        } else {
                            json!(height)
                        }
                    })),
                    "sky" => json!(level.get_sky_darken(game)),
                    "logical_height" => json!(level.logical_height(game)),
                    "search" => {
                        let parameters = BiomeSearch::new(
                            position(&input["position"]),
                            input["radius"].as_i64().unwrap() as i32,
                            input["horizontal"].as_i64().unwrap() as i32,
                            input["vertical"].as_i64().unwrap() as i32,
                        );
                        json!(
                            level
                                .find_closest_biome(
                                    game,
                                    input["selector"].as_str().unwrap(),
                                    parameters
                                )
                                .map(
                                    |found| json!({"biome":found.biome,"position":found.position})
                                )
                        )
                    }
                    _ => unreachable!(),
                };
                assert_eq!(
                    json!({"name":input["name"],"value":value}),
                    *expected,
                    "{}",
                    input["name"]
                );
                assert_eq!(
                    before,
                    (game.world.chunks.len(), game.streaming.pending()),
                    "read queued or loaded a chunk: {}",
                    input["name"]
                );
            }
        });
    }

    #[test]
    fn chunk_sections_with_block_skips_empty_sections_and_returns_none_when_unloaded() {
        if std::env::var_os("HORIZON_TEST_RESOURCES").is_none() {
            return;
        }
        let mut game = crate::game::native_machines::tests::server_game();
        game.world
            .chunks
            .insert((0, 0), Arc::new(Chunk::empty(0, 0)));
        let ore = game
            .pack
            .assets
            .registry
            .default_state("minecraft:diamond_ore")
            .unwrap();
        game.world.set(1, -48, 1, ore).unwrap();
        game.world.set(2, 20, 2, ore).unwrap();

        let level = <dyn mod_api::Host>::level(&game, "minecraft:overworld").unwrap();
        let loaded = level.chunk_ref(&game, [0, 0]).unwrap();
        let unloaded = level.chunk_ref(&game, [5, 5]).unwrap();
        let ore_key = mod_api::__private::block_key("minecraft:diamond_ore").unwrap();
        let gold_key = mod_api::__private::block_key("minecraft:gold_ore").unwrap();

        assert_eq!(loaded.sections_with_block(&game, ore_key), Some(vec![-3, 1]));
        assert_eq!(loaded.sections_with_block(&game, gold_key), Some(Vec::new()));
        assert_eq!(unloaded.sections_with_block(&game, ore_key), None);
    }
}
