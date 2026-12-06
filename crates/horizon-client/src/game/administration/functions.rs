//! Data packs in the game: functions (`/function`, `/return`, tick and load
//! tags, `/schedule`), predicates, `/reload` and `/datapack`.
#[path = "functions/loading.rs"]
mod loading;
#[path = "functions/registry_graph.rs"]
mod registry_graph;
#[path = "functions/slot_sources.rs"]
mod slot_sources;

use super::{
    Game,
    commands::{
        R, Target, err,
        execute::{ExecState, Source},
    },
};
use horizon_client::{
    command::{Arg, Context},
    datapack::{self, DataPack, DataStore, Function},
    save,
    scoreboard::bracketed,
    text::{self, Text},
};
use horizon_core::nbt::Tag;
use mod_api::__private::reload::ReloadStageError;
use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;

/// Vanilla `TimerQueue`: scheduled function/tag events ordered by `(time, seq)`
/// with an `(id, time)` index so non-due ticks inspect only the earliest entry,
/// due-event bursts pop in `O(log n)`, duplicate `(id, time)` scheduling is
/// suppressed in `O(1)`, and `remove(id)` clears only that id's entries.
#[derive(Clone, Debug, Default)]
pub(super) struct TimerQueue {
    /// Pending events ordered by `(trigger_time, seq)`.
    queue: BTreeMap<(i64, u64), Arc<str>>,
    /// Maps each scheduled `id` (`ns:function` or `#ns:tag`) to `trigger_time -> seq`.
    by_id: HashMap<Arc<str>, HashMap<i64, u64>>,
    next_seq: u64,
}

impl TimerQueue {
    pub(super) fn is_empty(&self) -> bool {
        self.queue.is_empty()
    }

    #[cfg(test)]
    pub(super) fn len(&self) -> usize {
        self.queue.len()
    }

    /// Schedule `id` at `time`, ignoring an existing `(id, time)` entry as in
    /// vanilla `TimerQueue.schedule`.
    pub(super) fn schedule(&mut self, id: &str, time: i64) -> bool {
        if let Some((existing, times)) = self.by_id.get_key_value(id) {
            if times.contains_key(&time) {
                return false;
            }
            let key = Arc::clone(existing);
            self.next_seq = self.next_seq.wrapping_add(1);
            let seq = self.next_seq;
            self.by_id
                .get_mut(id)
                .expect("id checked present")
                .insert(time, seq);
            self.queue.insert((time, seq), key);
            return true;
        }
        self.next_seq = self.next_seq.wrapping_add(1);
        let seq = self.next_seq;
        let key: Arc<str> = Arc::from(id);
        let mut times = HashMap::with_capacity(1);
        times.insert(time, seq);
        self.by_id.insert(Arc::clone(&key), times);
        self.queue.insert((time, seq), key);
        true
    }

    /// Remove every pending entry for `id` (`TimerQueue.remove`), returning how
    /// many were removed.
    pub(super) fn remove(&mut self, id: &str) -> usize {
        let Some(times) = self.by_id.remove(id) else {
            return 0;
        };
        let count = times.len();
        for (time, seq) in times {
            self.queue.remove(&(time, seq));
        }
        count
    }

    /// Whether at least one event is due at or before `now`.
    pub(super) fn has_due(&self, now: i64) -> bool {
        self.queue
            .first_key_value()
            .is_some_and(|(&(time, _), _)| time <= now)
    }

    /// Pop the earliest event due at or before `now` in `(time, seq)` order.
    pub(super) fn pop_due(&mut self, now: i64) -> Option<Arc<str>> {
        let entry = self.queue.first_entry()?;
        let (time, _) = *entry.key();
        if time > now {
            return None;
        }
        let id = entry.remove();
        if let Some(times) = self.by_id.get_mut(&id) {
            times.remove(&time);
            if times.is_empty() {
                self.by_id.remove(&id);
            }
        }
        Some(id)
    }

    /// Pending events in `(time, seq)` order: `(id, time, seq)`.
    pub(super) fn iter(&self) -> impl Iterator<Item = (&str, i64, u64)> {
        self.queue
            .iter()
            .map(|(&(time, seq), id)| (id.as_ref(), time, seq))
    }

    /// Distinct scheduled event ids (`TimerQueue.getEventsIds`).
    pub(super) fn event_ids(&self) -> impl Iterator<Item = &str> {
        self.by_id.keys().map(Arc::as_ref)
    }
}

#[derive(Default)]
pub(super) struct FnState {
    pub store: DataStore,
    /// The `#minecraft:tick` functions, resolved once per store (`ServerFunctionManager`
    /// keeps `ticking` from the last reload): `None` until the first tick after the store was
    /// replaced.
    ticking: Option<Arc<[String]>>,
    packs: Vec<Arc<DataPack>>,
    /// Enabled pack ids, in load order (later overrides earlier).
    enabled: Vec<String>,
    loaded: bool,
    /// Run the `minecraft:load` tag on the next tick.
    load_pending: bool,
    pub schedule: TimerQueue,
    /// The world's saved queue has been read once: it is the live
    /// `TimerQueue` `SavedData`, so a later reload keeps it as it is.
    schedule_loaded: bool,
    /// A dedicated server's `function-permission-level`.
    pub permission: Option<u8>,
}
impl FnState {
    /// Installs a reloaded store; what was resolved from the old one is dropped.
    fn replace_store(&mut self, store: DataStore) {
        self.store = store;
        self.ticking = None;
    }
    /// The functions of `#minecraft:tick`, resolved when first asked for after a reload.
    fn ticking(&mut self) -> Arc<[String]> {
        let store = &self.store;
        Arc::clone(
            self.ticking
                .get_or_insert_with(|| store.tag_functions("minecraft:tick").into()),
        )
    }
}
/// What a function reported through `return`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Outcome {
    NoReturn,
    Value(i32),
    Fail,
}

#[derive(Clone)]
struct FunctionCall {
    functions: Vec<Function>,
    args: Option<Tag>,
}
/// One owned call for the still-live parsed invocation, not a generic queue.
/// The context address is compared only, never dereferenced or persisted.
pub(in crate::game) struct PreparedFunctionCall {
    invocation: usize,
    source: Source,
    call: std::sync::Arc<FunctionCall>,
}
impl PreparedFunctionCall {
    fn matches(&self, ctx: &Context, source: Source) -> bool {
        let s = self.source;
        self.invocation == ctx as *const Context as usize
            && s.entity == source.entity
            && s.pos.map(f64::to_bits) == source.pos.map(f64::to_bits)
            && s.rot.map(f32::to_bits) == source.rot.map(f32::to_bits)
            && s.eyes == source.eyes
            && s.silent == source.silent
            && s.store == source.store
            && s.dimension == source.dimension
            && s.level == source.level
            && s.block == source.block
            && s.cart == source.cart
    }
}

/// The world's pack stack: the built-in pack (unless disabled), the packs
/// of `<world>/datapacks` and the resources root's feature packs, with the
/// enabled ids from `datapacks.json` (`PackRepository.reload`).
pub(super) struct PackStack {
    pub builtin: Option<DataPack>,
    pub(super) content: DataPack,
    pub packs: Vec<Arc<DataPack>>,
    pub enabled: Vec<String>,
    pub(super) feature_flags: Box<[String]>,
    /// The predicate tags `PackStack::validate` bound (loading.rs).
    tags: std::sync::OnceLock<registry_graph::BoundTags>,
}
impl PackStack {
    /// The enabled packs in `enabled` (the selected) order, later overriding
    /// earlier: `PackRepository.openAllSelected` keeps the selected order.
    pub(super) fn enabled_packs(&self) -> impl Iterator<Item = &DataPack> {
        self.enabled
            .iter()
            .filter_map(|id| self.packs.iter().find(|p| &p.id == id).map(Arc::as_ref))
    }
}
pub(super) fn pack_stack(
    world_root: &std::path::Path,
    resources: &std::path::Path,
    builtin_source: &horizon_assets::resource_source::ResourceSource,
    content_source: &horizon_assets::resource_source::ResourceSource,
    vanilla_disabled: bool,
    enabled_features: &[String],
    additional: &[Arc<DataPack>],
) -> PackStack {
    let builtin = (!vanilla_disabled)
        .then(|| DataPack::from_source("vanilla".into(), builtin_source.clone()));
    let packs = super::pack_finders::data_repository(world_root, resources, additional);
    let enabled = datapack::enabled_ids(world_root, &packs, enabled_features);
    PackStack {
        content: DataPack::from_source("horizon-content".into(), content_source.clone()),
        builtin,
        packs: packs.into_iter().map(Arc::new).collect(),
        enabled,
        feature_flags: enabled_features.into(),
        tags: Default::default(),
    }
}

/// The world's enabled packs' content files (`recipe/`, `loot_table/`,
/// `advancement/`, `tags/…`) for the tables to merge over the resource
/// root's own. Empty when the world has no packs.
pub(super) fn content_overlay(stack: &PackStack) -> Vec<(String, Vec<Vec<u8>>)> {
    let packs: Vec<&DataPack> = std::iter::once(&stack.content)
        .chain(stack.enabled_packs())
        .collect();
    if packs.is_empty() {
        return Vec::new();
    }
    DataStore::load(&packs).files.into_iter().collect()
}

/// The files the content tables load from: the world's enabled packs'
/// (`content_overlay`) with what native mods contribute for this load
/// (`native_data_pack_files`) below them. `PackOverlay::top` is a path's last
/// file, so a pack's file still overrides a mod's for the same path, and a
/// later contribution overrides an earlier one, as packs do. `Game` builds
/// its tables through here on a world's first open and on `/reload`, so the
/// mods are asked once per load.
pub(super) fn overlay_files(
    stack: &PackStack,
    contributed: Vec<(String, Vec<u8>)>,
) -> Vec<(String, Vec<Vec<u8>>)> {
    if contributed.is_empty() {
        return content_overlay(stack);
    }
    // Passive content replaces prepared data, native contributions sit over
    // it, and the world's selected packs retain the highest priority.
    let mut files = DataStore::load(&[&stack.content]).files;
    for (path, bytes) in contributed {
        if let Err(e) = serde_json::from_slice::<Box<serde_json::value::RawValue>>(&bytes) {
            log::warn!("Horizon: a native mod's data pack file {path} is not JSON, skipped: {e}");
            continue;
        }
        files.entry(path).or_default().push(bytes);
    }
    let packs = stack.enabled_packs().collect::<Vec<_>>();
    for (path, versions) in DataStore::load(&packs).files {
        files.entry(path).or_default().extend(versions);
    }
    files.into_iter().collect()
}

impl FnState {
    /// The enabled world packs in resource priority order, highest first: a
    /// later selected pack overrides an earlier one (`PackRepository` order).
    pub(in crate::game) fn pack_sources(
        &self,
    ) -> impl DoubleEndedIterator<Item = &horizon_assets::resource_source::ResourceSource> {
        self.enabled
            .iter()
            .rev()
            .filter_map(|id| self.packs.iter().find(|pack| &pack.id == id))
            .map(|pack| pack.source())
    }

    /// The highest enabled world pack providing this data resource.
    pub(super) fn data_resource(
        &self,
        name: &str,
    ) -> Option<horizon_assets::resource_source::Resource> {
        self.pack_sources()
            .find(|source| source.contains(name))
            .map(|source| {
                horizon_assets::resource_source::Resource::file(source.clone(), name.to_owned())
            })
    }

    /// The level function files compile at (`ServerFunctionLibrary`'s
    /// `functionCompilationPermissions`): `function-permission-level` on a
    /// dedicated server, game master (2) otherwise. Whoever runs a function,
    /// its commands need no more than this.
    fn command_level(&self) -> u8 {
        self.permission.unwrap_or(2)
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum PackLoad {
    OpenWorld,
    LibraryOnly,
    Reload,
}

impl Game<'_> {
    // ---- loading -----------------------------------------------------------

    fn datapack_settings_path(&self) -> std::path::PathBuf {
        self.world_root.join("datapacks.json")
    }
    /// Discover and load the data packs of the world (once, or on `/reload`).
    pub(super) fn ensure_datapacks(&mut self) {
        if self.fns.loaded || self.world_root.as_os_str().is_empty() {
            return;
        }
        let _ = self.reload_datapacks(false, &self.level.enabled_features.clone());
    }
    pub(super) fn open_world_datapacks(
        &mut self,
        enabled_features: &[String],
    ) -> Result<PackStack, ReloadStageError> {
        // Function admission parses commands immediately, including block arguments.
        // Populate static registries on first open; admission synchronizes pack IDs.
        self.build_registries();
        self.load_datapacks(enabled_features, PackLoad::OpenWorld)
    }

    pub(super) fn reload_datapacks(
        &mut self,
        run_load: bool,
        enabled_features: &[String],
    ) -> Result<PackStack, ReloadStageError> {
        let mode = if run_load {
            PackLoad::Reload
        } else {
            PackLoad::LibraryOnly
        };
        self.load_datapacks(enabled_features, mode)
    }

    /// `ServerFunctionLibrary.reload`: the world's registry and tags must be
    /// available to the command compilation context before functions load.
    fn load_datapacks(
        &mut self,
        enabled_features: &[String],
        mode: PackLoad,
    ) -> Result<PackStack, ReloadStageError> {
        horizon_client::mod_content::check_jars(
            &self.options.resources,
            &horizon_client::logging::game_home().join("jars"),
            self.options.mods.jar_side,
        )
        .map_err(|error| {
            ReloadStageError::OriginalJars(
                crate::game::api_values::TryIntoApi::try_into_api(&error).unwrap(),
            )
        })?;
        let next_root = self
            .stage_condition_inventory(enabled_features)
            .map_err(|error| ReloadStageError::DataSource(error.to_string()))?;
        let resources = next_root
            .as_ref()
            .map_or(self.options.resources.as_path(), |root| root.prepared())
            .to_path_buf();
        let data = next_root
            .as_ref()
            .map_or(&self.pack.data_source, |root| root.data());
        let changes = next_root
            .as_ref()
            .map_or(&self.pack.data_changes, |root| root.data_changes());
        let additional = super::pack_finders::data_packs(&self.mods);
        let stack = pack_stack(
            &self.world_root,
            &resources,
            data,
            changes,
            self.cmds.vanilla_disabled,
            enabled_features,
            &additional,
        );
        // `ReloadableServerRegistries.reload`: the candidate's registry references bind and
        // validate before anything is published, so a refusal keeps the live library, tables
        // and timer queue.
        if let Err(error) = stack.validate() {
            if self.fns.loaded {
                log::error!("Failed to execute reload");
            } else {
                log::warn!(
                    "Failed to load datapacks, can't proceed with server load. You can either fix your datapacks or reset to vanilla with --safeMode"
                );
            }
            return Err(error);
        }
        let prepared = self.begin_condition_reload(&stack, &resources)?;
        let context = self
            .prepare_loop_context(&resources)
            .map_err(|error| ReloadStageError::DataSource(error.to_string()))?;
        let prepared = self.apply_server_reload_callbacks(prepared);
        let world = if mode == PackLoad::Reload && self.remote.is_none() {
            Some(
                self.prepare_world_reload(&stack, &resources)
                    .map_err(|error| ReloadStageError::DataSource(error.to_string()))?,
            )
        } else {
            None
        };
        if let Some(root) = next_root {
            self.options.resources = root.prepared().to_owned();
            self.pack.data_source = root.data().clone();
            self.pack.data_changes = root.data_changes().clone();
            self.mods.root_feature_flags = self.mods.candidate_feature_flags();
            self.mods.data_switched = true;
        }
        self.install_loop_context(context);
        if mode != PackLoad::Reload {
            self.fns = Default::default();
        }
        self.fns.packs = stack.packs.clone();
        self.fns.enabled = stack.enabled.clone();
        self.pack.additional_data = additional.into();
        // Explicit reloads and fresh world opens both bind the content tables
        // before admission. A library-only load keeps the caller's world tables.
        if mode == PackLoad::OpenWorld {
            self.open_world_tables(&stack, &resources)
                .map_err(|error| ReloadStageError::DataSource(error.to_string()))?;
        }
        self.fns.loaded = true;
        self.fns.load_pending = true;
        if let Some(world) = world {
            self.install_world_tables(world);
        }
        self.build_native_commands(enabled_features);
        self.apply_server_reload(prepared, &stack);
        self.run_native_advancement_grants();
        // The schedule is the world's live `TimerQueue` `SavedData`, not pack
        // content: firing an event (`TimerQueue.tick`) and `/schedule clear`
        // (`TimerQueue.remove`) drop it from the queue, and a reload only
        // replaces the function library. Read the saved file when the world's
        // data loads, then keep the queue as it is.
        if !self.fns.schedule_loaded {
            self.fns.schedule_loaded = true;
            self.load_schedule();
        }
        Ok(stack)
    }
    /// `CommandFunction.parseCommand`: compile ordinary lines without running them.
    /// Macro lines are parsed
    /// only after substitution, but ordinary lines in a macro file still
    /// have to compile (`CommandFunction.fromLines`).
    pub(super) fn admit_store(&mut self, mut store: DataStore, stack: &PackStack) {
        // The predicate evaluator reads a `#tag` holder list as the bound tag's entries.
        if let Ok(tags) = stack.validate() {
            tags.expand_predicates(&mut store.predicates);
        }
        // The candidate's named predicates/modifiers must also be available to
        // argument codecs before any of its functions can be exposed.
        self.sync_enchantment_registries();
        // `ReloadableServerRegistries.reload` binds the packs' tags before
        // `ServerFunctionLibrary` compiles its functions: an item or block
        // argument's `#tag` resolves against them.
        self.sync_pack_tag_ids();
        // The same candidate the prepare step checked: on a world's first open its item tags
        // are not in the live tables yet.
        let mut registries = match self.candidate_slot_source_registries(&store) {
            Ok(registries) => registries,
            Err(error) => {
                log::error!("Horizon: slot sources changed after their check: {error}");
                return;
            }
        };
        registries.permission = self.fns.command_level();
        registries.functions = store.functions.keys().cloned().collect();
        registries.function_tags = store.function_tags.keys().cloned().collect();
        registries.predicates = store.predicates.keys().cloned().collect();
        registries.item_modifiers = store.item_modifiers.keys().cloned().collect();
        // A library-only load also needs the candidate's loot-table names.
        let pack_tables = store
            .files
            .keys()
            .filter_map(|id| id.strip_prefix("loot_table/"));
        registries
            .loot_tables
            .extend(pack_tables.map(str::to_owned));
        registries.loot_tables.sort();
        registries.loot_tables.dedup();
        for (id, ids) in [
            ("minecraft:predicate", &registries.predicates),
            ("minecraft:item_modifier", &registries.item_modifiers),
        ] {
            if let Some(entry) = registries.by_registry.get_mut(id) {
                entry.ids.clone_from(ids);
            }
        }
        let dispatcher = self.function_dispatcher();
        store.functions.retain(|id, function| {
            for line in &function.lines {
                if let datapack::FunctionLine::Command(line) = line
                    && let Err(error) = dispatcher.parse(line, &registries).executable()
                {
                    store.errors.push((
                        id.clone(),
                        format!(
                            "Invalid command {line:?}: {} at position {}",
                            error.message.plain(),
                            error.java_cursor()
                        ),
                    ));
                    return false;
                }
            }
            true
        });
        for (id, e) in &store.errors {
            log::warn!("Horizon: failed to load function {id}: {e}");
        }
        self.fns.replace_store(store);
        self.sync_function_registries(stack);
    }
    /// The item and block tags the world's packs define, as `TagLoader` binds
    /// them into the registries before the functions compile: the item and
    /// block arguments' `#tag` and the completions read them. Recomputed from
    /// the content tables, so a tag a pack no longer defines leaves again.
    pub(in crate::game) fn sync_pack_tag_ids(&mut self) {
        let tags = |ids: &std::collections::HashMap<String, std::collections::HashSet<String>>| {
            let mut out: Vec<String> = ids
                .keys()
                .map(|k| horizon_client::command::args::normalize(k))
                .collect();
            out.sort();
            out
        };
        let item_tags = tags(&self.items().item_tags);
        let block_tags = tags(&self.items().block_tags);
        if self.world_adopted
            && self.remote.is_none()
            && let Some(tables) = self.save.tables.get()
        {
            tables.install_component_item_tags(&item_tags);
        }
        let reg = &mut self.ui.registries;
        reg.item_tags.clone_from(&item_tags);
        reg.block_tags.clone_from(&block_tags);
        // `Registries::tags` reads an exported registry's entry first. Only
        // update one the export made: a new empty entry would also take over
        // `Registries::ids` and hide every item id.
        for (registry, tags) in [
            ("minecraft:item", item_tags),
            ("minecraft:block", block_tags),
        ] {
            if let Some(entry) = reg.by_registry.get_mut(registry) {
                entry.tags = tags;
            }
        }
    }
    fn save_datapack_settings(&self) {
        let disabled: Vec<&String> = self
            .fns
            .packs
            .iter()
            .filter(|p| !self.fns.enabled.contains(&p.id))
            .map(|p| &p.id)
            .collect();
        let json = serde_json::json!({"enabled": self.fns.enabled, "disabled": disabled});
        let _ = std::fs::write(self.datapack_settings_path(), json.to_string());
    }
    pub(super) fn sync_function_registries(&mut self, stack: &PackStack) {
        self.sync_schedule_registry();
        self.sync_enchantment_registries();
        let reg = &mut self.ui.registries;
        reg.functions = self.fns.store.functions.keys().cloned().collect();
        reg.function_tags = self.fns.store.function_tags.keys().cloned().collect();
        reg.predicates = self.fns.store.predicates.keys().cloned().collect();
        reg.item_modifiers = self.fns.store.item_modifiers.keys().cloned().collect();
        let sources = reg
            .by_registry
            .entry("minecraft:slot_source".into())
            .or_default();
        sources.ids = self.fns.store.slot_sources.keys().cloned().collect();
        sources.tags = self
            .fns
            .store
            .slot_source_tags
            .keys()
            .filter(|id| self.fns.store.slot_source_tag(id).is_ok())
            .cloned()
            .collect();

        reg.datapacks_enabled = std::iter::once("vanilla".to_owned())
            .chain(self.fns.enabled.iter().cloned())
            .collect();
        reg.datapacks_disabled = self
            .fns
            .packs
            .iter()
            .filter(|p| !self.fns.enabled.contains(&p.id))
            .map(|p| p.id.clone())
            .collect();
        // A pack's worldgen ids join the completion registries
        // (`command-registries.json` lists only the game's own), and so do
        // its worldgen tag ids for the `#tag` completions. The packs are the
        // ones the world's worldgen is built from.
        let enabled: Vec<_> = stack.enabled_packs().collect();
        let (overrides, _) = horizon_client::datapack::worldgen_overrides(&enabled, |_| true);
        for (bundle, registry) in [
            ("biomes", "minecraft:worldgen/biome"),
            ("structures", "minecraft:worldgen/structure"),
            ("structure_sets", "minecraft:worldgen/structure_set"),
            ("template_pools", "minecraft:worldgen/template_pool"),
            ("processor_lists", "minecraft:worldgen/processor_list"),
        ] {
            let entry = reg.by_registry.entry(registry.to_owned()).or_default();
            for (id, _) in overrides.entries(bundle) {
                if !entry.ids.contains(&id.to_owned()) {
                    entry.ids.push(id.to_owned());
                }
            }
            entry.ids.sort();
        }
        let entry = reg
            .by_registry
            .entry("minecraft:worldgen/biome".to_owned())
            .or_default();
        for (id, _, _) in overrides.tags("biome_tags") {
            if !entry.tags.contains(&id.to_owned()) {
                entry.tags.push(id.to_owned());
            }
        }
        entry.tags.sort();
        let entry = reg
            .by_registry
            .entry("minecraft:worldgen/structure".to_owned())
            .or_default();
        for (id, _, _) in overrides.tags("structure_tags") {
            if !entry.tags.contains(&id.to_owned()) {
                entry.tags.push(id.to_owned());
            }
        }
        entry.tags.sort();
    }

    fn sync_schedule_registry(&mut self) {
        self.ui.registries.schedules = self.fns.schedule.event_ids().map(str::to_owned).collect();
    }

    // ---- scheduled events ------------------------------------------------------

    fn schedule_path(&self) -> std::path::PathBuf {
        self.world_root.join("data/minecraft/scheduled_events.dat")
    }
    fn load_schedule(&mut self) {
        let Some(root) = save::read_dat(&self.schedule_path()) else {
            return;
        };
        let Some(Tag::List(events)) = root.get("data").and_then(|d| d.get("events")) else {
            return;
        };
        for e in events {
            let (Some(Tag::Long(time)), Some(Tag::String(id)), Some(cb)) =
                (e.get("trigger_time"), e.get("id"), e.get("callback"))
            else {
                continue;
            };
            let _ = cb;
            self.fns.schedule.schedule(&id.to_string_lossy(), *time);
        }
    }
    pub(super) fn save_schedule(&self) {
        if !self.fns.loaded || self.remote.is_some() {
            return;
        }
        if self.fns.schedule.is_empty() && !self.schedule_path().exists() {
            return;
        }
        let list = self
            .fns
            .schedule
            .iter()
            .map(|(id, time, _)| {
                let (kind, name) = match id.strip_prefix('#') {
                    Some(tag) => ("minecraft:function_tag", tag),
                    None => ("minecraft:function", id),
                };
                Tag::compound([
                    ("trigger_time", Tag::Long(time)),
                    ("id", Tag::String(id.into())),
                    (
                        "callback",
                        Tag::compound([
                            ("type", Tag::String(kind.into())),
                            ("id", Tag::String(name.into())),
                        ]),
                    ),
                ])
            })
            .collect();
        let _ = save::write_dat(
            &self.schedule_path(),
            Tag::compound([
                ("data", Tag::compound([("events", Tag::List(list))])),
                ("DataVersion", Tag::Int(horizon_world::DATA_VERSION)),
            ]),
        );
    }

    // ---- ticking -----------------------------------------------------------------

    /// `ServerFunctionManager.tick`: the `#minecraft:load` functions after a
    /// reload, then the `#minecraft:tick` ones, before the levels tick (and
    /// before the game time moves on).
    pub(super) fn tick_functions(&mut self) {
        if self.remote.is_some() {
            return;
        }
        self.exec = ExecState::default();
        let source = self.server_source();
        if self.fns.load_pending {
            self.fns.load_pending = false;
            for f in self.fns.store.tag_functions("minecraft:load") {
                self.run_function_by_id(&f, None, source);
            }
        }
        for f in self.fns.ticking().iter() {
            self.run_function_by_id(f, None, source);
        }
    }
    /// `ServerLevel.tickTime`'s `getScheduledEvents().tick`: the scheduled
    /// functions due at the game time this tick has just reached.
    pub(super) fn run_scheduled_functions(&mut self) {
        self.ensure_datapacks();
        if self.remote.is_some() {
            return;
        }
        self.exec = ExecState::default();
        let now = self.world.game_time;
        if !self.fns.schedule.has_due(now) {
            return;
        }
        let source = self.server_source();
        while let Some(id) = self.fns.schedule.pop_due(now) {
            match id.strip_prefix('#') {
                Some(tag) => {
                    for f in self.fns.store.tag_functions(tag) {
                        self.run_function_by_id(&f, None, source);
                    }
                }
                None => self.run_function_by_id(&id, None, source),
            }
        }
    }
    fn run_function_by_id(&mut self, id: &str, args: Option<&Tag>, source: Source) {
        self.exec.commands = 0;
        if let Some(f) = self.fns.store.functions.get(id).cloned() {
            // `ServerFunctionManager.execute` logs a function that failed to
            // instantiate or run; its lines' own failures stay silent.
            if let Err(e) = self.run_function(&f, args, source) {
                log::warn!(
                    "Horizon: failed to run function {id}: {}",
                    e.message.plain()
                );
            }
        }
    }

    /// The function branch of advancement rewards: resolve the optional function
    /// and execute it as the rewarded player, with suppressed output and GAMEMASTER permission.
    pub(super) fn run_advancement_reward_function(&mut self, id: &str) {
        self.ensure_datapacks();
        let Some(function) = self.fns.store.functions.get(id).cloned() else {
            return;
        };
        let Some(pos) = self.target_position(Target::Player) else {
            return;
        };
        // createCommandSourceStack belongs to the player, not an enclosing
        // execute's position, rotation, output sink or store callback.
        let source = Source {
            pos,
            rot: self.target_rotation(Target::Player),
            silent: true,
            ..self.player_source()
        };
        // The existing runner applies this level to nested function calls too.
        let permission = self
            .fns
            .permission
            .replace(horizon_client::command::vanilla::GAMEMASTERS);
        let callback = self.exec.callback.take();
        let result = self.run_function(&function, None, source);
        self.exec.callback = callback;
        self.fns.permission = permission;
        if let Err(error) = result {
            log::warn!(
                "Horizon: failed to run advancement reward function {id}: {}",
                error.message.plain()
            );
        }
    }

    // ---- running -----------------------------------------------------------------

    /// Run one function with `source`: its commands in order, until a `return`.
    pub(in crate::game) fn run_function(
        &mut self,
        f: &Function,
        args: Option<&Tag>,
        source: Source,
    ) -> R<Outcome> {
        let failure = |key: &str, a: &[String]| {
            let args: Vec<&dyn std::fmt::Display> =
                a.iter().map(|s| s as &dyn std::fmt::Display).collect();
            err(
                "commands.function.instantiationFailure",
                &[&f.id, &horizon_client::text::Text::tr(key, &args).plain()],
            )
        };
        let lines = f.instantiate(args).map_err(|(key, a)| failure(&key, &a))?;
        if let Err((key, a)) = self.parse_macro_lines(f, &lines) {
            return Err(failure(&key, &a));
        }
        // `CallFunction.execute` queues the body one frame deeper with no depth
        // limit; vanilla only stops it at the command quota
        // (`ExecutionContext.runCommandQueue`). Here each call is a native
        // frame, so `max_command_sequence_length` (up to `i32::MAX`) alone
        // could overflow the guest stack. One level (`run_function`,
        // `execute_line`, `run_chain` and the `function` command) measured
        // about 9.7 KiB in a debug build; at a 16 KiB budget the guest stack
        // holds 8192 levels. A deeper call returns `NoReturn` and its body does
        // not run.
        const FUNCTION_CALL_STACK_BYTES: usize = 16 * 1024;
        const MAX_FUNCTION_DEPTH: usize =
            horizon_guest_stack::GUEST_STACK_BYTES / FUNCTION_CALL_STACK_BYTES;
        if self.exec.functions.len() >= MAX_FUNCTION_DEPTH {
            return Ok(Outcome::NoReturn);
        }
        self.exec.functions.push(f.id.clone());
        let outer = self.exec.returned.take();
        let level = std::mem::replace(&mut self.ui.registries.permission, self.fns.command_level());
        let inner = Source {
            silent: true,
            store: None,
            ..source
        };
        for line in lines {
            let _ = self.execute_line(&line, inner);
            if self.exec.returned.is_some() {
                break;
            }
            if self.exec.commands
                > self
                    .ui
                    .rules
                    .int_at(horizon_client::gamerules::vanilla::MAX_COMMAND_SEQUENCE_LENGTH)
                    .max(1) as u32
            {
                break;
            }
        }
        self.ui.registries.permission = level;
        let returned = std::mem::replace(&mut self.exec.returned, outer);
        self.exec.functions.pop();
        Ok(match returned {
            None => Outcome::NoReturn,
            Some(Some(v)) => Outcome::Value(v),
            Some(None) => Outcome::Fail,
        })
    }
    /// `MacroFunction.MacroEntry.instantiate`: a `$` line is parsed only after
    /// substitution, at the function compilation permission
    /// (`CommandFunction.fromLines`' `compilationContext`), and a line that
    /// does not parse fails the whole call before any of its lines run.
    fn parse_macro_lines(
        &mut self,
        f: &Function,
        lines: &[String],
    ) -> Result<(), (String, Vec<String>)> {
        if !f.is_macro() {
            return Ok(());
        }
        let level = std::mem::replace(&mut self.ui.registries.permission, self.fns.command_level());
        let d = self.function_dispatcher();
        let mut out = Ok(());
        for (line, entry) in lines.iter().zip(&f.lines) {
            if matches!(entry, datapack::FunctionLine::Macro(_))
                && let Err(error) = d.parse(line, &self.ui.registries).executable()
            {
                out = Err((
                    "commands.function.error.parse".into(),
                    vec![f.id.clone(), line.clone(), error.message.plain()],
                ));
                break;
            }
        }
        self.ui.registries.permission = level;
        out
    }
    /// The tree every function line is checked against, a plain line at load and a macro line
    /// after substitution: the session's (live rules, enabled features and the mods' commands,
    /// registered before functions load), as the server's own dispatcher compiles functions.
    fn function_dispatcher(&self) -> Arc<horizon_client::command::Dispatcher> {
        self.ui.dispatcher.0.clone()
    }
    /// The functions a `FunctionArgument` names: a function or a tag.
    pub(in crate::game) fn functions_named(&mut self, name: &str) -> R<Vec<Function>> {
        match name.strip_prefix('#') {
            // ServerFunctionLibrary.getTag: an unknown tag is empty.
            Some(tag) => {
                if !self.fns.store.function_tags.contains_key(tag) {
                    return Ok(Vec::new());
                }
                Ok(self
                    .fns
                    .store
                    .tag_functions(tag)
                    .iter()
                    .filter_map(|id| self.fns.store.functions.get(id).cloned())
                    .collect())
            }
            None => self
                .fns
                .store
                .functions
                .get(name)
                .cloned()
                .map(|f| vec![f])
                .ok_or_else(|| err("arguments.function.unknown", &[&name])),
        }
    }
    /// `if function`: what each function returns (None if it did not).
    pub(in crate::game) fn call_function_ref(
        &mut self,
        name: &str,
        args: Option<&Tag>,
    ) -> R<Vec<Option<i32>>> {
        let functions = self.functions_named(name)?;
        let source = self.command_source.unwrap_or_else(|| self.player_source());
        let mut out = Vec::new();
        for f in functions {
            let result = match self.run_function(&f, args, source)? {
                Outcome::NoReturn => None,
                Outcome::Value(v) => Some(v),
                Outcome::Fail => Some(0),
            };
            out.push(result);
            // `ExecuteCommand.addIsolatedCall` queues the tag's functions with
            // `returnParentFrame`: a `return` (value or fail) runs
            // `Frame.discard` on the isolated frame, so the tag's remaining
            // functions never start.
            if result.is_some() {
                break;
            }
        }
        Ok(out)
    }

    // ---- commands ------------------------------------------------------------------

    /// `FunctionCommand.decorateOutputIfNeeded`: consume only this invocation's
    /// prepared call before its body can invoke another function.
    pub(super) fn cmd_function(&mut self, ctx: &Context) -> R<i32> {
        let source = self.command_source.unwrap_or_else(|| self.player_source());
        let call = if self
            .exec
            .prepared_function
            .as_ref()
            .is_some_and(|p| p.matches(ctx, source))
        {
            std::sync::Arc::unwrap_or_clone(self.exec.prepared_function.take().unwrap().call)
        } else {
            let Some(call) = self.prepare_function_call(ctx)? else {
                return Ok(0);
            };
            self.start_function_call(&call.functions);
            call
        };
        self.execute_function_call(call)
    }
    /// `FunctionCommand.getArgumentTag`: retain the existing resolution and argument validation.
    fn prepare_function_call(&mut self, ctx: &Context) -> R<Option<FunctionCall>> {
        let Some(Arg::Resource(name)) = ctx.get("name").cloned() else {
            return Ok(None);
        };
        let functions = self.functions_named(&name)?;
        if functions.is_empty() {
            let id = name.trim_start_matches('#');
            return Err(err("commands.function.scheduled.no_functions", &[&id]));
        }
        let args = if ctx.has("with") {
            let r = self.data_ref_named(ctx, 0, "source")?;
            let data = self.data_of(&r)?;
            let tag = match ctx.get("path") {
                Some(Arg::Str(p)) => {
                    let path = horizon_client::nbt_path::NbtPath::parse(p)
                        .map_err(horizon_client::data_cmd::path_error)?;
                    horizon_client::data_cmd::single_tag(&path, &data)?
                }
                _ => data,
            };
            if !matches!(tag, Tag::Compound(_)) {
                // FunctionCommand.getArgumentTag uses TagType.getName, not the tag's value.
                let names = [
                    "END", "BYTE", "SHORT", "INT", "LONG", "FLOAT", "DOUBLE", "BYTE[]", "STRING",
                    "LIST", "COMPOUND", "INT[]", "LONG[]",
                ];
                return Err(err(
                    "commands.function.error.argument_not_compound",
                    &[&names[usize::from(tag.id())]],
                ));
            }
            Some(tag)
        } else if let Some(Arg::Str(text)) = ctx.get("arguments") {
            Some(
                horizon_core::nbt::parse_snbt(text)
                    .map_err(|e| err("argument.nbt.invalid", &[&e]))?
                    .0,
            )
        } else {
            None
        };
        Ok(Some(FunctionCall { functions, args }))
    }
    /// `FunctionCommand.FunctionCustomExecutor.runGuarded`: send the existing start reply.
    fn start_function_call(&mut self, functions: &[Function]) {
        let message = if functions.len() == 1 {
            Text::translate(
                "commands.function.scheduled.single",
                &[Text::literal(functions[0].id.clone())],
            )
        } else {
            Text::translate(
                "commands.function.scheduled.multiple",
                &[horizon_client::scoreboard_cmd::format_list(
                    functions
                        .iter()
                        .map(|f| Text::literal(f.id.clone()))
                        .collect(),
                )],
            )
        };
        self.feedback(message);
    }
    /// `FunctionCommand.decorateOutputIfNeeded`: retain body, result and callback delivery.
    fn execute_function_call(&mut self, call: FunctionCall) -> R<i32> {
        let FunctionCall { functions, args } = call;
        let source = self.command_source.unwrap_or_else(|| self.player_source());
        let mut sum: i32 = 0;
        let mut any = false;
        let mut failed = false;
        for f in functions {
            match self.run_function(&f, args.as_ref(), source)? {
                Outcome::NoReturn => {}
                Outcome::Value(v) => {
                    any = true;
                    sum = sum.wrapping_add(v);
                    let message = Text::translate(
                        "commands.function.result",
                        &[Text::literal(f.id.clone()), Text::literal(v.to_string())],
                    );
                    self.feedback(message);
                }
                Outcome::Fail => {
                    any = true;
                    failed = true;
                    self.feedback(Text::translate(
                        "commands.function.result",
                        &[Text::literal(f.id.clone()), Text::literal("0")],
                    ));
                }
            }
        }
        self.exec.callback = Some(if failed && sum == 0 {
            Some((false, 0))
        } else if any {
            Some((true, sum))
        } else {
            None
        });
        Ok(sum)
    }
    /// `FunctionCommand.queueFunctionsNoReturn`: starts are emitted while the
    /// eligible direct plain-function calls are prepared, before their bodies.
    pub(in crate::game) fn prepare_function_batch(
        &mut self,
        ctx: &Context,
        sources: &[Source],
    ) -> Option<Vec<PreparedFunctionCall>> {
        if !self.fns.loaded
            || sources.len() < 2
            || !self.exec.functions.is_empty()
            || self.exec.prepared_function.is_some()
            || sources.iter().any(|s| s.silent)
            || ctx.has("with")
            || ctx.get("arguments").is_some()
        {
            return None;
        }
        let Some(Arg::Resource(name)) = ctx.get("name") else {
            return None;
        };
        if name.starts_with('#') || self.fns.store.functions.get(name)?.is_macro() {
            return None;
        }
        let limit = self
            .ui
            .rules
            .int_at(horizon_client::gamerules::vanilla::MAX_COMMAND_SEQUENCE_LENGTH)
            .max(1) as u32;
        if sources.len() > limit.saturating_sub(self.exec.commands) as usize {
            return None;
        }
        // No start or slot is published until the existing validation succeeds.
        let call = self
            .with_source(sources[0], |g| g.prepare_function_call(ctx))
            .ok()??;
        let call = std::sync::Arc::new(call);
        let tasks: Vec<_> = sources
            .iter()
            .map(|&source| PreparedFunctionCall {
                invocation: ctx as *const Context as usize,
                source,
                call: call.clone(),
            })
            .collect();
        for task in &tasks {
            self.with_source(task.source, |g| g.start_function_call(&task.call.functions));
        }
        Some(tasks)
    }
    /// `return <value>` and `return fail` (`return run` is a chain).
    pub(super) fn cmd_return(&mut self, id: &str, ctx: &Context) -> R<i32> {
        if id == "return.fail" {
            self.finish_return(None);
            self.exec.callback = Some(Some((false, 0)));
            return Ok(0);
        }
        let value = match ctx.get("value") {
            Some(Arg::Int(v)) => *v,
            _ => 0,
        };
        self.finish_return(Some(value));
        Ok(value)
    }
    pub(super) fn cmd_schedule(&mut self, id: &str, ctx: &Context) -> R<i32> {
        if id == "schedule.clear" {
            let Some(Arg::Resource(name)) = ctx.get("function").cloned() else {
                return Ok(0);
            };
            let count = self.fns.schedule.remove(&name);
            if count == 0 {
                return Err(err("commands.schedule.cleared.failure", &[&name]));
            }
            self.feedback(Text::translate(
                "commands.schedule.cleared.success",
                &[Text::literal(count.to_string()), Text::literal(name)],
            ));
            self.sync_schedule_registry();
            return Ok(count as i32);
        }
        let Some(Arg::Resource(name)) = ctx.get("function").cloned() else {
            return Ok(0);
        };
        let time = match ctx.get("time") {
            Some(Arg::Int(t)) => *t,
            _ => 0,
        };
        if time == 0 {
            return Err(err("commands.schedule.same_tick", &[]));
        }
        let replace = !ctx.has("append");
        let tick_time = self.world.game_time + i64::from(time);
        let schedule_id = match name.strip_prefix('#') {
            // An unknown tag is empty, and scheduling it is allowed.
            Some(_) => name.clone(),
            None => {
                let Some(f) = self.fns.store.functions.get(&name) else {
                    return Err(err("arguments.function.unknown", &[&name]));
                };
                if f.is_macro() {
                    return Err(err("commands.schedule.macro", &[]));
                }
                name.clone()
            }
        };
        if replace {
            self.fns.schedule.remove(&schedule_id);
        }
        self.fns.schedule.schedule(&schedule_id, tick_time);
        let key = if name.starts_with('#') {
            "commands.schedule.created.tag"
        } else {
            "commands.schedule.created.function"
        };
        self.feedback(Text::translate(
            key,
            &[
                Text::literal(name.trim_start_matches('#').to_owned()),
                Text::literal(time.to_string()),
                Text::literal(tick_time.to_string()),
            ],
        ));
        self.sync_schedule_registry();
        Ok((tick_time.rem_euclid(i64::from(i32::MAX))) as i32)
    }
    /// ReloadCommand: the message, then the (asynchronous) reload; returns 0.
    pub(super) fn cmd_reload(&mut self) -> R<i32> {
        self.feedback(Text::translate("commands.reload.success", &[]));
        self.reload_datapacks(true, &self.level.enabled_features.clone())
            .map_err(Self::reload_failure)?;
        Ok(0)
    }
    /// `PackLocationInfo.createChatLink`: the id decorated with its source
    /// (`pack.nameAndSource`, grey) in brackets, green when enabled.
    fn pack_link(&self, id: &str, enabled: bool) -> Text {
        let hint = if enabled { "disable" } else { "enable" };
        let style = text::Style {
            color: Some(if enabled { text::GREEN } else { text::RED }),
            click: Some(text::ClickEvent::SuggestCommand(format!(
                "/datapack {hint} \"{id}\""
            ))),
            ..text::Style::default()
        };
        let description = self
            .fns
            .packs
            .iter()
            .find(|p| p.id == id)
            .map_or_else(|| "Default data pack".to_owned(), |p| p.description());
        let style = text::Style {
            hover: Some(std::sync::Arc::new(Text::literal(format!(
                "{id}\n{description}"
            )))),
            ..style
        };
        let source = if id == "vanilla" {
            "pack.source.builtin"
        } else if self
            .fns
            .packs
            .iter()
            .any(|pack| pack.id == id && pack.is_feature())
        {
            "pack.source.feature"
        } else if self
            .fns
            .packs
            .iter()
            .find(|pack| pack.id == id)
            .and_then(|pack| pack.selection.as_ref())
            .is_some_and(|info| info.source == horizon_client::pack_screen::Source::BuiltIn)
        {
            "pack.source.builtin"
        } else {
            "pack.source.world"
        };
        let name = Text::translate(
            "pack.nameAndSource",
            &[Text::literal(id), Text::translate(source, &[])],
        )
        .with_color(text::GRAY);
        bracketed(name).with_style(&style)
    }
    /// The selected packs, lowest priority first.
    fn selected_packs(&self) -> Vec<String> {
        let vanilla = (!self.cmds.vanilla_disabled).then(|| "vanilla".to_owned());
        vanilla
            .into_iter()
            .chain(self.fns.enabled.iter().cloned())
            .collect()
    }
    /// `FileUtil.isPathPartPortable`: no trailing dot and no Windows device
    /// name (CON, PRN, AUX, NUL, COM and LPT with a digit from 1 to 9).
    fn is_portable_name(name: &str) -> bool {
        let stem = name.split('.').next().unwrap_or_default();
        let device = match stem.len() {
            3 => matches!(stem, "com" | "con" | "prn" | "aux" | "nul"),
            4 => matches!(&stem[..3], "com" | "lpt") && matches!(stem.as_bytes()[3], b'1'..=b'9'),
            _ => false,
        };
        !device && !name.ends_with('.')
    }
    /// `DataPackCommand.createPack`: a pack folder with its `data` folder and a
    /// `pack.mcmeta` in the world's datapacks folder.
    fn create_pack(&mut self, ctx: &Context) -> R<i32> {
        let id = match ctx.get("id") {
            Some(Arg::Str(s)) => s.clone(),
            _ => String::new(),
        };
        let description = self.component_arg(ctx, "description")?;
        // FileUtil.isValidPathSegment: lowercase letters, digits, '-', '.' and '_'.
        let valid = !id.is_empty()
            && id != "."
            && id != ".."
            && id
                .chars()
                .all(|c| matches!(c, 'a'..='z' | '0'..='9' | '-' | '.' | '_'));
        if !valid {
            return Err(err("commands.datapack.create.invalid_name", &[&id]));
        }
        if !Self::is_portable_name(&id) {
            return Err(err("commands.datapack.create.invalid_full_name", &[&id]));
        }
        // Without a world there is no datapacks folder to write to.
        if self.world_root.as_os_str().is_empty() {
            return Err(err("commands.datapack.create.io_failure", &[&id]));
        }
        let datapacks = self.world_root.join("datapacks");
        let pack = datapacks.join(&id);
        if pack.exists() {
            return Err(err("commands.datapack.create.already_exists", &[&id]));
        }
        // The data pack version (SharedConstants), written as a bare major
        // number for both bounds, as vanilla does.
        let pack_format = horizon_core::version::DATA_PACK_FORMAT.0;
        let mcmeta = serde_json::json!({
            "pack": {
                "description": description.component(),
                "min_format": pack_format,
                "max_format": pack_format,
            }
        });
        let written = std::fs::create_dir_all(&datapacks)
            .and_then(|()| std::fs::create_dir(&pack))
            .and_then(|()| std::fs::create_dir(pack.join("data")))
            .and_then(|()| {
                std::fs::write(
                    pack.join("pack.mcmeta"),
                    serde_json::to_string_pretty(&mcmeta).unwrap_or_default(),
                )
            });
        if written.is_err() {
            return Err(err("commands.datapack.create.io_failure", &[&id]));
        }
        self.feedback(Text::translate(
            "commands.datapack.create.success",
            &[Text::literal(id)],
        ));
        Ok(1)
    }
    fn missing_pack_features(&self, id: &str) -> Vec<String> {
        self.fns
            .packs
            .iter()
            .find(|pack| pack.id == id)
            .map(|pack| {
                pack.features()
                    .into_iter()
                    .filter(|flag| !self.level.enabled_features.contains(flag))
                    .collect()
            })
            .unwrap_or_default()
    }
    pub(super) fn cmd_datapack(&mut self, id: &str, ctx: &Context) -> R<i32> {
        let name = match ctx.get("name") {
            Some(Arg::Str(n)) => Some(n.clone()),
            _ => None,
        };
        let selected = self.selected_packs();
        let previous_enabled = self.fns.enabled.clone();
        let previous_vanilla_disabled = self.cmds.vanilla_disabled;
        // `DataPackCommand.listAvailablePacks`: a feature pack the world's
        // features do not cover is not available.
        let available: Vec<String> = std::iter::once("vanilla".to_owned())
            .chain(self.fns.packs.iter().map(|p| p.id.clone()))
            .filter(|p| !selected.contains(p))
            .filter(|p| self.missing_pack_features(p).is_empty())
            .collect();
        let known = |g: &Self, n: &str| n == "vanilla" || g.fns.packs.iter().any(|p| p.id == n);
        match id {
            "datapack.create" => self.create_pack(ctx),
            "datapack.list" => {
                let want_enabled = ctx.has("enabled") || (!ctx.has("available"));
                let want_available = ctx.has("available") || (!ctx.has("enabled"));
                let mut total = 0;
                if want_enabled {
                    if selected.is_empty() {
                        self.feedback(Text::translate("commands.datapack.list.enabled.none", &[]));
                    } else {
                        let links: Vec<Text> =
                            selected.iter().map(|p| self.pack_link(p, true)).collect();
                        total += links.len();
                        self.feedback(Text::translate(
                            "commands.datapack.list.enabled.success",
                            &[
                                Text::literal(links.len().to_string()),
                                horizon_client::scoreboard_cmd::format_list(links),
                            ],
                        ));
                    }
                }
                if want_available {
                    if available.is_empty() {
                        self.feedback(Text::translate(
                            "commands.datapack.list.available.none",
                            &[],
                        ));
                    } else {
                        let links: Vec<Text> =
                            available.iter().map(|p| self.pack_link(p, false)).collect();
                        total += links.len();
                        self.feedback(Text::translate(
                            "commands.datapack.list.available.success",
                            &[
                                Text::literal(links.len().to_string()),
                                horizon_client::scoreboard_cmd::format_list(links),
                            ],
                        ));
                    }
                }
                Ok(total as i32)
            }
            "datapack.enable" => {
                let name = name.unwrap_or_default();
                if !known(self, &name) {
                    return Err(err("commands.datapack.unknown", &[&name]));
                }
                if selected.contains(&name) {
                    return Err(err("commands.datapack.enable.failed", &[&name]));
                }
                let missing = self.missing_pack_features(&name);
                if !missing.is_empty() {
                    // `DataPackCommand`: the pack's requested features must
                    // be a subset of the world's enabled ones.
                    return Err(err(
                        "commands.datapack.enable.failed.no_flags",
                        &[&name, &missing.join(", ")],
                    ));
                }
                if name == "vanilla" {
                    self.cmds.vanilla_disabled = false;
                } else {
                    let existing = match ctx.get("existing") {
                        Some(Arg::Str(e)) => Some(e.clone()),
                        _ => None,
                    };
                    let position = if ctx.has("first") {
                        0
                    } else if let Some(e) = &existing {
                        let Some(i) = self.fns.enabled.iter().position(|p| p == e) else {
                            return Err(err("commands.datapack.unknown", &[e]));
                        };
                        if ctx.has("before") { i } else { i + 1 }
                    } else if !ctx.has("last")
                        && self
                            .fns
                            .packs
                            .iter()
                            .find(|pack| pack.id == name)
                            .and_then(|pack| pack.selection.as_ref())
                            .is_some_and(|info| {
                                info.position == horizon_client::packs::Position::Bottom
                            })
                    {
                        0
                    } else {
                        self.fns.enabled.len()
                    };
                    self.fns.enabled.insert(position, name.clone());
                }
                self.feedback(Text::translate(
                    "commands.datapack.modify.enable",
                    &[self.pack_link(&name, true)],
                ));
                self.apply_pack_change(previous_enabled, previous_vanilla_disabled)?;
                Ok(self.selected_packs().len() as i32)
            }
            _ => {
                let name = name.unwrap_or_default();
                if !known(self, &name) {
                    return Err(err("commands.datapack.unknown", &[&name]));
                }
                if !selected.contains(&name) {
                    return Err(err("commands.datapack.disable.failed", &[&name]));
                }
                if self
                    .fns
                    .packs
                    .iter()
                    .find(|pack| pack.id == name)
                    .and_then(|pack| pack.selection.as_ref())
                    .is_some_and(|info| info.required)
                {
                    return Err(err("horizon.datapack.required", &[&name]));
                }
                if self
                    .fns
                    .packs
                    .iter()
                    .any(|pack| pack.id == name && pack.is_feature() && !pack.features().is_empty())
                {
                    // `DataPackCommand`'s ERROR_CANNOT_DISABLE_FEATURE: the
                    // flag stays on for the world's life.
                    return Err(err("commands.datapack.disable.failed.feature", &[&name]));
                }
                let missing = self.missing_pack_features(&name);
                if !missing.is_empty() {
                    return Err(err(
                        "commands.datapack.enable.failed.no_flags",
                        &[&name, &missing.join(", ")],
                    ));
                }
                if name == "vanilla" {
                    self.cmds.vanilla_disabled = true;
                } else {
                    self.fns.enabled.retain(|p| p != &name);
                }
                self.feedback(Text::translate(
                    "commands.datapack.modify.disable",
                    &[self.pack_link(&name, true)],
                ));
                self.apply_pack_change(previous_enabled, previous_vanilla_disabled)?;
                Ok(self.selected_packs().len() as i32)
            }
        }
    }
    /// `ReloadCommand.reloadPacks`: no message of its own. It reloads the
    /// server's data as `/reload` does (`reload_datapacks`), the content
    /// tables with the functions.
    fn apply_pack_change(
        &mut self,
        previous_enabled: Vec<String>,
        previous_vanilla_disabled: bool,
    ) -> R<()> {
        // One resolve for the store and the tables, as `/reload`'s is: the
        // timers already in memory stay, and none come back from disk
        // (`ServerFunctionManager` keeps its queue over a pack change).
        let additional = super::pack_finders::data_packs(&self.mods);
        let mut stack = pack_stack(
            &self.world_root,
            &self.options.resources,
            &self.pack.data_source,
            &self.pack.data_changes,
            self.cmds.vanilla_disabled,
            &self.level.enabled_features,
            &additional,
        );
        stack.enabled =
            datapack::selected_ids(stack.packs.iter().map(Arc::as_ref), &self.fns.enabled);
        if let Err(error) = stack.validate() {
            log::error!("Failed to execute reload");
            self.fns.enabled = previous_enabled;
            self.cmds.vanilla_disabled = previous_vanilla_disabled;
            return Err(Self::reload_failure(error));
        }
        let prepared = match self.prepare_pack_condition_reload(&stack) {
            Ok(prepared) => prepared,
            Err(error) => {
                self.fns.enabled = previous_enabled;
                self.cmds.vanilla_disabled = previous_vanilla_disabled;
                return Err(Self::reload_failure(error));
            }
        };
        let root = self.options.resources.clone();
        let context = match self.prepare_loop_context(&root) {
            Ok(context) => context,
            Err(error) => {
                self.fns.enabled = previous_enabled;
                self.cmds.vanilla_disabled = previous_vanilla_disabled;
                return Err(Self::reload_failure(ReloadStageError::DataSource(
                    error.to_string(),
                )));
            }
        };
        let prepared = self.apply_server_reload_callbacks(prepared);
        let world = match self.prepare_world_reload(&stack, &root) {
            Ok(world) => world,
            Err(error) => {
                self.fns.enabled = previous_enabled;
                self.cmds.vanilla_disabled = previous_vanilla_disabled;
                return Err(Self::reload_failure(ReloadStageError::DataSource(
                    error.to_string(),
                )));
            }
        };
        self.install_loop_context(context);
        self.fns.packs = stack.packs.clone();
        self.fns.enabled = stack.enabled.clone();
        self.pack.additional_data = additional.into();
        self.save_datapack_settings();
        self.fns.load_pending = true;
        self.install_world_tables(world);
        self.build_native_commands(&self.level.enabled_features.clone());
        self.apply_server_reload(prepared, &stack);
        self.run_native_advancement_grants();
        Ok(())
    }

    fn reload_failure(error: ReloadStageError) -> horizon_client::command::CommandError {
        log::warn!("Horizon: {error}");
        horizon_client::command::CommandError::new(
            Text::translate("commands.reload.failure", &[])
                .append(Text::literal(format!("\n{error}"))),
        )
    }

    // ---- predicates -------------------------------------------------------------------

    /// `ResourceOrIdArgument.getLootPredicate`: accept the inline or named
    /// predicate, then test it with the existing source entity and origin.
    pub(in crate::game) fn check_predicate(&mut self, id: &str) -> R<bool> {
        self.ensure_datapacks();
        // ResourceOrIdArgument retains either an inline value or a named id.
        // Both use the same evaluator and command-source context below.
        let json = if id.starts_with('{') {
            let (tag, _) = horizon_core::nbt::parse_snbt(id)
                .map_err(|e| err("argument.nbt.invalid", &[&e]))?;
            horizon_client::scoreboard::tag_to_json(&tag)
        } else {
            self.fns.store.predicates.get(id).cloned().ok_or_else(|| {
                let id = if id.contains(':') {
                    id.to_string()
                } else {
                    format!("minecraft:{id}")
                };
                err(
                    "argument.resource_or_id.no_such_element",
                    &[&id, &"minecraft:predicate"],
                )
            })?
        };
        let source = self.command_source.unwrap_or_else(|| self.player_source());
        let view = source.entity.map(|t| {
            let scores = self.holder_name(t).map(|holder| {
                self.score
                    .board
                    .holder_scores(&holder)
                    .into_iter()
                    .map(|(objective, value)| (objective.name.clone(), value))
                    .collect()
            });
            let mut view = self.entity_view_asked(t, &json);
            view.scores = scores;
            view
        });
        Ok(self.command_conditions_hold(&json, view.as_ref(), source.pos))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Two packs override the same recipe: the later one in the selected
    /// (`datapacks.json`) order wins, not the later one alphabetically.
    #[test]
    fn content_overlay_follows_enabled_order() {
        for order in [["file/a", "file/b"], ["file/b", "file/a"]] {
            let dir = std::env::temp_dir().join(format!(
                "horizon-overlay-{}-{}",
                std::process::id(),
                order[0].replace('/', "_")
            ));
            let _ = std::fs::remove_dir_all(&dir);
            for name in ["a", "b"] {
                let pack = dir.join("datapacks").join(name);
                std::fs::create_dir_all(pack.join("data/x/recipe")).unwrap();
                std::fs::write(
                    pack.join("pack.mcmeta"),
                    r#"{"pack":{"description":"fixture"}}"#,
                )
                .unwrap();
                std::fs::write(pack.join("data/x/recipe/r.json"), name).unwrap();
            }
            let json = serde_json::json!({"enabled": order, "disabled": []});
            std::fs::write(dir.join("datapacks.json"), json.to_string()).unwrap();
            let stack = pack_stack(
                &dir,
                std::path::Path::new(""),
                &Default::default(),
                &Default::default(),
                true,
                &[],
                &[],
            );
            let files = content_overlay(&stack);
            let (_, versions) = files.iter().find(|(id, _)| id == "recipe/x:r").unwrap();
            let last = versions.last().unwrap();
            assert_eq!(
                last.as_slice(),
                order[1].trim_start_matches("file/").as_bytes()
            );
            let _ = std::fs::remove_dir_all(&dir);
        }
    }

    /// What a native mod contributes (`native_data_pack_files`) joins the load
    /// the tables are built from, a world's first open and `/reload` alike
    /// (`Game::stage_world_tables` is both), and sits below the world's own
    /// packs. Each load asks again, so it is the current contribution that
    /// counts.
    #[test]
    fn contributed_files_join_the_load_below_the_worlds_packs() {
        let dir = std::env::temp_dir().join(format!("horizon-contributed-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let pack = dir.join("datapacks").join("pack");
        std::fs::create_dir_all(pack.join("data/pkg/tags/item")).unwrap();
        std::fs::write(
            pack.join("pack.mcmeta"),
            r#"{"pack":{"description":"fixture"}}"#,
        )
        .unwrap();
        std::fs::write(
            pack.join("data/pkg/tags/item/both.json"),
            r#"{"replace": true, "values": ["pkg:from_pack"]}"#,
        )
        .unwrap();
        let settings = serde_json::json!({"enabled": ["file/pack"], "disabled": []});
        std::fs::write(dir.join("datapacks.json"), settings.to_string()).unwrap();
        let tag = |entry: &str| format!(r#"{{"values": ["{entry}"]}}"#).into_bytes();
        std::fs::create_dir_all(pack.join("data/pkg/recipe")).unwrap();
        std::fs::write(
            pack.join("data/pkg/recipe/shared.json"),
            br#"{"result":"world"}"#,
        )
        .unwrap();
        let passive = horizon_assets::resource_source::ResourceSource::indexed(
            ["shared", "native_only"]
                .map(|name| {
                    (
                        format!("data/pkg/recipe/{name}.json"),
                        horizon_assets::resource_source::Resource::bytes(
                            br#"{"result":"passive"}"#.to_vec(),
                        ),
                    )
                })
                .into_iter()
                .collect(),
        );
        let stack = pack_stack(
            &dir,
            std::path::Path::new(""),
            &Default::default(),
            &passive,
            true,
            &[],
            &[],
        );
        let files = overlay_files(
            &stack,
            vec![
                ("tags/pkg:item/both".to_owned(), tag("pkg:from_mod")),
                ("tags/pkg:item/mod_only".to_owned(), tag("pkg:only_mod")),
                (
                    "recipe/pkg:shared".into(),
                    br#"{"result":"native"}"#.to_vec(),
                ),
                (
                    "recipe/pkg:native_only".into(),
                    br#"{"result":"native"}"#.to_vec(),
                ),
            ],
        );
        let recipe_result = |id: &str| {
            let (_, versions) = files.iter().find(|(key, _)| key == id).unwrap();
            serde_json::from_slice::<serde_json::Value>(versions.last().unwrap()).unwrap()["result"]
                .clone()
        };
        assert_eq!(recipe_result("recipe/pkg:shared"), "world");
        assert_eq!(recipe_result("recipe/pkg:native_only"), "native");
        // The pack's file is the path's last (`PackOverlay::top`), and its
        // `replace` drops what the mod put below it.
        let (_, versions) = files
            .iter()
            .find(|(id, _)| id == "tags/pkg:item/both")
            .unwrap();
        assert!(horizon_world::loot::PackOverlay::top(versions).starts_with(b"{\"replace\""));
        let overlay = horizon_world::loot::PackOverlay::new(&files);
        let tags = horizon_items::items::load_tags(&dir, "item", &overlay).unwrap();
        assert!(tags["pkg:both"].contains("pkg:from_pack"));
        assert!(!tags["pkg:both"].contains("pkg:from_mod"));
        // A path only the mod has reaches the tables too.
        assert_eq!(
            tags["pkg:mod_only"].iter().collect::<Vec<_>>(),
            ["pkg:only_mod"]
        );
        // The next load asks again: the new contribution, not the first's.
        let files = overlay_files(
            &stack,
            vec![("tags/pkg:item/mod_only".to_owned(), tag("pkg:second_load"))],
        );
        let overlay = horizon_world::loot::PackOverlay::new(&files);
        let tags = horizon_items::items::load_tags(&dir, "item", &overlay).unwrap();
        assert_eq!(
            tags["pkg:mod_only"].iter().collect::<Vec<_>>(),
            ["pkg:second_load"]
        );
        // A file that isn't JSON is skipped alone, not the whole load.
        let files = overlay_files(
            &stack,
            vec![
                ("tags/pkg:item/mod_only".to_owned(), b"{not json".to_vec()),
                ("tags/pkg:item/good".to_owned(), tag("pkg:good")),
            ],
        );
        let overlay = horizon_world::loot::PackOverlay::new(&files);
        let tags = horizon_items::items::load_tags(&dir, "item", &overlay).unwrap();
        assert!(!tags.contains_key("pkg:mod_only"));
        assert!(tags["pkg:good"].contains("pkg:good"));
        // With nothing contributed the overlay is the packs' own.
        assert_eq!(overlay_files(&stack, Vec::new()), content_overlay(&stack));
        let _ = std::fs::remove_dir_all(&dir);
    }
}


#[cfg(test)]
mod required_tag_tests {
    use super::*;

    #[test]
    fn the_tick_tag_is_resolved_once_per_loaded_store() {
        let function = |id: &str| Function {
            id: id.into(),
            lines: Vec::new(),
            parameters: Vec::new(),
        };
        let store_with = |ids: &[&str]| {
            let mut store = DataStore::default();
            for id in ids {
                store.functions.insert((*id).into(), function(id));
            }
            store.function_tags.insert(
                "minecraft:tick".into(),
                ids.iter().map(|id| ((*id).to_owned(), true, false)).collect(),
            );
            store
        };
        let mut fns = FnState::default();
        fns.replace_store(store_with(&["t:a"]));
        assert_eq!(&*fns.ticking(), ["t:a"]);
        // Later ticks read the list resolved at the load, not the store's tag again...
        fns.store.function_tags.clear();
        for _ in 0..3 {
            assert_eq!(&*fns.ticking(), ["t:a"]);
        }
        // ...until a reload replaces the store.
        fns.replace_store(store_with(&["t:b", "t:c"]));
        assert_eq!(&*fns.ticking(), ["t:b", "t:c"]);
    }

    #[test]
    fn timer_queue_orders_dedups_removes_and_handles_reentrant_bursts() {
        let mut q = TimerQueue::default();
        assert!(!q.has_due(0));
        assert_eq!(q.pop_due(0), None);

        // Out-of-order trigger times and same-tick FIFO tie-breaking.
        assert!(q.schedule("ns:later", 20));
        assert!(q.schedule("ns:first", 10));
        assert!(q.schedule("ns:second", 10));
        assert!(q.schedule("ns:overdue", 5));
        // Duplicate (id, time) is ignored without changing its sequence position.
        assert!(!q.schedule("ns:first", 10));
        // Append: same id at a different time is kept alongside the earlier one.
        assert!(q.schedule("ns:first", 15));
        assert_eq!(q.len(), 5);

        // Before the earliest due tick, nothing pops.
        assert!(!q.has_due(4));
        assert_eq!(q.pop_due(4), None);

        // Due burst at tick 10 drains (5, overdue), then (10, first), then (10, second).
        // Simulate re-entrant `/schedule clear` + self-reschedule mid-burst.
        assert!(q.has_due(10));
        assert_eq!(q.pop_due(10).as_deref(), Some("ns:overdue"));
        assert_eq!(q.pop_due(10).as_deref(), Some("ns:first"));
        // Re-entrantly cancel `ns:second` (also due at 10) and reschedule `ns:first` at 10.
        assert_eq!(q.remove("ns:second"), 1);
        assert_eq!(q.remove("ns:missing"), 0);
        // `ns:first` still has its tick-15 entry, and tick-10 was popped so it can be scheduled again.
        assert!(q.schedule("ns:first", 10));
        assert_eq!(q.pop_due(10).as_deref(), Some("ns:first"));
        assert_eq!(q.pop_due(10), None);

        // Remaining entries iterate in `(time, seq)` order and clear by id removes all of them.
        assert!(q.schedule("ns:first", 25));
        let remaining: Vec<_> = q
            .iter()
            .map(|(id, time, _)| (id.to_owned(), time))
            .collect();
        assert_eq!(
            remaining,
            vec![
                ("ns:first".to_owned(), 15),
                ("ns:later".to_owned(), 20),
                ("ns:first".to_owned(), 25),
            ]
        );
        assert_eq!(q.remove("ns:first"), 2);
        assert_eq!(q.len(), 1);
        assert_eq!(q.event_ids().collect::<Vec<_>>(), vec!["ns:later"]);
        assert_eq!(q.pop_due(20).as_deref(), Some("ns:later"));
        assert!(q.is_empty());
        assert!(q.event_ids().next().is_none());
    }
}
