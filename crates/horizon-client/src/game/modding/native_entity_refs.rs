//! Entity and level handles for native server mods (docs/modding/src/how-to/native-mods.md,
//! "Entity and level handles", #7387): `entity(id)` turns an event's
//! entity id into an `EntityRef`, and each `native_entity_*` helper reads the
//! entity a handle names. They read where the world is simulated: on a client,
//! with no world open, or for a handle of an earlier open, they return `None`,
//! except the reads marked side `both` (`entity`, `level`, `entity_position`,
//! `entity_rotation`, `entity_velocity`), which on a client answer from its own
//! copy: the local player and the entities the server told it of, in the level
//! it shows. The entities are those of the level in place (the one a hook runs
//! in) and the server's players, whatever their level.
#[path = "native_entity_refs/dragon_parts_table.rs"]
pub(in crate::game) mod dragon_parts_table;
#[path = "native_entity_refs/dragon_query.rs"]
mod dragon_query;
#[path = "native_entity_refs/save_lending.rs"]
mod save_lending;
use super::{
    Game,
    commands::Target,
    entity::{Entity as _, entity_lists_of, for_each_entity},
    transactions::After,
};
use horizon_core::geometry::{Aabb, Vec3};
use horizon_items::items::ItemStack;
use horizon_world::registry::BlockStateId;
use mod_api::{
    BlockFace, BlockShapeKind, BlockUpdateFlags, ClipBlock, ClipFluid, ClipHit, DimensionKey,
    EntityRayHit, EntityRef, LevelRef, NeighbourUpdate,
};

/// The engine's direction of a mod API block face.
pub(super) fn block_face_direction(face: BlockFace) -> horizon_core::geometry::Direction {
    use horizon_core::geometry::Direction;
    match face {
        BlockFace::Down => Direction::Down,
        BlockFace::Up => Direction::Up,
        BlockFace::North => Direction::North,
        BlockFace::South => Direction::South,
        BlockFace::West => Direction::West,
        BlockFace::East => Direction::East,
        _ => unreachable!("BlockFace: unhandled variant"),
    }
}

/// `ProjectileUtil.getEntityHitResult`'s test on each candidate: its box grown by `margin`
/// and clipped against the segment. Every hit, nearest first; a segment that starts inside a
/// box does not hit it (`AABB.clip`).
fn entity_ray_hits(
    from: [f64; 3],
    to: [f64; 3],
    margin: f64,
    candidates: impl IntoIterator<Item = (EntityRef, [[f64; 3]; 2])>,
) -> Vec<EntityRayHit> {
    let start = Vec3::new(from[0], from[1], from[2]);
    let end = Vec3::new(to[0], to[1], to[2]);
    let mut hits: Vec<EntityRayHit> = candidates
        .into_iter()
        .filter_map(|(entity, [lo, hi])| {
            let grown = Aabb::new(
                Vec3::new(lo[0], lo[1], lo[2]),
                Vec3::new(hi[0], hi[1], hi[2]),
            )
            .inflate(Vec3::new(margin, margin, margin));
            let at = grown.clip(start, end)?;
            let location = [at.x, at.y, at.z];
            let distance = (0..3)
                .map(|i| (location[i] - from[i]).powi(2))
                .sum::<f64>()
                .sqrt();
            Some(EntityRayHit {
                entity,
                location,
                distance,
            })
        })
        .collect();
    hits.sort_by(|a, b| a.distance.total_cmp(&b.distance));
    hits
}

impl Game<'_> {
    /// An entity tracked by the remote client but absent from local entity lists.
    pub(super) fn native_client_tracked(&self, entity: EntityRef) -> Option<(&str, [f64; 3])> {
        let remote = self.remote.as_ref()?;
        if !remote.logged_in || self.native_lifecycle.epoch() != Some(entity.epoch()) {
            return None;
        }
        remote.tracked_entity(i32::try_from(entity.id()).ok()?)
    }

    /// The tracked display's position at the current interpolation tick.
    fn native_client_display_position(&self, entity: EntityRef) -> Option<[f64; 3]> {
        let id = i32::try_from(entity.id()).ok()?;
        let display = self.text_displays.get(&id)?;
        self.native_client_tracked(entity)?;
        Some(display.position().to_array())
    }

    /// The live client box of a tracked display, which is held outside the entity lists.
    pub(super) fn native_client_display_bounds(&self, entity: EntityRef) -> Option<Aabb> {
        let [x, y, z] = self.native_client_display_position(entity)?;
        let position = Vec3::new(x, y, z);
        // The dimensions of all three display types are zero. Width and height
        // metadata enlarge only the renderer's culling box.
        Some(Aabb::new(position, position))
    }

    /// What a handle names now, or None for a stale or foreign one.
    pub(super) fn native_entity_target(&self, entity: EntityRef) -> Option<Target> {
        if self.block_entity_tick_items.is_some() {
            return self.scoped_native_entity_target(entity);
        }
        self.unscoped_native_entity_target(entity)
    }
    /// What a handle names on a client: the local player, or an entity the
    /// server told this client of (`ClientLevel.getEntity`, whose entities are
    /// the ones the server tracks to it). None for a stale handle, with no
    /// login, or for an entity the client doesn't have.
    pub(super) fn native_client_entity_target(&self, entity: EntityRef) -> Option<Target> {
        let remote = self.remote.as_ref().filter(|r| r.logged_in)?;
        (self.native_lifecycle.epoch() == Some(entity.epoch())).then_some(())?;
        let id = i32::try_from(entity.id()).ok()?;
        if id == remote.entity_id {
            return self.player.as_ref().map(|_| Target::Player);
        }
        // The server tracks the dragon alone; its parts are the client's own copies of it.
        if let Some(part) = self.level_dragon_part(entity.id()) {
            return Some(part);
        }
        remote.tracked(id)?;
        match self.level_entity(id)? {
            Target::Mob(mob) if !self.mobs.iter().any(|m| m.id == mob && !m.removed) => None,
            target => Some(target),
        }
    }
    /// What a handle names for a read that works on both sides: the server's
    /// entity (`native_entity_target`) or, on a client, its own copy of it.
    pub(super) fn native_entity_read_target(&self, entity: EntityRef) -> Option<Target> {
        if self.is_logical_server() {
            self.native_entity_target(entity)
        } else {
            self.native_client_entity_target(entity)
        }
    }
    /// The entity `id` (the id events carry) as a handle for the `entity_*`
    /// methods: None with no world open, or for no such entity in the level
    /// in place or among the server's players. On a client (API
    /// @API:client_entity_refs@), any entity the server shows this window,
    /// this window's own player included. API 373.
    pub(super) fn entity(&self, id: u32) -> Option<EntityRef> {
        let entity = EntityRef::new(self.native_lifecycle.epoch()?, id);
        (self.native_entity_read_target(entity).is_some()
            || self.native_client_tracked(entity).is_some())
        .then_some(entity)
    }
    pub(super) fn entity_by_uuid(&self, uuid: mod_api::EntityUuid) -> Option<EntityRef> {
        if !self.is_logical_server() {
            return None;
        }
        let epoch = self.native_lifecycle.epoch()?;
        let dimension = self.dim.key();
        let uuid = horizon_client::lan::playerdata::uuid_ints(uuid.0);
        let mut after = None;
        loop {
            let id = self
                .resident_entities
                .table
                .borrow_mut()
                .level_uuid_candidate(dimension, uuid, after)?;
            let entity = EntityRef::new(epoch, id.get());
            if self
                .native_entity_target(entity)
                .is_some_and(|target| self.resident_source_target_visible(dimension, target))
            {
                return Some(entity);
            }
            // A queued departure can overlap a replacement with the same UUID.
            after = Some(id);
        }
    }
    /// Whether the entity is made of parts that are entities of their own
    /// (`Entity.isMultipartEntity`): the dragon, not one of its parts.
    pub(super) fn entity_is_multipart(&self, entity: EntityRef) -> Option<bool> {
        Some(matches!(
            self.native_entity_read_target(entity)?,
            Target::Dragon(_)
        ))
    }
    /// The entities a multipart entity is made of (`Entity.getParts`), in
    /// `getSubEntities` order, each resolved as any handle is (`entity`): the dragon's
    /// parts have the eight ids after its own. Empty for any other entity.
    pub(super) fn entity_parts(&self, entity: EntityRef) -> Option<Vec<EntityRef>> {
        let Target::Dragon(id) = self.native_entity_read_target(entity)? else {
            return Some(Vec::new());
        };
        (1..=8)
            .map(|offset| self.entity(id.checked_add(offset)?))
            .collect()
    }
    /// The level `dimension` (`minecraft:the_nether`) as a handle: on a client,
    /// the level it shows, whatever the server calls it, or one the server opened
    /// for viewing (`client_level_key`). None with no world open, or for a
    /// dimension the server hasn't loaded. API 373.
    pub(super) fn level(&self, dimension: &str) -> Option<LevelRef> {
        let epoch = self.native_lifecycle.epoch()?;
        if !self.is_logical_server() {
            return Some(LevelRef::new(epoch, self.client_level_key(dimension)?));
        }
        let dim = std::iter::once(self.dim)
            .chain(self.levels.parked_dims())
            .find(|d| d.id() == dimension)?;
        Some(self.level_ref(epoch, dim.key()))
    }
    /// The client level in place as a handle: the level this window shows and
    /// ticks. None before login, while reconfiguring, or with no world open.
    pub(super) fn native_client_level(&self) -> Option<LevelRef> {
        let epoch = self.native_lifecycle.epoch()?;
        let remote = self.remote.as_ref().filter(|r| r.has_level())?;
        Some(LevelRef::new(epoch, remote.level_key))
    }
    /// The name of a dimension's key.
    pub(in crate::game) fn dimension_key_id(&self, key: DimensionKey) -> Option<String> {
        mod_api::__private::dimension_id(key).map(str::to_owned)
    }
    /// The key of the level in place: on a client the level it shows, which
    /// `Dim` may have no name for.
    pub(super) fn native_level_key(&self) -> DimensionKey {
        self.remote
            .as_ref()
            .map_or_else(|| self.dim.key(), |r| r.level_key)
    }
    /// Loaded server levels, in vanilla dimension order. Empty without a server world.
    pub(super) fn native_list_levels(&self) -> Vec<LevelRef> {
        if !self.is_logical_server() || self.native_lifecycle.epoch().is_none() {
            return Vec::new();
        }
        self.loaded_dims()
            .into_iter()
            .filter_map(|dim| self.level(dim.id()))
            .collect()
    }
    /// All lookup members of the active server level, without spatial filtering.
    /// Parts are not lookup members. Refuses remote, stale and parked levels.
    pub(super) fn level_all_entities(&self, level: LevelRef) -> Option<Vec<EntityRef>> {
        if self.block_entity_tick_items.is_some() {
            return self.scoped_level_all_entities(level);
        }
        self.unscoped_level_all_entities(level)
    }
    /// Entities whose bounding boxes intersect this box (`Level.getEntities`).
    /// Face-only contact does not intersect; spectator players are excluded.
    /// Returns None for a stale handle or a parked level: its entity handles
    /// cannot resolve until the level is in place, and for a bound that is not
    /// finite (NaN or infinite). A minimum above its maximum is the same box
    /// with the two swapped, as vanilla's `AABB`. On a client, see
    /// `client_entities_in`. The walk
    /// is in entity-list order followed by players; each overlap requires a
    /// handle lookup, so cost grows with the box's contents. Tridents cannot
    /// yet resolve; frames, paintings and other special entities
    /// are not on the entity-list walk. The dragon follows ordinary entities;
    /// its eight intersecting parts follow players (`Level.getEntities`).
    /// During `hears_projectile_impacts`, the projectile list is taken out of
    /// the game and is not visible; it is restored for `projectile_impact`.
    pub(super) fn level_entities_in(
        &self,
        level: LevelRef,
        min: [f64; 3],
        max: [f64; 3],
    ) -> Option<Vec<EntityRef>> {
        if !self.level_handle_current(level) || !min.iter().chain(&max).all(|v| v.is_finite()) {
            return None;
        }
        let bounds = Aabb::new(
            Vec3::new(min[0], min[1], min[2]),
            Vec3::new(max[0], max[1], max[2]),
        );
        if !self.is_logical_server() {
            return self.client_entities_in(level, bounds);
        }
        if level.dimension() != self.dim.key() {
            return None;
        }
        let mut ids = self.listed_entities_in(bounds);
        ids.extend(self.others.iter().filter_map(|entity| {
            (entity.id != 0 && bounds.intersects(entity.display_bounds()?)).then_some(entity.id)
        }));
        self.append_dragon_query_ids(bounds, false, &mut ids);
        ids.extend(
            self.fishing_hooks_here()
                .filter(|(hook, _)| bounds.intersects(hook.bounds()))
                .map(|(hook, _)| hook.id()),
        );
        for guest in self.lan.iter().flat_map(|h| &h.hub.guests) {
            if !guest.participates_in_player_simulation()
                || !guest.placed
                || guest.dimension != level.dimension_id()
            {
                continue;
            }
            let body = if self.lan_acting == Some(guest.conn)
                && let Some(player) = &self.player
            {
                if self.mode_id() == 3 {
                    continue;
                }
                player.bounds()
            } else {
                if guest.game_mode == 3 {
                    continue;
                }
                guest.bounds()
            };
            if bounds.intersects(body)
                && let Ok(id) = u32::try_from(guest.entity_id)
            {
                ids.push(id);
            }
        }
        self.append_dragon_query_ids(bounds, true, &mut ids);
        Some(
            ids.into_iter()
                .map(|id| EntityRef::new(level.epoch(), id))
                .filter(|handle| self.native_entity_target(*handle).is_some())
                .collect(),
        )
    }
    /// The entity lists' entities whose boxes meet `bounds`, in list order.
    fn listed_entities_in(&self, bounds: Aabb) -> Vec<u32> {
        let mut ids = Vec::new();
        for_each_entity!(entity_lists_of!(self), entity => {
            // The join flush assigns zero IDs later; a handle could alias another entity.
            if entity.id() != 0 && !entity.is_removed() && bounds.intersects(entity.bounds()) {
                ids.push(entity.id());
            }
        });
        ids
    }
    /// `ClientLevel.getEntities` for `level_entities_in`: the entities the server
    /// tracks to this client in entity-list order, other players among them (a
    /// tracked player has a client copy, so its handle resolves), displays by id,
    /// the dragon and then the window's own player unless it spectates, then the
    /// dragon's parts.
    /// None before login or for a level the client does not show.
    fn client_entities_in(&self, level: LevelRef, bounds: Aabb) -> Option<Vec<EntityRef>> {
        let remote = self.remote.as_ref().filter(|r| r.logged_in)?;
        if level.dimension() != self.native_level_key() {
            return None;
        }
        let mut ids = self.listed_entities_in(bounds);
        let first_display = ids.len();
        ids.extend(self.text_displays.keys().filter_map(|&id| {
            if id <= 0 {
                return None;
            }
            let id = id as u32;
            let handle = EntityRef::new(level.epoch(), id);
            bounds
                .intersects(self.native_client_display_bounds(handle)?)
                .then_some(id)
        }));
        ids[first_display..].sort_unstable();
        self.append_dragon_query_ids(bounds, false, &mut ids);
        if self.mode_id() != 3
            && let Some(player) = &self.player
            && bounds.intersects(player.bounds())
            && let Ok(id) = u32::try_from(remote.entity_id)
        {
            ids.push(id);
        }
        self.append_dragon_query_ids(bounds, true, &mut ids);
        Some(
            ids.into_iter()
                .map(|id| EntityRef::new(level.epoch(), id))
                .filter(|handle| {
                    self.native_entity_read_target(*handle).is_some()
                        || self.native_client_display_position(*handle).is_some()
                })
                .collect(),
        )
    }
    /// Every entity the segment `from`..`to` passes through, nearest first, each box grown by
    /// `margin` (`ProjectileUtil.getEntityHitResult`'s test, without its filter: the caller
    /// takes the first hit it accepts). `exclude` is skipped. None for a bad margin or point,
    /// and where `level_entities_in` is None.
    pub(super) fn level_ray_trace_entities(
        &self,
        level: LevelRef,
        from: [f64; 3],
        to: [f64; 3],
        margin: f64,
        exclude: Option<EntityRef>,
    ) -> Option<Vec<EntityRayHit>> {
        if !(margin.is_finite() && margin >= 0.0 && from.iter().chain(&to).all(|v| v.is_finite())) {
            return None;
        }
        // Every box the grown test can hit meets the segment's own box grown the same way.
        let min = std::array::from_fn(|i| from[i].min(to[i]) - margin);
        let max = std::array::from_fn(|i| from[i].max(to[i]) + margin);
        let candidates = self.level_entities_in(level, min, max)?;
        Some(entity_ray_hits(
            from,
            to,
            margin,
            candidates
                .into_iter()
                .filter(|entity| Some(*entity) != exclude)
                .filter_map(|entity| Some((entity, self.entity_bounding_box(entity)?))),
        ))
    }
    /// What the block at `pos` would drop (`Block.getDrops`) with `tool` and `entity` as the
    /// breaker, without breaking it: the level's `block_drops_of`, which draws from the random
    /// as vanilla's roll does. None for a refused write, a stale or parked handle, a client, an
    /// unloaded or out-of-height position, and an `entity` that names nothing.
    pub(super) fn level_block_drops(
        &mut self,
        level: LevelRef,
        pos: [i32; 3],
        tool: Option<&ItemStack>,
        entity: Option<EntityRef>,
    ) -> Option<Vec<ItemStack>> {
        if self.entity_ids_exhausted() {
            return None;
        }
        if !self.native_level_write_allowed(level, pos) || self.dim.key() != level.dimension() {
            return None;
        }
        if let Some(entity) = entity {
            self.native_entity_target(entity)?;
        }
        let state = self.world.block(pos[0], pos[1], pos[2]);
        let at = horizon_core::position::BlockPos::new(pos[0], pos[1], pos[2]);
        Some(self.with_level(|_, level, _| level.block_drops_of(at, state, tool, entity)))
    }
    /// One roll of the world's loot table `table` (`LootTable.getRandomItems`) with `origin` as
    /// ORIGIN, `tool` as TOOL and `entity` as THIS_ENTITY when given: the context
    /// `/loot … fish <table> <pos> <tool>` gives. It draws from the table's random sequence,
    /// else the level random, and the stacks come split to their stack sizes. None for a
    /// missing table, a stale handle or one of a parked level, a client, and an `entity` that
    /// names nothing.
    pub(super) fn level_roll_loot(
        &mut self,
        level: LevelRef,
        table: &str,
        origin: [f64; 3],
        tool: Option<&ItemStack>,
        entity: Option<EntityRef>,
    ) -> Option<Vec<ItemStack>> {
        if !self.is_logical_server()
            || !self.level_handle_current(level)
            || self.dim.key() != level.dimension()
            || !world_items!(self).has_loot_table(table)
        {
            return None;
        }
        if let Some(entity) = entity {
            self.native_entity_target(entity)?;
        }
        let place = self.loot_place_at(origin, None);
        horizon_world::loot::with_native_loot_place(place, || {
            let this_entity = entity.is_some();
            match world_items!(self).loot_sequence(table) {
                Some(sequence) => {
                    let random = self.rand_sequences.get(&sequence, self.level.seed);
                    world_items!(self).roll_loot_table(table, tool, this_entity, random)
                }
                None => world_items!(self).roll_loot_table(
                    table,
                    tool,
                    this_entity,
                    &mut self.world.random,
                ),
            }
        })
    }
    /// Set a block through Level.setBlock. Typed errors distinguish stale/unavailable
    /// levels; Ok(false) preserves vanilla's position/no-change refusal.
    pub(super) fn level_set_block(
        &mut self,
        level: LevelRef,
        pos: [i32; 3],
        state: BlockStateId,
        flags: BlockUpdateFlags,
    ) -> Result<bool, mod_api::LevelWriteError> {
        if !self.native_level_write_position(level, pos)? {
            return Ok(false);
        }
        use horizon_client::block_entity_types::{WATER_CAULDRON, type_for};
        if !self.transactions.is_empty() && type_for(WATER_CAULDRON).is_some() {
            let old = self.world.block(pos[0], pos[1], pos[2]);
            let facts = self.res.facts();
            let was = facts.get(old).name.as_ref();
            let now = facts.get(state).name.as_ref();
            if was == WATER_CAULDRON
                || (was == "minecraft:cauldron" && now == WATER_CAULDRON)
            {
                if self.world_debug {
                    return Ok(false);
                }
                return Ok(old != state
                    && self.journal_set_block_with_flags(pos, state, flags.bits()));
            }
        }
        Ok(self.native_set_block(level.dimension_id(), pos, state, flags.bits()))
    }
    /// Remove a block in place (`Level.removeBlock`), preserving its fluid.
    pub(super) fn level_remove_block(
        &mut self,
        level: LevelRef,
        pos: [i32; 3],
        moved: bool,
    ) -> bool {
        if !self.native_level_write_allowed(level, pos) || self.dim.key() != level.dimension() {
            return false;
        }
        let changed =
            self.with_level(|_, level, ticks| level.remove_block_write(ticks, pos, moved));
        let _ = self.process_level_events();
        changed
    }
    /// Tell the neighbours of `pos` that a block changed there, as vanilla's own writes do:
    /// `Neighbours` (`Level.updateNeighborsAt`: a lever's or a button's own block, and the one
    /// it is attached to, when the signal it gives changes), `NeighboursExcept(direction)`
    /// (`updateNeighborsAtExceptFromFacing`: a diode's front) or `OutputSignal`
    /// (`updateNeighbourForOutputSignal`: the comparators beside it, when its comparator output
    /// changes without its state changing). `source` is the state whose block vanilla passes as
    /// the one that changed. False, with nothing done, off the level in place, for a position
    /// that isn't loaded, or for a `source` that is no block state.
    pub(super) fn level_update_neighbors(
        &mut self,
        level: LevelRef,
        pos: [i32; 3],
        source: BlockStateId,
        update: NeighbourUpdate,
    ) -> Result<bool, mod_api::LevelWriteError> {
        if !self.native_level_write_position(level, pos)? {
            return Ok(false);
        }
        let at = horizon_core::position::BlockPos::new(pos[0], pos[1], pos[2]);
        self.with_level(|b, level, ticks| {
            b.neighbour_update(level, ticks, at, b.block(source), update)
        });
        let _ = self.process_level_events();
        Ok(true)
    }
    /// Tell the block at `pos` that `source`'s block beside it changed (`Level.neighborChanged`),
    /// as a diode tells the block in front of it before updating that block's neighbours. False,
    /// with nothing done, as for `update_neighbors`: off the level in place, for a position that
    /// isn't loaded, or for a `source` that is no block state.
    pub(super) fn level_neighbor_changed(
        &mut self,
        level: LevelRef,
        pos: [i32; 3],
        source: BlockStateId,
    ) -> Result<bool, mod_api::LevelWriteError> {
        if !self.native_level_write_position(level, pos)? {
            return Ok(false);
        }
        let at = horizon_core::position::BlockPos::new(pos[0], pos[1], pos[2]);
        self.with_level(|b, level, ticks| b.neighbor_changed_at(level, ticks, at, b.block(source)));
        let _ = self.process_level_events();
        Ok(true)
    }
    /// Destroy a block in the level in place (`Level.destroyBlock`), optionally dropping
    /// resources with `tool` (None is an empty hand). With `collect`, return the dropped
    /// stacks without spawning their item entities; otherwise return an empty list after
    /// spawning them. The one level drop path runs loot, block-drop hooks and experience
    /// once, in vanilla's random order. `drop` false suppresses resources entirely.
    /// None means nothing broke: air, a refused write, a stale handle, a client, an
    /// unloaded/out-of-height position, or a parked level.
    pub(super) fn level_destroy_block(
        &mut self,
        level: LevelRef,
        pos: [i32; 3],
        drop: bool,
        tool: Option<&ItemStack>,
        collect: bool,
    ) -> Option<Vec<ItemStack>> {
        if !self.native_level_write_allowed(level, pos) || self.dim.key() != level.dimension() {
            return None;
        }
        let at = horizon_core::position::BlockPos::new(pos[0], pos[1], pos[2]);
        let (changed, drops) = self.with_level(|b, level, ticks| {
            level.drop_tool = Some(((pos[0], pos[1], pos[2]), tool.cloned()));
            level.drop_into = collect.then(Vec::new);
            let changed = b.destroy_block(level, ticks, at, drop);
            (changed, level.drop_into.take().unwrap_or_default())
        });
        let _ = self.process_level_events();
        changed.then_some(drops)
    }

    /// Send `ServerLevel.destroyBlockProgress` in this level: stages 0..9 show a crack,
    /// any other stage removes it. A machine uses a stable negative breaker id.
    pub(super) fn level_set_break_progress(
        &mut self,
        level: LevelRef,
        breaker: i32,
        pos: [i32; 3],
        progress: i32,
    ) -> bool {
        if !self.native_level_write_allowed(level, pos) || self.dim.key() != level.dimension() {
            return false;
        }
        self.after_commit(After::BreakProgress(breaker, pos, progress));
        true
    }
    /// `Level.sendBlockUpdated`: queue the block at `pos` to be sent to the clients again.
    pub(super) fn level_send_block_updated(&mut self, level: LevelRef, pos: [i32; 3]) -> bool {
        if !self.native_level_write_allowed(level, pos) || self.dim.key() != level.dimension() {
            return false;
        }
        self.notify_block_clients((pos[0], pos[1], pos[2]));
        true
    }
    /// `LevelRenderer.destroyBlockProgress` for this client's own view only.
    pub(super) fn level_set_client_break_progress(
        &mut self,
        level: LevelRef,
        breaker: i32,
        pos: [i32; 3],
        progress: i32,
    ) -> bool {
        if self.is_logical_server() || self.native_level_read_world(level).is_none() {
            return false;
        }
        self.destroy_block_progress(breaker, pos, progress);
        true
    }
    /// `ItemStack.getDestroySpeed` of `tool` on the block at `pos`.
    pub(super) fn level_block_break_speed(
        &self,
        level: LevelRef,
        pos: [i32; 3],
        tool: Option<&ItemStack>,
    ) -> Option<f32> {
        let world = self.native_level_read_world(level)?;
        if !world.loaded(pos[0], pos[2]) || !world.shape.contains_y(pos[1]) {
            return None;
        }
        let state = world.block(pos[0], pos[1], pos[2]);
        let name = &self.res.facts().get(state).name;
        Some(self.items().mining_speed(tool, name))
    }
    /// Place the configured feature `feature` at `pos` as `/place feature` does (Paper's
    /// `World#generateTree`). Refusals are checked in order and named by [`FeatureRefusal`]; an
    /// unloaded, out-of-world or locked position places nothing and is `Ok(false)`.
    pub(super) fn level_generate_tree(
        &mut self,
        level: LevelRef,
        pos: [i32; 3],
        feature: &str,
    ) -> Result<bool, mod_api::FeatureRefusal> {
        use mod_api::FeatureRefusal;
        if !self.is_logical_server() {
            return Err(FeatureRefusal::Client);
        }
        if !self.level_handle_current(level) {
            return Err(FeatureRefusal::Stale);
        }
        if self.dim.key() != level.dimension() {
            return Err(FeatureRefusal::NotInPlace);
        }
        if !self.native_level_write_allowed(level, pos) {
            return Ok(false);
        }
        let at = horizon_core::position::BlockPos::new(pos[0], pos[1], pos[2]);
        let placed = self
            .with_level(|b, level, ticks| b.place_feature(level, ticks, feature, at))
            .ok_or(FeatureRefusal::UnknownFeature)?;
        let _ = self.process_level_events();
        Ok(placed)
    }
    /// Apply bone meal to the block at `pos` as a dispenser does (`BoneMealItem.growCrop`, then
    /// `growWaterPlant`): the mods' `bonemeal` hook first, level event 1505 when something grew.
    /// False for a refused write, a stale or parked handle, a client, and a block that did not
    /// grow.
    pub(super) fn level_bone_meal(&mut self, level: LevelRef, pos: [i32; 3]) -> bool {
        if !self.native_level_write_allowed(level, pos) || self.dim.key() != level.dimension() {
            return false;
        }
        let at = horizon_core::position::BlockPos::new(pos[0], pos[1], pos[2]);
        let mut stack = horizon_client::items::ItemStack::new("minecraft:bone_meal", 1);
        let ask = self.bonemeal(at, false, &mut stack);
        let grown = self.with_level(|b, level, ticks| {
            ask.crop
                .unwrap_or_else(|| b.grow_crop(level, ticks, at, ask.check))
                || b.grow_water_plant(level, ticks, at, None)
        });
        if grown {
            self.level_events
                .push(horizon_world::level::LevelEvent::LevelEvent {
                    id: 1505,
                    pos: at,
                    data: 15,
                    source: None,
                });
        }
        let _ = self.process_level_events();
        grown
    }
    /// Set the biome of the cell holding `pos` to `biome` (`/fillbiome` for one cell). False for a
    /// refused write, a stale or parked handle, a client, an unknown biome and an unchanged cell.
    pub(super) fn level_set_biome(&mut self, level: LevelRef, pos: [i32; 3], biome: &str) -> bool {
        if !self.native_level_write_allowed(level, pos) || self.dim.key() != level.dimension() {
            return false;
        }
        self.set_biome_at(pos, biome)
    }
    /// Set the biome of every 4x4x4 cell holding a block of `min <= pos < max` to `biome`, cell by
    /// cell through `set_biome_at` (so each changed column is resent, and a transaction journals
    /// it). Refusals are checked whole, before any cell changes, and named by [`BiomeFillRefusal`].
    pub(super) fn level_fill_biome(
        &mut self,
        level: LevelRef,
        min: [i32; 3],
        max: [i32; 3],
        biome: &str,
    ) -> Result<u32, mod_api::BiomeFillRefusal> {
        use mod_api::BiomeFillRefusal;
        const MAX_CELLS: u64 = 16_384;
        if !self.is_logical_server() {
            return Err(BiomeFillRefusal::Client);
        }
        if !self.level_handle_current(level) {
            return Err(BiomeFillRefusal::Stale);
        }
        if self.dim.key() != level.dimension() {
            return Err(BiomeFillRefusal::NotInPlace);
        }
        if !world_biomes!(self).list.iter().any(|b| b.name == biome) {
            return Err(BiomeFillRefusal::UnknownBiome);
        }
        if (0..3).any(|axis| min[axis] >= max[axis]) {
            return Ok(0);
        }
        let (cx0, cx1) = (min[0] >> 2, (max[0] - 1) >> 2);
        let (cy0, cy1) = (min[1] >> 2, (max[1] - 1) >> 2);
        let (cz0, cz1) = (min[2] >> 2, (max[2] - 1) >> 2);
        // Widened and checked: the three spans can each reach 2^30 cells.
        let span = |lo: i32, hi: i32| (i64::from(hi) - i64::from(lo) + 1) as u64;
        let cells = span(cx0, cx1)
            .checked_mul(span(cy0, cy1))
            .and_then(|n| n.checked_mul(span(cz0, cz1)))
            .unwrap_or(u64::MAX);
        if cells > MAX_CELLS {
            return Err(BiomeFillRefusal::TooManyCells {
                asked: u32::try_from(cells).unwrap_or(u32::MAX),
                max: MAX_CELLS as u32,
            });
        }
        let in_height =
            self.world.shape.contains_y(min[1]) && self.world.shape.contains_y(max[1] - 1);
        let columns_loaded = (min[0] >> 4..=(max[0] - 1) >> 4).all(|cx| {
            (min[2] >> 4..=(max[2] - 1) >> 4).all(|cz| self.world.chunks.contains_key(&(cx, cz)))
        });
        if !in_height || !columns_loaded {
            return Err(BiomeFillRefusal::NotLoaded);
        }
        // A carrier transfer fence on any block of a cell refuses the whole box, before any write.
        for cy in cy0..=cy1 {
            for cz in cz0..=cz1 {
                for cx in cx0..=cx1 {
                    for (dx, dy, dz) in (0..64).map(|i| (i & 3, (i >> 2) & 3, i >> 4)) {
                        if self.world.carrier_fences.locks_cell(&[
                            cx * 4 + dx,
                            cy * 4 + dy,
                            cz * 4 + dz,
                        ]) {
                            return Err(BiomeFillRefusal::NotLoaded);
                        }
                    }
                }
            }
        }
        let mut changed = 0u32;
        let mut columns: Vec<(i32, i32)> = Vec::new();
        for cy in cy0..=cy1 {
            for cz in cz0..=cz1 {
                for cx in cx0..=cx1 {
                    if let Some(key) = self.write_biome_at([cx * 4, cy * 4, cz * 4], biome) {
                        changed += 1;
                        if !columns.contains(&key) {
                            columns.push(key);
                        }
                    }
                }
            }
        }
        // One resend for each changed column, however many of its cells changed.
        for key in columns {
            self.after_commit(crate::game::transactions::After::Biome(key));
        }
        Ok(changed)
    }
    /// One residency boundary for state-bearing block writes; position refusal is vanilla.
    fn native_level_write_position(
        &self,
        level: LevelRef,
        pos: [i32; 3],
    ) -> Result<bool, mod_api::LevelWriteError> {
        let world = self.native_level_world_result(level)?;
        if self.dim.key() != level.dimension() {
            return Err(mod_api::LevelWriteError::Unavailable);
        }
        Ok(!self.world.carrier_fences.locks_cell(&pos)
            && world.loaded(pos[0], pos[2])
            && world.shape.contains_y(pos[1]))
    }
    pub(crate) fn native_level_write_allowed(&self, level: LevelRef, pos: [i32; 3]) -> bool {
        // A carrier transfer fence holds this cell: every mod write
        // through the level gate refuses while the operation runs.
        !self.world.carrier_fences.locks_cell(&pos)
            && self.is_logical_server()
            && self.level_handle_current(level)
            && self.world.loaded(pos[0], pos[2])
            && self.world.shape.contains_y(pos[1])
    }
    /// The supplied state's block-local outline or collision boxes at a level
    /// position with an empty context. The world is never modified. Returns None
    /// on a client, for a stale handle or for a closed level. Unloaded neighbors
    /// read as air; collision errors return no boxes, like `block_collision`.
    pub(super) fn level_block_shape(
        &self,
        level: LevelRef,
        state: BlockStateId,
        pos: [i32; 3],
        kind: BlockShapeKind,
    ) -> Option<Vec<[f64; 6]>> {
        if !self.is_logical_server() || !self.level_handle_current(level) {
            return None;
        }
        let (world, anims) = if self.dim.key() == level.dimension() {
            (&self.world, &self.be_anims)
        } else {
            let dim = self
                .levels
                .parked_dims()
                .into_iter()
                .find(|dim| dim.key() == level.dimension())?;
            (
                self.levels.parked_world(dim)?,
                self.levels.parked_anims(dim)?,
            )
        };
        Some(self.state_shape_boxes(world, anims, state, pos, kind))
    }

    /// Gameplay's face support in the current or a parked server level, including
    /// live block entities for dynamic shapes. None for stale or closed levels,
    /// unloaded blocks, unsupported states or a shape query error.
    pub(super) fn level_block_face_sturdy(
        &self,
        level: LevelRef,
        pos: [i32; 3],
        face: BlockFace,
        support: mod_api::SupportType,
    ) -> Option<bool> {
        let state = self.level_block_state(level, pos)?;
        let direction = block_face_direction(face);
        let b = self.res.behaviours();
        if !b.has_cached_support(state) {
            use horizon_client::collisions::SceneCollisions;
            use horizon_world::{block_support::SupportType, dynamic_support::DynamicSupport};
            let binding = self.res.collision();
            let dynamic = DynamicSupport::from_state(binding.registry().state(state)?).ok()??;
            let world = self.native_level_world(level)?;
            let mut scene = SceneCollisions {
                world,
                binding,
                subject: None,
            };
            let support = match support {
                mod_api::SupportType::Full => SupportType::Full,
                mod_api::SupportType::Center => SupportType::Center,
                mod_api::SupportType::Rigid => SupportType::Rigid,
                _ => unreachable!("mod_api::SupportType: unhandled variant"),
            };
            return dynamic
                .is_face_sturdy(&mut scene, pos, direction, support)
                .ok();
        }
        Some(match support {
            mod_api::SupportType::Full => b.is_face_sturdy(state, direction),
            mod_api::SupportType::Center => b.is_face_sturdy_center(state, direction),
            mod_api::SupportType::Rigid => b.is_face_sturdy_rigid(state, direction),
            _ => unreachable!("mod_api::SupportType: unhandled variant"),
        })
    }

    /// Clip an empty-context ray against collider or outline shapes, without fluids, in the
    /// world `native_level_view_world` reads. None on failed reads, dynamic shapes, invalid
    /// rays or traversal limits.
    pub(super) fn level_clip(
        &self,
        level: LevelRef,
        from: [f64; 3],
        to: [f64; 3],
        blocks: ClipBlock,
        fluids: ClipFluid,
    ) -> Option<ClipHit> {
        use horizon_client::collisions::SceneCollisions;
        use horizon_core::geometry::Direction;
        use horizon_world::{
            collision_context::CollisionContext,
            world_ray::{RayBlockMode, RayFluidMode, clip_world},
        };
        let world = self.native_level_view_world(level)?;
        let mut rays = super::explosion::ColliderRays {
            scene: SceneCollisions {
                world,
                binding: self.collision,
                subject: None,
            },
            context: CollisionContext::empty(false),
            clip_data: Some(super::explosion::ClipData {
                facts: self.res.facts(),
                behaviours: self.res.behaviours(),
                tables: &self.pack.context.tables,
                registry: self.pack.assets.registry,
            }),
        };
        let mode = match blocks {
            ClipBlock::Collider => RayBlockMode::Collider,
            ClipBlock::Outline => RayBlockMode::Outline,
            _ => unreachable!("ClipBlock: unhandled variant"),
        };
        let fluid = match fluids {
            ClipFluid::None => RayFluidMode::None,
            _ => unreachable!("ClipFluid: unhandled variant"),
        };
        let result = clip_world(
            &mut rays,
            Vec3::new(from[0], from[1], from[2]),
            Vec3::new(to[0], to[1], to[2]),
            mode,
            fluid,
            4096,
        )
        .ok()?;
        let h = result.hit;
        let face = match h.direction {
            Direction::Down => BlockFace::Down,
            Direction::Up => BlockFace::Up,
            Direction::North => BlockFace::North,
            Direction::South => BlockFace::South,
            Direction::West => BlockFace::West,
            Direction::East => BlockFace::East,
        };
        Some(ClipHit {
            miss: result.miss,
            block: [h.block.x, h.block.y, h.block.z],
            face,
            location: [h.location.x, h.location.y, h.location.z],
            inside: h.inside,
            world_border: false,
        })
    }

    /// The entity's position (`Entity.position`): its feet, the middle of
    /// its box for a painting or an item frame.
    pub(super) fn entity_position(&self, entity: EntityRef) -> Option<[f64; 3]> {
        if self.native_lifecycle.epoch() == Some(entity.epoch())
            && let Some((id, position)) = self.native_lifecycle.entity_sections.write_position
            && id == entity.id()
        {
            return Some(position);
        }
        match self.native_entity_read_target(entity) {
            Some(target) => self.target_position(target),
            None => self.native_client_display_position(entity).or_else(|| {
                self.native_client_tracked(entity)
                    .map(|(_, position)| position)
            }),
        }
    }
    /// The block the entity's position is in (`Entity.blockPosition`). API
    /// 373.
    pub(super) fn entity_block_position(&self, entity: EntityRef) -> Option<[i32; 3]> {
        self.entity_position(entity)
            .map(|p| p.map(|v| v.floor() as i32))
    }
    /// The entity's yaw and pitch in degrees (`Entity.getYRot`, `getXRot`); 0
    /// for the kinds that don't turn. API 373.
    pub(super) fn entity_rotation(&self, entity: EntityRef) -> Option<[f32; 2]> {
        Some(self.target_rotation(self.native_entity_read_target(entity)?))
    }
    /// The entity's type (`Entity.getType`): `minecraft:zombie`. API
    /// 373.
    pub(super) fn entity_kind(&self, entity: EntityRef) -> Option<mod_api::EntityTypeKey> {
        match self.native_entity_read_target(entity) {
            Some(target) => self.native_entity_kind_key(target),
            None => {
                mod_api::__private::resolved_entity_type_key(self.native_client_tracked(entity)?.0)
            }
        }
    }
    /// The entity's UUID (`Entity.getUUID`), the one it is saved with; an
    /// entity that has none yet gets it now, as a new vanilla entity does.
    /// On a client, the one the server added it with (a player's is its
    /// profile's). API 373.
    pub(super) fn entity_uuid(&mut self, entity: EntityRef) -> Option<u128> {
        if let Some(r) = &self.remote {
            let id = i32::try_from(entity.id()).ok()?;
            if self.native_entity_read_target(entity).is_none()
                && self.native_client_tracked(entity).is_none()
            {
                return None;
            }
            if let Some(words) =
                self.known_resident_entity_uuid_at(self.native_level_key(), entity.id())
            {
                return Some(uuid_from_words(words));
            }
            if let Some((uuid, _)) = r.level_player(id) {
                return Some(uuid);
            }
            return self
                .persist
                .uuids
                .get(&entity.id())
                .copied()
                .map(uuid_from_words);
        }
        let words = match self.native_entity_target(entity)? {
            Target::Player => {
                let dimension = self.current_player_resident_location()?.owner.dimension;
                return self
                    .known_resident_entity_uuid_at(dimension, entity.id())
                    .map(uuid_from_words);
            }
            Target::Guest(conn) => return self.command_guest(conn).map(|g| g.uuid),
            _ => self.uuid_for(entity.id()),
        };
        Some(uuid_from_words(words))
    }
    /// The level the entity is in (`Entity.level`): on a client, the
    /// client's level. API 373.
    pub(super) fn entity_level(&self, entity: EntityRef) -> Option<LevelRef> {
        let key = match self.native_entity_read_target(entity) {
            Some(t) if self.is_logical_server() => self.target_level(t).key(),
            Some(_) => self.native_level_key(),
            None => self
                .native_client_tracked(entity)
                .map(|_| self.native_level_key())?,
        };
        Some(self.level_ref(entity.epoch(), key))
    }
}

/// A saved UUID's four ints (`UUIDUtil.uuidFromIntArray`) as one number.
fn uuid_from_words(words: [i32; 4]) -> u128 {
    words
        .iter()
        .fold(0, |uuid, w| (uuid << 32) | u128::from(*w as u32))
}

include!("native_entity_refs/tick_item_read.rs");
include!("native_entity_refs/tick_item_selector.rs");

#[cfg(test)]
mod ray_tests {
    use super::*;

    fn entity(id: u32) -> EntityRef {
        EntityRef::new(mod_api::WorldEpoch::new(1), id)
    }

    /// A unit box with its lowest corner at `x` on the x axis, around the ray along x.
    fn at(x: f64) -> [[f64; 3]; 2] {
        [[x, -0.5, -0.5], [x + 1.0, 0.5, 0.5]]
    }

    #[test]
    fn hits_come_nearest_first_where_the_ray_enters_each_box() {
        let hits = entity_ray_hits(
            [0.0; 3],
            [10.0, 0.0, 0.0],
            0.0,
            [
                (entity(1), at(6.0)),
                (entity(2), at(2.0)),
                (entity(3), at(20.0)),
            ],
        );
        let order: Vec<_> = hits.iter().map(|h| h.entity).collect();
        assert_eq!(
            order,
            [entity(2), entity(1)],
            "the box past the segment's end is not hit"
        );
        for (hit, x) in hits.iter().zip([2.0, 6.0]) {
            assert!((hit.location[0] - x).abs() < 1e-9 && hit.location[1] == 0.0);
            assert!((hit.distance - x).abs() < 1e-9);
        }
    }

    #[test]
    fn the_margin_grows_every_box_and_a_start_inside_one_misses_it() {
        // 0.3 above the ray: missed without a margin, hit with one.
        let above = [[3.0, 0.8, -0.5], [4.0, 1.8, 0.5]];
        let to = [10.0, 0.0, 0.0];
        assert!(entity_ray_hits([0.0; 3], to, 0.0, [(entity(1), above)]).is_empty());
        let grown = entity_ray_hits([0.0; 3], to, 1.0, [(entity(1), above)]);
        assert_eq!(grown.len(), 1);
        assert!(
            (grown[0].location[0] - 2.0).abs() < 1e-9,
            "entered at the grown box's face"
        );
        // `AABB.clip` from inside finds no entry, as for a projectile still in its shooter.
        assert!(entity_ray_hits([0.5, 0.0, 0.0], to, 0.0, [(entity(1), at(0.0))]).is_empty());
    }
}

#[cfg(test)]
pub(super) mod tests {
    

    /// Resolve a fixture after registration or a late Parts reinstall from its loaded table.
    pub(in crate::game) fn resolve_parts(game: &super::Game<'_>) -> Result<(), String> {
        crate::game::api_values::resolve_block_definitions(game.pack.assets.registry)?;
        mod_api::__private::resolve_items(game.items().registry_order.iter().map(|id| &**id))
            .map_err(|errors| format!("fixture item keys refused: {errors:?}"))?;
        game.resolve_parts().map_err(|error| error.to_string())
    }
    
    /// Isolate declarations and frozen registries without changing another test's resources.
    pub(in crate::game) fn run_fresh_cases(name: &str, flag: &str, cases: &[&str]) -> bool {
        run_fresh_cases_at_once(name, flag, cases, 1)
    }

    /// [`run_fresh_cases`] with up to `at_once` children running together, for a test that runs
    /// alone in its job (the wasm fixture's): each child still has its own process and folders.
    pub(in crate::game) fn run_fresh_cases_at_once(
        name: &str,
        flag: &str,
        cases: &[&str],
        at_once: usize,
    ) -> bool {
        if std::env::var_os(flag).is_some() {
            return false;
        }
        let resources =
            std::path::PathBuf::from(std::env::var_os("HORIZON_TEST_RESOURCES").unwrap())
                .canonicalize()
                .unwrap();
        let scratch_owner = tempfile::tempdir().unwrap();
        let target = scratch_owner.path();
        let run = |case: &str| {
            let scratch = target.join(format!("fresh-case-{case}"));
            std::fs::create_dir(&scratch).unwrap();
            let mut command = std::process::Command::new(std::env::current_exe().unwrap());
            command
                .args([
                    "--ignored",
                    "--exact",
                    name,
                    "--nocapture",
                    "--test-threads=4",
                ])
                .current_dir(&scratch)
                .env(flag, case)
                .env("HORIZON_TEST_RESOURCES", &resources)
                .env("HORIZON_NO_AUDIO", "1")
                .env("HORIZON_LAUNCHER_NO_SELF_UPDATE", "1");
            for key in [
                "HORIZON_HOME",
                "HORIZON_LAUNCHER_HOME",
                "XDG_DATA_HOME",
                "XDG_CONFIG_HOME",
                "XDG_RUNTIME_DIR",
                "XDG_CACHE_HOME",
                "HORIZON_LAUNCHER_TRASH",
                "HORIZON_LAUNCHER_CLIPBOARD",
                "HORIZON_LAUNCHER_DESKTOP",
            ] {
                let home = scratch.join(key);
                std::fs::create_dir(&home).unwrap();
                command.env(key, home);
            }
            let output = output_within(&mut command, name, case);
            std::fs::remove_dir_all(scratch).unwrap();
            output
        };
        for group in cases.chunks(at_once.max(1)) {
            let run = &run;
            let outputs: Vec<_> = std::thread::scope(|scope| {
                let running: Vec<_> = group
                    .iter()
                    .map(|&case| scope.spawn(move || run(case)))
                    .collect();
                running
                    .into_iter()
                    .map(|child| child.join().unwrap())
                    .collect()
            });
            for (case, output) in group.iter().zip(outputs) {
                let stdout = String::from_utf8_lossy(&output.stdout);
                // The child's log, captured with this test's own output.
                print!("{stdout}");
                eprint!("{}", String::from_utf8_lossy(&output.stderr));
                assert!(output.status.success(), "{name}: {case}");
                assert!(
                    ran_one_test(&stdout),
                    "{name}: {case}: the child matched no test of that name"
                );
            }
        }
        true
    }

    /// The longest a fresh child may run: a hang in its startup or shutdown fails the parent
    /// with the child killed, instead of waiting for the whole test run's own limit.
    const FRESH_CASE_LIMIT: std::time::Duration = std::time::Duration::from_secs(900);

    /// `command`'s output, killing the child if it outlives [`FRESH_CASE_LIMIT`].
    fn output_within(
        command: &mut std::process::Command,
        name: &str,
        case: &str,
    ) -> std::process::Output {
        use std::io::Read;
        use std::process::Stdio;
        let mut child = command
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let mut stdout = child.stdout.take().unwrap();
        let mut stderr = child.stderr.take().unwrap();
        let out = std::thread::spawn(move || {
            let mut bytes = Vec::new();
            let _ = stdout.read_to_end(&mut bytes);
            bytes
        });
        let err = std::thread::spawn(move || {
            let mut bytes = Vec::new();
            let _ = stderr.read_to_end(&mut bytes);
            bytes
        });
        let deadline = std::time::Instant::now() + FRESH_CASE_LIMIT;
        let status = loop {
            if let Some(status) = child.try_wait().unwrap() {
                break status;
            }
            if std::time::Instant::now() >= deadline {
                let _ = child.kill();
                let _ = child.wait();
                panic!("{name}: {case}: the child did not finish within {FRESH_CASE_LIMIT:?}");
            }
            std::thread::sleep(std::time::Duration::from_millis(50));
        };
        std::process::Output {
            status,
            stdout: out.join().unwrap(),
            stderr: err.join().unwrap(),
        }
    }

    /// Whether libtest's summary says exactly one test passed: `--exact` with a name no test
    /// has runs nothing and still exits 0.
    fn ran_one_test(stdout: &str) -> bool {
        stdout
            .lines()
            .any(|line| line.starts_with("test result: ok. 1 passed;"))
    }


    pub(in crate::game) fn prepare_entity_ticking_neighborhood(
        game: &mut super::Game<'_>,
        center: horizon_core::position::ChunkPos,
    ) {
        for z in center.z - 2..=center.z + 2 {
            for x in center.x - 2..=center.x + 2 {
                if !game.world.chunks.contains_key(&(x, z)) {
                    game.world.chunks.insert(
                        (x, z),
                        std::sync::Arc::new(horizon_client::chunk::Chunk::empty(x, z)),
                    );
                    game.block_ticks
                        .add_empty_chunk(horizon_core::position::ChunkPos::new(x, z))
                        .unwrap();
                }
            }
        }
    }

    /// Bind the fixture body's canonical identity before configuring its acting context.
    pub(in crate::game) fn bind_local_player(game: &mut super::Game<'_>, id: u32, uuid: u128) {
        game.next_entity = game.next_entity.max(id);
        game.player.as_mut().expect("fixture player body").entity_id =
            i32::try_from(id).expect("fixture entity ID fits the protocol");
        game.level.player_uuid = Some(horizon_client::lan::playerdata::uuid_ints(uuid));
        game.bind_local_player_residency();
        game.lan_acting_entity = Some(id);
        game.lan_acting_uuid = Some(uuid);
    }

    pub(in crate::game) fn with_game(test: impl FnOnce(&mut super::Game<'_>)) {
        let root = std::path::PathBuf::from(std::env::var_os("HORIZON_TEST_RESOURCES").unwrap());
        with_game_at(root, test);
    }

    pub(in crate::game) fn with_game_at(
        root: std::path::PathBuf,
        test: impl FnOnce(&mut super::Game<'_>),
    ) {
        with_game_role(
            root,
            super::super::execution_role::ExecutionRole::IntegratedServer,
            test,
        );
    }


    pub(in crate::game) fn with_client_game(test: impl FnOnce(&mut super::Game<'_>)) {
        let root = std::path::PathBuf::from(std::env::var_os("HORIZON_TEST_RESOURCES").unwrap());
        with_game_role(
            root,
            super::super::execution_role::ExecutionRole::Client,
            test,
        );
    }

    pub(in crate::game) fn with_game_role(
        root: std::path::PathBuf,
        role: super::super::execution_role::ExecutionRole,
        test: impl FnOnce(&mut super::Game<'_>),
    ) {
        use super::super::{Audio, Game, Options, Progress, Settings, load_resources};
        use mod_api::Authority;

        // Parts registration replaces its metadata snapshot. Finish registration before
        // loading the resource graph, whose registry retains one immutable worker snapshot.
        let (registry, _) = horizon_world::level::data::load_registry_with_flags(&root).unwrap();
        let ids: std::collections::HashSet<_> = (0..registry.len())
            .map(|i| {
                registry
                    .state(horizon_world::registry::BlockStateId(i as u32))
                    .unwrap()
                    .name
                    .clone()
            })
            .collect();
        crate::game::api_values::register_game_keys(ids);
        // Rebuilding Parts replaces the entity-type lookup snapshot that content_root
        // completed. Publish the prepared registry order into this new fixture epoch.
        super::super::mods::register_iterated_registries(&root).unwrap();
        // Parts registration also clears particle keys. Restore the load-owned
        // providers as content_root does, rather than relying on a prior test.
        super::super::mods::resolve_particle_providers(
            &horizon_assets::resource_source::ResourceSource::directory(root.clone()),
        )
        .unwrap();
        let saves = tempfile::tempdir().unwrap();
        let settings = Settings::default();
        let loaded = load_resources(
            horizon_assets::resource_source::ResourceRoot::directory(root.clone()),
            Vec::new(),
            None,
            &root,
            &settings,
            std::time::Instant::now(),
            false,
            role,
            &Progress::new(),
            &mut |_, _| unreachable!(),
        )
        .unwrap();
        let mut options = Options::parse(std::iter::empty()).unwrap().unwrap();
        options.resources = root.clone();
        options.execution_role = role;
        options.game_dir = Some(saves.path().to_path_buf());
        let mut game = Game::new(
            &loaded.resources,
            loaded.pack,
            loaded.gui.unwrap(),
            options,
            settings,
            Audio::silent(&horizon_assets::resource_source::ResourceSource::directory(
                root.to_path_buf(),
            )),
            None,
        )
        .unwrap();
        game.reset_entity_residency();
        game.native_lifecycle
            .begin_open(Authority::IntegratedServer);

        // A game that opened its world resolves its parts; the harness stops
        // short of the open, so do it here for the by-state part table.
        resolve_parts(&game).unwrap();
        // The title's save folder is under the working directory: give each test its own, so a
        // test that saves leaves the checkout clean and parallel tests don't share files.
        game.save = std::sync::Arc::new(horizon_client::save::SaveDir::new(
            saves.path().to_path_buf(),
            horizon_client::save::LevelShape::OVERWORLD,
        ));
        test(&mut game);
    }

    #[test]
    fn uuid_words_are_most_significant_first() {
        let words = [0x0102_0304, -1, 0, 0x7fff_ffff];
        assert_eq!(
            super::uuid_from_words(words),
            0x0102_0304_ffff_ffff_0000_0000_7fff_ffff
        );
    }

}

