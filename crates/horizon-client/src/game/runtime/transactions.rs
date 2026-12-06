//! `host.transaction` (arismoko/horizon#41 §7): NeoForge 26.3's `Transaction` and `SnapshotJournal`, kept by
//! the game at the storage level, so a mod's handlers hold no state and write no journal.
//!
//! A capability write applies in place and keeps its storage's first before-image per depth.
//! Game-held vanilla containers defer implicit changed/comparator effects to root commit;
//! nested commits hand their snapshots and waiting work to the parent. An abort restores
//! storage quietly and discards those commit effects. Raw mod-owned storage writes and
//! restores synthesize no notice. Explicit notifications a mod issues run immediately and
//! survive abort: the journal restores storage, not observer calls or scheduled comparator
//! ticks that already happened.
//!
//! Covered here: block entities (slots, saved compound, custom name, lock, loot roll, attachments), a hopper's cooldown and
//! cauldron and composter block states. The attachment map of every other holder (an entity, a player, a
//! chunk, the level) is kept on the first access to it through `attachment_map`. A block's tentative state is stored only (`World::set_stored`): the
//! one real write, with its remesh, relight and logs, is at the root commit. A jukebox is
//! told at the root commit from its record before and after, so a disc swapped in one
//! transaction changes the song. A player's inventory (slots, armour, off hand, cursor) is kept
//! whole on its first write, from wherever the player's state lives then: the local player's or
//! a guest's, swapped in by `native_as_player`. An item a write drops from a player waits for
//! the root commit too. An item entity's stack is kept on its first write; one emptied stays,
//! empty, until the root commit removes it. A guest's menu storage (ender chest, crafting grid,
//! a mod's chest menu) is kept whole on its first write through a menu slot; a crafting grid
//! changed by the transaction has its result made again at the root commit.
//! `LivingRef::set_health` keeps the player's synced float storage and unpublished update
//! events, or the mob's health and sync dirtiness. This does not journal other health,
//! damage, death or attribute operations.
//! An entity added inside one goes at an abort, one removed is only marked until the root
//! commit, and mods hear of joins and leaves at the root commit (`transactions/entities.rs`).
use super::{BlockEntity, BlockStateId, Game, machines::HopperState};
use horizon_client::block_entity_anim::EndGateway;
use horizon_client::fast_hash::FxHashMap;
use horizon_client::{items::ItemStack, world::BlockEntityExtras};
use horizon_client_render::block_entities::TickerRegistration;
use horizon_mod_runtime::attachments::{Attachments, Holder};
use mod_api::{Transaction, TransactionLifecycle, TransactionSeal};
use std::collections::HashMap;

#[path = "transactions/decision.rs"]
pub(in crate::game) mod decision;
#[path = "transactions/entities.rs"]
mod entities;
pub(in crate::game) use entities::{Announcement, ArrivalRollback};
#[path = "transactions/scratch.rs"]
mod scratch;

type Pos = (i32, i32, i32);
type ComposterRandoms =
    HashMap<(mod_api::DimensionKey, (i32, i32)), HashMap<Pos, horizon_core::random::LegacyRandom>>;

/// The open transactions, innermost last, and which close is running, if any: what
/// `transaction_lifecycle` reads.
#[derive(Default)]
pub(super) struct OpenTransactions {
    levels: Vec<Level>,
    closing: Option<TransactionLifecycle>,
    /// The root commits telling their joins and leaves, outermost first: a listener's command in
    /// another level can commit a transaction there while this level's commit is told.
    committing: Vec<entities::Committing>,
    composter_epoch: Option<mod_api::WorldEpoch>,
    /// Each composter port owns its transactional random stream, independently of Level.random.
    composter_randoms: ComposterRandoms,
    #[cfg(test)]
    pub(in crate::game) trace: Option<std::sync::Arc<std::sync::Mutex<Vec<String>>>>,
}

impl std::ops::Deref for OpenTransactions {
    type Target = Vec<Level>;
    fn deref(&self) -> &Vec<Level> {
        &self.levels
    }
}

impl std::ops::DerefMut for OpenTransactions {
    fn deref_mut(&mut self) -> &mut Vec<Level> {
        &mut self.levels
    }
}

/// Puts the closing phase back when a close ends, however it ends.
struct ClosingPhase<'a, 'g> {
    game: &'a mut Game<'g>,
    outer: Option<TransactionLifecycle>,
}

impl Drop for ClosingPhase<'_, '_> {
    fn drop(&mut self) {
        self.game.transactions.closing = self.outer;
    }
}

/// One open transaction.
#[derive(Default)]
pub(super) struct Level {
    /// What names it to the mods that write in it (`Transaction`): unguessable in practice, so
    /// only the value the game handed out names it.
    token: u64,
    /// What ends it (`TransactionSeal`), drawn apart from `token`: only whoever opened it holds
    /// it, never a handler lent the `Transaction`.
    close_token: u64,
    dimension: Option<super::Dim>,
    /// Each block entity as it was before this transaction first wrote it.
    block_entities: HashMap<Pos, Kept>,
    /// The block entities this transaction removed (`journal_remove_block_entity`): an abort
    /// puts them back as `block_entities` keeps them.
    removed_block_entities: std::collections::HashSet<Pos>,
    /// The positions where a block write this transaction doesn't keep put another block
    /// (`LevelRef::set_block` stores at once): an abort leaves the block and a block entity that
    /// write made there.
    unjournaled_blocks: std::collections::HashSet<Pos>,
    /// Each item slot (block entity, slot) a slot-only write changed, as it was before this
    /// transaction first wrote it, for a block entity not kept whole in `block_entities`: a
    /// move through a container keeps the slot it touches, not the entity's whole saved data.
    slots: HashMap<(Pos, usize), KeptSlot>,
    /// Each block's state before this transaction first wrote it.
    blocks: HashMap<Pos, BlockStateId>,
    /// Composter-local random streams before this depth first evaluated their layers.
    composter_randoms: ComposterRandoms,
    /// Each quart cell before this transaction first wrote it.
    biomes: HashMap<Pos, u16>,
    /// Each player's inventory before this transaction first wrote it, by UUID.
    players: HashMap<u128, KeptPlayer>,
    /// Synced player health and its unpublished update events before set_health.
    player_health: HashMap<u128, KeptPlayerHealth>,
    /// Mob health and synchronization dirtiness before set_health.
    mob_health: HashMap<u32, KeptMobHealth>,
    /// Each entity's inventory (`entity_slots`) before this transaction first wrote it.
    entities: HashMap<u32, Vec<Option<ItemStack>>>,
    /// Each mob's or armor stand's equipment before this transaction first
    /// wrote it (arismoko/horizon#932), told apart for the way back.
    equipment: HashMap<u32, KeptEquipment>,
    /// Each chested mob's item list's length before `entity_slots` first grew it to its slots
    /// in this transaction.
    mob_lengths: HashMap<u32, usize>,
    /// Each item entity's stack before this transaction first wrote it.
    item_entities: HashMap<u32, ItemStack>,
    /// Each guest's menu storage before this transaction first wrote it, by connection.
    menus: HashMap<u32, KeptMenus>,
    /// Each entity's, player's, chunk's and the level's attachment map before this transaction
    /// first reached it (a block entity's is kept with it).
    attachments: HashMap<Holder, KeptAttachments>,
    /// Held once this transaction reaches an attachment map, until it closes: the save
    /// admission gate (`passes_settled`) refuses a save while a map may hold tentative
    /// values, which only the root commit makes saveable.
    save_gate: Option<horizon_client::join_seq::visibility::PassLease>,
    /// Each chunk's unsaved mark and save queue entry before this transaction first reached an
    /// attachment map in it: an abort puts them back, so a chunk only a tentative write marked
    /// is clean again.
    chunk_marks: HashMap<(i32, i32), horizon_client::world::ChunkMark>,
    /// What the root commit does, in order.
    after: Vec<After>,
    /// What a shared (`&self`) host staged here: it joins `after` when this transaction
    /// commits and is dropped when it aborts (`Level::settle_staged`).
    staged: std::cell::RefCell<Vec<After>>,
    /// Internal decide/fire/apply state. No menu route uses this yet.
    actions: decision::Journal,
    action: Option<decision::ActiveAction>,
    /// The scratch stacks (`ItemPlace::Scratch`), live: kept by the outermost transaction only.
    scratch: HashMap<u64, scratch::Scratch>,
    /// Each scratch stack before this transaction first wrote it; none where it didn't exist.
    scratch_kept: HashMap<u64, Option<scratch::Scratch>>,
    /// The entities it added and removed, and the announcements it holds.
    lifetimes: entities::EntityJournal,
    /// Each attachment map that went with an entity to another level after this transaction
    /// first reached it, by the id it arrived under, as it was then.
    travelled: HashMap<u32, KeptAttachments>,
    /// The index rows of the entities that left this level, kept until the root closes.
    departed: Vec<entities::Departure>,
    /// The entities taken for a transfer whose arrival is not adopted yet, by source id, each
    /// with the slot its arrival reads an abort's way back from.
    in_flight: HashMap<u32, entities::ArrivalRollback>,
}

/// A slot's stack before a transaction first wrote it, and the generation of the block entity
/// it belongs to: an abort puts it back only into that same block entity, never into one that
/// replaced it.
struct KeptSlot {
    stack: Option<ItemStack>,
    generation: Option<u64>,
}

struct KeptAttachments {
    contents: Attachments,
    indexed: bool,
}

struct Kept {
    entity: Option<BlockEntity>,
    generation: Option<u64>,
    /// None where it had no map: an abort removes one a write made.
    attachments: Option<Attachments>,
    hopper: Option<HopperState>,
    /// The custom name Horizon keeps beside the model (`World::block_names`).
    name: Option<horizon_core::nbt::Tag>,
    /// The container lock and loot table roll kept beside the model.
    extras: BlockEntityExtras,
    /// An end gateway's beam age and teleport cooldown, kept beside the model
    /// (`BeAnims::gateway_servers`).
    gateway: Option<EndGateway>,
    /// Its ticker as it stood, for an abort to put back.
    ticker: TickerRegistration,
    /// The block state at its position: an abort puts the block entity back only over the
    /// same block.
    block: BlockStateId,
}

impl Kept {
    fn capture(
        world: &horizon_client::world::World,
        hoppers: &HashMap<Pos, HopperState>,
        gateways: &FxHashMap<[i32; 3], EndGateway>,
        pos: Pos,
    ) -> Self {
        Self {
            entity: world.block_entities.get(&pos).cloned(),
            generation: world.block_entities.generation(&pos),
            attachments: world.block_entities.attachments(pos).cloned(),
            hopper: hoppers.get(&pos).copied(),
            name: world.block_names.get(&pos).cloned(),
            extras: world.block_entity_extras(pos),
            gateway: gateways.get(&[pos.0, pos.1, pos.2]).copied(),
            ticker: world.block_entities.ticker_registration(&pos),
            block: world.block(pos.0, pos.1, pos.2),
        }
    }
}

struct KeptPlayerHealth {
    data: horizon_world::synced_floats::SyncedFloats,
    events_len: usize,
    dead: bool,
    guest: Option<(u32, bool, u32)>,
}

struct KeptMobHealth {
    absorption: f32,
    health: f32,
    needs_sync: bool,
    death_time: i32,
    death_canceled: bool,
    processed: bool,
}

#[derive(Clone)]
struct KeptPlayer {
    ender_items: Vec<Option<ItemStack>>,
    player_extra: Option<horizon_core::nbt::Tag>,
    inventory: Vec<Option<ItemStack>>,
    armor: [Option<ItemStack>; 4],
    offhand: Option<ItemStack>,
    equipment: horizon_items::equipment::Equipment,
    carried: Option<ItemStack>,
}

/// A mob's or an armor stand's equipment as a transaction first wrote it
/// (arismoko/horizon#932): the same eight slots, restored their own way.
#[derive(Clone)]
enum KeptEquipment {
    Mob(Vec<Option<ItemStack>>),
    Stand(Vec<Option<ItemStack>>),
}

#[derive(Clone)]
struct KeptMenus {
    ender_items: Vec<Option<ItemStack>>,
    craft_grid: [Option<ItemStack>; 4],
    native_menu: Vec<Option<ItemStack>>,
}

/// What a write tells the world, at the root commit.
pub(super) enum After {
    /// Reserved raw bytes publish only when their connection incarnation is still live.
    Payload(super::payload_transport::Deferred),
    /// A mod's validated vanilla packet, bound to its physical protocol incarnation.
    Packet(horizon_client::net::PreparedPacket),
    Cauldron(super::cauldron_interactions::Effects),
    Composter(super::composter::Effects),
    /// A mod's world pickup or placement of fluid, its block already set: what is left of it
    /// (`Game::commit_fluid_write`).
    FluidWrite(Box<super::world_fluids::WrittenFluid>),
    /// A bucket's sound and fluid game event (`level_play_fluid_effects`).
    FluidEffects(Box<super::world_fluids::FluidEffects>),
    /// `BlockEntity.setChanged`.
    Changed(Pos),
    /// A water-cauldron holder's new update tag, not sent until its contents commit.
    CauldronData(Pos),
    /// A provider's answer changed here (`level_invalidate_capabilities`): the capability
    /// generation moves on.
    Capabilities(Pos),

    /// `ServerLevel.destroyBlockProgress`: breaker id, position, stage. Sent once, at the root commit.
    BreakProgress(i32, [i32; 3], i32),
    /// The block's new state, set with its updates (`Level.setBlock`).
    Block(Pos, i32),
    /// Save, remesh and resend a changed biome column.
    Biome((i32, i32)),
    /// Deferred interaction effects, replayed in the same root-commit order.
    Effect(DeferredEffect),
    /// `Block.popResource`.
    Drop([i32; 3], ItemStack),
    /// The equipment attribute modifiers of the player with this UUID, after a write in place
    /// that skipped `onEquipItem` (`update_inventory_slot`).
    PlayerEquipment(u128),
    /// `Player.drop(stack, false)` by the player with this UUID: what no longer fits.
    PlayerDrop(u128, ItemStack),
    GivePickup(u128, ItemStack),
    InventoryTrigger(u128),
    GiveRest(u128, ItemStack, Option<[i32; 4]>),
    PlayerEquip(u128, String, Option<ItemStack>),
    /// An item split off an item entity, dropped where it is (`Block.popResource`'s delay).
    Spawn([f64; 3], ItemStack),
    /// The item entity with this id was emptied: removed, unless it holds items again.
    Emptied(u32),
    /// `LivingEntity.onEquipItem`'s sound and equip/unequip game event, at the entity `who`
    /// is: what an equipment write through a transaction tells the world only at the root
    /// commit, so an abort stays quiet (arismoko/horizon#932).
    Equip {
        at: [f64; 3],
        sound: Option<String>,
        equips: bool,
        who: u32,
    },
}

/// Effects shared by transactional interaction contexts.
pub(super) enum DeferredEffect {
    CustomStat {
        player: u128,
        key: &'static str,
        amount: i32,
    },
    /// `Player.awardStat` of an item statistic (`used`, `crafted`...) for `item`.
    ItemStat {
        player: u128,
        stat: &'static str,
        item: std::sync::Arc<str>,
        amount: i32,
    },
    Sound {
        sound: &'static str,
        at: [f64; 3],
        volume: f32,
        pitch: f32,
    },
}

/// A fresh transaction token: a process-wide count through a randomly keyed 64-bit hash, so a
/// mod cannot guess, in practice, the token of a transaction it was not handed.
fn frame_token() -> u64 {
    use std::hash::BuildHasher;
    use std::sync::{OnceLock, atomic::AtomicU64, atomic::Ordering};
    static KEYS: OnceLock<std::hash::RandomState> = OnceLock::new();
    static COUNT: AtomicU64 = AtomicU64::new(0);
    KEYS.get_or_init(std::hash::RandomState::new)
        .hash_one(COUNT.fetch_add(1, Ordering::Relaxed))
}

impl Level {
    /// Merges what shared hosts staged into `after` on a commit; an abort drops it with the rest.
    fn settle_staged(&mut self, commit: bool) {
        let staged = std::mem::take(self.staged.get_mut());
        if commit {
            self.after.extend(staged);
        }
    }
    /// Keeps chested mob `id`'s item list's length, `len`, before `entity_slots` grows it, if
    /// this transaction hasn't yet.
    pub(super) fn keep_mob_length(&mut self, id: u32, len: usize) {
        self.mob_lengths.entry(id).or_insert(len);
    }
}

impl Game<'_> {
    /// Actual transaction/restore events for storage-attempt regression traces.
    #[cfg(test)]
    pub(in crate::game) fn trace_storage_attempt(&self, entry: String) {
        if let Some(trace) = &self.transactions.trace {
            trace.lock().unwrap().push(entry);
        }
    }
    /// Opens a transaction, nested in the open one if any (`Transaction.open`), and gives back
    /// the seal that ends it.
    pub(in crate::game) fn transaction_open(&mut self) -> TransactionSeal {
        let (token, close) = self.open_storage_transaction();
        mod_api::__private::transaction_seal(token, close)
    }
    /// Opens a transaction and gives back its write and close tokens.
    fn open_storage_transaction(&mut self) -> (u64, u64) {
        if let Some(scope) = &mut self.block_entity_tick_items {
            scope.open_transaction();
        }
        let (token, close_token) = (frame_token(), frame_token());
        if self.transactions.is_empty() {
            self.world.block_entities.defer_retirement();
        }
        let lifetimes = self.entity_journal_open();
        self.transactions.push(Level {
            token,
            close_token,
            dimension: Some(self.dim),
            lifetimes,
            ..Level::default()
        });
        #[cfg(test)]
        self.trace_storage_attempt("open".into());
        if let Some(key) = &mut self.block_entity_tick_key {
            key.unbalanced = true;
        }
        (token, close_token)
    }
    /// Closes the transaction `seal` ends, first aborting every one opened inside it and left
    /// open, so a guard closing its own is never stranded behind a child a mod abandoned.
    /// Refused when `seal` names no open transaction: only whoever opened one ends it, never a
    /// handler lent its `Transaction` (a hopper's move lends the game's own).
    pub(in crate::game) fn transaction_close(&mut self, seal: &TransactionSeal, commit: bool) {
        let (token, close) = mod_api::__private::seal_tokens(seal);
        let Some(at) = self
            .transactions
            .iter()
            .position(|level| level.token == token && level.close_token == close)
        else {
            log::warn!("Horizon: refused to close a transaction the seal does not end");
            return;
        };
        if self.transactions.len() > at + 1 {
            log::warn!("Horizon: aborted a transaction left open inside the one being closed");
        }
        while self.transactions.len() > at + 1 {
            self.close_storage_transaction(false);
        }
        self.close_storage_transaction(commit);
    }
    /// Whether `tx` names an open transaction: a write given any other changes nothing, so none
    /// happens outside the journal.
    pub(in crate::game) fn transaction_holds(&self, tx: &Transaction) -> bool {
        let named = mod_api::__private::transaction_token(tx);
        self.transactions.iter().any(|level| level.token == named)
    }
    /// `transaction_lifecycle`: the close running, else whether one is open.
    pub(in crate::game) fn transaction_lifecycle(&self) -> TransactionLifecycle {
        match self.transactions.closing {
            Some(closing) => closing,
            None if self.transactions.is_empty() => TransactionLifecycle::None,
            None => TransactionLifecycle::Open,
        }
    }
    /// `transaction_current`: the innermost open transaction's write token, never its seal.
    pub(in crate::game) fn transaction_current(&self) -> Option<Transaction> {
        let level = self.transactions.last()?;
        Some(mod_api::__private::transaction_of(level.token))
    }
    /// `transaction_depth`: how deeply `tx` is nested, 0 for the outermost.
    pub(in crate::game) fn transaction_depth(&self, tx: &Transaction) -> Option<u32> {
        let named = mod_api::__private::transaction_token(tx);
        let at = self
            .transactions
            .iter()
            .position(|level| level.token == named)?;
        u32::try_from(at).ok()
    }
    /// Closes the innermost transaction: `commit` hands its changes to the one around it, or
    /// at the root makes them final and tells the world; otherwise every storage it wrote goes
    /// back to how it was. Nothing happens with none open.
    fn close_storage_transaction(&mut self, commit: bool) {
        let Some(level) = self.transactions.pop() else {
            return;
        };
        let closing = if self.transactions.is_empty() {
            TransactionLifecycle::RootClosing
        } else {
            TransactionLifecycle::Closing
        };
        // Kept and put back, so a transaction a root-commit listener opens and closes doesn't
        // end the root's phase early. The guard puts it back on a panic too, so a listener
        // that panics leaves the phase as it was.
        let outer = self.transactions.closing.replace(closing);
        // The root's own close, not one a root-commit listener opened: what the transactions
        // removed is final now, so it retires (`defer_retirement`).
        let root = self.transactions.is_empty() && outer.is_none();
        let guard = ClosingPhase { game: self, outer };
        #[cfg(test)]
        guard
            .game
            .trace_storage_attempt(if commit { "commit" } else { "abort" }.into());
        guard.game.close_level(level, commit);
        if root {
            guard.game.world.block_entities.publish_retirement();
        }
    }
    /// What closing `level` does, with the closing phase already set.
    fn close_level(&mut self, mut level: Level, commit: bool) {
        let departed = std::mem::take(&mut level.departed);
        level.settle_staged(commit);
        if let Some(scope) = &mut self.block_entity_tick_items {
            scope.close_transaction(commit);
        }
        if let Some(key) = &mut self.block_entity_tick_key {
            key.unbalanced = self.transactions.len() != key.transaction_depth;
        }
        debug_assert_eq!(
            level.dimension,
            Some(self.dim),
            "transaction closed in a different level"
        );
        let lifetimes = std::mem::take(&mut level.lifetimes);
        match (commit, self.transactions.last_mut()) {
            (true, Some(outer)) => {
                outer.actions.merge(level.actions);
                // Slots before whole entities: a slot the outer transaction already kept the
                // whole entity of is older there, but one kept whole only by this child is not,
                // so the child's slot entries go up beside its capture.
                for ((pos, slot), kept) in level.slots {
                    if !outer.block_entities.contains_key(&pos) {
                        outer.slots.entry((pos, slot)).or_insert(kept);
                    }
                }
                for (pos, kept) in level.block_entities {
                    outer.block_entities.entry(pos).or_insert(kept);
                }
                outer
                    .removed_block_entities
                    .extend(level.removed_block_entities);
                outer.unjournaled_blocks.extend(level.unjournaled_blocks);
                for (pos, state) in level.blocks {
                    outer.blocks.entry(pos).or_insert(state);
                }
                for (chunk, randoms) in level.composter_randoms {
                    let kept = outer.composter_randoms.entry(chunk).or_default();
                    for (pos, random) in randoms {
                        kept.entry(pos).or_insert(random);
                    }
                }
                for (pos, biome) in level.biomes {
                    outer.biomes.entry(pos).or_insert(biome);
                }
                for (uuid, kept) in level.players {
                    outer.players.entry(uuid).or_insert(kept);
                }
                for (uuid, kept) in level.player_health {
                    outer.player_health.entry(uuid).or_insert(kept);
                }
                for (id, kept) in level.mob_health {
                    outer.mob_health.entry(id).or_insert(kept);
                }
                for (id, kept) in level.entities {
                    outer.entities.entry(id).or_insert(kept);
                }
                for (id, kept) in level.equipment {
                    outer.equipment.entry(id).or_insert(kept);
                }
                for (id, kept) in level.item_entities {
                    outer.item_entities.entry(id).or_insert(kept);
                }
                for (id, len) in level.mob_lengths {
                    outer.mob_lengths.entry(id).or_insert(len);
                }
                for (conn, kept) in level.menus {
                    outer.menus.entry(conn).or_insert(kept);
                }
                for (holder, kept) in level.attachments {
                    outer.attachments.entry(holder).or_insert(kept);
                }
                for (id, kept) in level.travelled {
                    outer.travelled.entry(id).or_insert(kept);
                }
                for (id, slot) in level.in_flight {
                    outer.in_flight.entry(id).or_insert(slot);
                }
                for (id, kept) in level.scratch_kept {
                    outer.scratch_kept.entry(id).or_insert(kept);
                }
                outer.save_gate = outer.save_gate.take().or(level.save_gate);
                for (chunk, mark) in level.chunk_marks {
                    outer.chunk_marks.entry(chunk).or_insert(mark);
                }
                outer.after.extend(level.after);
                // The nearest enclosing transaction of this level takes its entities back; a
                // parent in another level can't, and with none in this level they are told now.
                match (level.dimension)
                    .and_then(|dim| entities::open_in(&mut self.transactions, dim))
                {
                    Some(enclosing) => enclosing.lifetimes.merge(lifetimes),
                    None => self.commit_entity_journal(lifetimes, |_| {}),
                }
            }
            (true, None) => {
                // The commit is in place before the effects run: a join one causes (a placed
                // item's leftover spawning) never announces what the transaction added and removed.
                self.commit_entity_journal(lifetimes, |game| game.root_commit(level));
            }
            (false, _) => {
                // The entities it added go first, so nothing is put back into one.
                let arrivals = self.roll_back_entity_journal(lifetimes);
                let dimension = level.dimension;
                self.roll_back(level);
                if let Some(enclosing) =
                    dimension.and_then(|dim| entities::open_in(&mut self.transactions, dim))
                {
                    enclosing.lifetimes.keep_arrivals(arrivals);
                }
            }
        }
        self.close_departures(departed);
    }
    /// Closes every transaction left open, as aborted. Run before each tick, as a backstop:
    /// `host.transaction` is the only way in, and its drop guard closes each one it opens, so
    /// none is left open by a mod.
    pub(super) fn abort_open_transactions(&mut self) {
        while !self.transactions.is_empty() {
            self.close_storage_transaction(false);
        }
        self.world.block_entities.publish_retirement();
    }

    /// `ComposterWrapper.transactionalRandom`: snapshot only the position's private owner,
    /// including its initial state on a first access that later aborts.
    pub(super) fn take_composter_random(
        &mut self,
        pos: [i32; 3],
    ) -> horizon_core::random::LegacyRandom {
        let epoch = self.native_lifecycle.epoch();
        if self.transactions.composter_epoch != epoch {
            self.clear_composter_randoms();
            self.transactions.composter_epoch = epoch;
        }
        let chunk = (self.dim.key(), (pos[0] >> 4, pos[2] >> 4));
        let key = (pos[0], pos[1], pos[2]);
        let random = self
            .transactions
            .composter_randoms
            .entry(chunk)
            .or_default()
            .remove(&key)
            .unwrap_or_else(|| (*self.world.random).clone());
        if let Some(level) = self.transactions.last_mut() {
            level
                .composter_randoms
                .entry(chunk)
                .or_default()
                .entry(key)
                .or_insert_with(|| random.clone());
        }
        random
    }

    pub(super) fn put_composter_random(
        &mut self,
        pos: [i32; 3],
        random: horizon_core::random::LegacyRandom,
    ) {
        self.transactions
            .composter_randoms
            .entry((self.dim.key(), (pos[0] >> 4, pos[2] >> 4)))
            .or_default()
            .insert((pos[0], pos[1], pos[2]), random);
    }

    /// Retire only an unloading chunk's cached owners and their pending savepoints.
    pub(super) fn forget_composter_chunk(
        &mut self,
        dimension: mod_api::DimensionKey,
        chunk: [i32; 2],
    ) {
        let key = (dimension, (chunk[0], chunk[1]));
        self.transactions.composter_randoms.remove(&key);
        for level in &mut self.transactions.levels {
            level.composter_randoms.remove(&key);
        }
    }

    pub(super) fn clear_composter_randoms(&mut self) {
        self.transactions.composter_epoch = None;
        self.transactions.composter_randoms.clear();
        for level in &mut self.transactions.levels {
            level.composter_randoms.clear();
        }
    }
    /// Keeps the block entity at `pos` as it is, with its attachments and a hopper's
    /// cooldown, if a transaction is open and hasn't yet.
    pub(super) fn journal_block_entity(&mut self, pos: Pos) {
        let Some(level) = self.transactions.last_mut() else {
            return;
        };
        level.block_entities.entry(pos).or_insert_with(|| {
            Kept::capture(
                &self.world,
                &self.hoppers,
                &self.be_anims.gateway_servers,
                pos,
            )
        });
    }
    /// Puts back the block entity at `pos` that a transaction removed, as `kept` holds it, with
    /// its generation and ticker, where none stands there now.
    fn restore_removed_block_entity(&mut self, pos: Pos, kept: &Kept) {
        let (Some(entity), Some(generation)) = (&kept.entity, kept.generation) else {
            return;
        };
        if self.world.block_entities.get(&pos).is_some() {
            return;
        }
        self.world
            .block_entities
            .restore_removed(pos, entity.clone(), generation, kept.ticker);
        self.world.block_entities.reattach_retired(pos, generation);
    }
    /// Whether `a` and `b` are states of one block (`BlockState.is(Block)`).
    fn same_block(&self, a: BlockStateId, b: BlockStateId) -> bool {
        let registry = &self.pack.assets.registry;
        a == b
            || matches!(
                (registry.state(a), registry.state(b)),
                (Some(a), Some(b)) if a.name == b.name
            )
    }
    /// Notes that a block write the open transaction doesn't keep put another block at `pos`.
    /// A write that changes only the state's properties (a chest turned) keeps the block, and
    /// an abort still puts back the block entity the transaction removed there.
    pub(in crate::game) fn note_unjournaled_block(
        &mut self,
        pos: [i32; 3],
        before: BlockStateId,
        after: BlockStateId,
    ) {
        if self.same_block(before, after) {
            return;
        }
        if let Some(level) = self.transactions.last_mut() {
            level.unjournaled_blocks.insert((pos[0], pos[1], pos[2]));
        }
    }
    /// Removes the block entity at `pos`, kept whole by the open transaction, which puts it back
    /// if it aborts: a block write in the transaction that drops it, so later reads in it see
    /// none. Outside a transaction, it just goes.
    pub(super) fn journal_remove_block_entity(&mut self, pos: Pos) {
        self.journal_block_entity(pos);
        if let Some(level) = self.transactions.last_mut() {
            level.removed_block_entities.insert(pos);
        }
        self.world.block_entities.remove(&pos);
    }
    /// Keeps item slot `slot` of the block entity at `pos` as it is, if a transaction is open
    /// and keeps neither it nor the whole entity yet. Only for a write that changes that slot
    /// and nothing else of the entity (no cooldown, cooking or saved data beside it), so the
    /// journal holds one stack however large the entity's saved data is. A slot past the end of
    /// the entity's slot list (a mod's list shorter than its container) is a write that grows
    /// the list: the entity is kept whole instead, length and all.
    pub(super) fn journal_block_entity_slot(&mut self, pos: Pos, slot: usize) {
        let exists = self
            .world
            .block_entities
            .get(&pos)
            .is_some_and(|entity| slot < entity.slots().len());
        if !exists {
            return self.journal_block_entity(pos);
        }
        let Some(level) = self.transactions.last_mut() else {
            return;
        };
        if level.block_entities.contains_key(&pos) {
            return;
        }
        level.slots.entry((pos, slot)).or_insert_with(|| KeptSlot {
            stack: self
                .world
                .block_entities
                .get(&pos)
                .and_then(|entity| entity.slots().get(slot).cloned().flatten()),
            generation: self.world.block_entities.generation(&pos),
        });
    }
    /// Keeps `holder`'s attachment map as it is, if a transaction is open and hasn't yet: a
    /// block entity's with the rest of it, any other's alone.
    pub(super) fn journal_attachments(&mut self, holder: Holder) {
        if let Some(level) = self.transactions.last_mut() {
            level
                .save_gate
                .get_or_insert_with(horizon_client::join_seq::visibility::PassLease::enter);
            // The chunk that a block entity's or chunk's map marks unsaved (`world_attachments`).
            let chunk = match holder {
                Holder::BlockEntity([x, _, z]) => Some((x >> 4, z >> 4)),
                Holder::Chunk(chunk) => Some((chunk[0], chunk[1])),
                _ => None,
            };
            if let Some(chunk) = chunk {
                let modified = &self.world.modified;
                level
                    .chunk_marks
                    .entry(chunk)
                    .or_insert_with(|| modified.mark(chunk));
            }
        }
        if let Holder::BlockEntity([x, y, z]) = holder {
            return self.journal_block_entity((x, y, z));
        }
        let Some(level) = self.transactions.last() else {
            return;
        };
        if level.attachments.contains_key(&holder) {
            return;
        }
        let entity_bound = if let Holder::Entity(id) = holder {
            std::num::NonZeroU32::new(id).and_then(|id| {
                match self.with_resident_slot(&self.dim.key(), id, |slot| slot.is_bound()) {
                    super::entity_residency::SlotAccess::Done(bound) => Some(bound),
                    _ => None,
                }
            })
        } else {
            None
        };
        let Ok(kept) = self
            .attachment_slot(holder, mod_api::AttachmentAccess::Existing)
            .map(|map| KeptAttachments {
                contents: map.clone(),
                indexed: entity_bound.unwrap_or_else(|| map.has_index_binding()),
            })
        else {
            return;
        };
        if let Some(level) = self.transactions.last_mut() {
            level.attachments.insert(holder, kept);
        }
    }
    /// Keeps the inventory of the player whose state is in `Game` now, `uuid`, as it is, if a
    /// transaction is open and hasn't yet. Called inside `native_as_player`.
    pub(super) fn journal_player(&mut self, uuid: u128) {
        let Some(level) = self.transactions.last_mut() else {
            return;
        };
        level.players.entry(uuid).or_insert_with(|| KeptPlayer {
            ender_items: self.ender_items.clone(),
            player_extra: self.level.player_extra.clone(),
            inventory: self.inventory.clone(),
            armor: self.armor.clone(),
            offhand: self.offhand.clone(),
            equipment: self.equipment.clone(),
            carried: self.carried.clone(),
        });
    }
    /// Called with the target player's body swapped in, before set_health changes it.
    pub(super) fn journal_player_health(&mut self) {
        let uuid = self.native_acting_id();
        let Some(level) = self.transactions.last_mut() else {
            return;
        };
        let Some(player) = self.player.as_ref() else {
            return;
        };
        let std::collections::hash_map::Entry::Vacant(entry) = level.player_health.entry(uuid)
        else {
            return;
        };
        let guest = self.lan_acting.and_then(|conn| {
            let guest = self
                .lan
                .as_ref()?
                .hub
                .guests
                .iter()
                .find(|guest| guest.conn == conn)?;
            Some((conn, guest.death_canceled, guest.death_time))
        });
        entry.insert(KeptPlayerHealth {
            data: player.health.data.clone(),
            events_len: player.events.len(),
            dead: player.health.dead,
            guest,
        });
    }
    pub(super) fn journal_mob_health(&mut self, id: u32) {
        let Some(level) = self.transactions.last_mut() else {
            return;
        };
        if let Some(mob) = self.mobs.iter().find(|m| m.id == id && !m.removed) {
            level.mob_health.entry(id).or_insert(KeptMobHealth {
                health: mob.health,
                absorption: mob.absorption,
                needs_sync: mob.needs_sync,
                death_time: mob.death_time,
                death_canceled: mob.death_canceled,
                processed: self.died.contains(&id),
            });
        }
    }
    /// Keeps `player`'s menu storage as it is, if a transaction is open and hasn't yet.
    pub(super) fn journal_menus(&mut self, player: mod_api::PlayerRef) {
        let Some(level) = self.transactions.last() else {
            return;
        };
        let Some(super::native_server::PlayerRead::Guest(g)) = self.player_handle_read(player)
        else {
            return;
        };
        let conn = g.conn;
        if level.menus.contains_key(&conn) {
            return;
        }
        let kept = KeptMenus {
            ender_items: g.ender_items.clone(),
            craft_grid: g.craft_grid.clone(),
            native_menu: g.native_menu.clone(),
        };
        if let Some(level) = self.transactions.last_mut() {
            level.menus.insert(conn, kept);
        }
    }
    /// Keeps entity `id`'s inventory as it is, if a transaction is open and hasn't yet.
    pub(super) fn journal_entity(&mut self, id: u32) {
        if self.transactions.is_empty() {
            return;
        }
        let Some(slots) = self.edit_entity_slots(id, |slots, _| slots.to_vec()) else {
            return;
        };
        if let Some(level) = self.transactions.last_mut() {
            level.entities.entry(id).or_insert(slots);
        }
    }
    /// Keeps mob `id`'s equipment as it is, if a transaction is open and hasn't yet (arismoko/horizon#932):
    /// an abort puts every slot back and makes the attribute map over again.
    pub(super) fn journal_equipment(&mut self, id: u32) {
        let Some(level) = self.transactions.last_mut() else {
            return;
        };
        if level.equipment.contains_key(&id) {
            return;
        }
        let kept = if let Some(mob) = self.mobs.iter().find(|m| m.id == id && !m.removed) {
            KeptEquipment::Mob(mob.equipment_stacks().iter().cloned().collect())
        } else if let Some(stand) = self.armor_stands.iter().find(|a| a.id == id) {
            KeptEquipment::Stand(stand.equipment.iter().cloned().collect())
        } else {
            return;
        };
        level.equipment.insert(id, kept);
    }
    /// `drop_plain` by the player whose state is in `Game` now, `uuid`: at once, or at the root
    /// commit inside a transaction.
    pub(super) fn drop_after_commit(&mut self, uuid: u128, stack: ItemStack) {
        match self.transactions.last_mut() {
            Some(level) => level.after.push(After::PlayerDrop(uuid, stack)),
            None => {
                self.drop_plain(stack);
            }
        }
    }
    /// Sets the block at `pos` to `state`. In a transaction, stored only, keeping the old
    /// state, and set with its updates at the root commit; otherwise at once
    /// (`Level.setBlock`).
    pub(super) fn journal_set_block(&mut self, pos: [i32; 3], state: BlockStateId) -> bool {
        self.journal_set_block_with_flags(pos, state, horizon_world::level::flags::UPDATE_ALL)
    }

    pub(super) fn journal_set_block_with_flags(
        &mut self,
        pos: [i32; 3],
        state: BlockStateId,
        flags: i32,
    ) -> bool {
        let Some(level) = self.transactions.last_mut() else {
            return self.level_set_with_flags(pos, state, flags).is_ok();
        };
        let key = (pos[0], pos[1], pos[2]);
        let old = self.world.block(pos[0], pos[1], pos[2]);
        if !self.world.set_stored(pos[0], pos[1], pos[2], state) {
            return false;
        }
        level.blocks.entry(key).or_insert(old);
        level.after.push(After::Block(key, flags));
        use horizon_client::block_entity_types::{WATER_CAULDRON, type_for};
        if old != state && type_for(WATER_CAULDRON).is_some() {
            let facts = self.res.facts();
            let was = facts.get(old).name.as_ref();
            let now = facts.get(state).name.as_ref();
            if was == "minecraft:cauldron" && now == WATER_CAULDRON {
                self.journal_block_entity(key);
                if let Some(entity) = self.new_block_entity_for_state(state) {
                    self.world.block_entities.insert(key, entity);
                }
            } else if was == WATER_CAULDRON && now != WATER_CAULDRON {
                self.journal_remove_block_entity(key);
                self.world.block_names.remove(&key);
                self.world.forget_block_entity_source(key);
            }
        }
        true
    }
    /// Keep the original cell without publishing the tentative write.
    pub(in crate::game) fn journal_biome(&mut self, pos: [i32; 3], old: u16) {
        if let Some(level) = self.transactions.last_mut() {
            level
                .biomes
                .entry((pos[0] >> 2, pos[1] >> 2, pos[2] >> 2))
                .or_insert(old);
        }
    }
    /// Queue a reusable interaction effect for the outermost successful commit.
    pub(super) fn defer_effect(&mut self, effect: DeferredEffect) {
        self.after_commit(After::Effect(effect));
    }
    /// `after_commit` for a caller holding only `&self`: inside a transaction it is staged
    /// with the innermost one, so an abort drops it; with none open it comes back for the
    /// caller to queue.
    pub(in crate::game) fn stage_after_commit(&self, after: After) -> Option<After> {
        match self.transactions.last() {
            Some(level) => {
                level.staged.borrow_mut().push(after);
                None
            }
            None => Some(after),
        }
    }
    /// Runs `after` at once, or at the root commit inside a transaction.
    pub(super) fn after_commit(&mut self, after: After) {
        match self.transactions.last_mut() {
            Some(level) => level.after.push(after),
            None => self.run_after(after),
        }
    }
    fn run_after(&mut self, after: After) {
        match after {
            After::Payload(payload) => payload.publish(),
            After::Packet(packet) => packet.publish(),
            After::Cauldron(effects) => self.commit_cauldron_effects(effects),
            After::Composter(effects) => self.commit_composter_effects(effects),
            After::FluidWrite(written) => self.commit_fluid_write(*written),
            After::FluidEffects(effects) => self.commit_fluid_effects(*effects),
            After::CauldronData(pos) => self.mark_block_entity_updated(pos),
            After::Changed(pos) => self.container_changed(pos),
            After::Capabilities(pos) => self.world.capability_generations.invalidate(pos),

            After::BreakProgress(breaker, pos, progress) => {
                self.server_destroy_block_progress(breaker, pos, progress);
            }
            After::Biome(key) => {
                self.commit_biome_columns(&std::collections::HashSet::from([key]), &[key]);
            }
            After::Effect(effect) => match effect {
                DeferredEffect::CustomStat {
                    player,
                    key,
                    amount,
                } => {
                    self.native_as_player(player, |g| g.award_custom_stat(key, amount));
                }
                DeferredEffect::ItemStat {
                    player,
                    stat,
                    item,
                    amount,
                } => {
                    self.native_as_player(player, |g| g.award_stat(stat, &item, amount));
                }
                DeferredEffect::Sound {
                    sound,
                    at,
                    volume,
                    pitch,
                } => self.audio.play(sound, Some(at), volume, pitch),
            },
            // Only reached through a root commit, which sets the block itself.
            After::Block(..) => {}
            After::Drop(pos, stack) => {
                self.spawn_item(stack, pos.map(|p| f64::from(p) + 0.5), [0.0; 3], 10);
            }
            After::GivePickup(uuid, stack) => {
                self.native_as_player(uuid, |g| g.give_pickup(stack));
            }
            After::InventoryTrigger(uuid) => {
                self.native_as_player(uuid, |g| {
                    g.check_inventory_trigger();
                });
            }
            After::GiveRest(uuid, stack, owner) => {
                self.native_as_player(uuid, |g| g.give_remainder(stack, owner));
            }
            After::PlayerEquip(uuid, slot, stack) => {
                self.native_as_player(uuid, |g| {
                    g.player_equipped(&slot, stack.as_ref());
                    g.apply_equipment();
                });
            }
            After::PlayerEquipment(uuid) => {
                self.native_as_player(uuid, |g| g.apply_equipment());
            }
            After::PlayerDrop(uuid, stack) => {
                // A player who left meanwhile drops nothing; their inventory had changed for good.
                self.native_as_player(uuid, |g| {
                    g.drop_plain(stack);
                });
            }
            After::Spawn(at, stack) => {
                let _ = self.spawn_item(stack, at, [0.0; 3], 10);
            }
            After::Emptied(id) => {
                let emptied = self
                    .dropped
                    .iter()
                    .position(|e| e.id == id && e.stack.count == 0);
                if let Some(i) = emptied {
                    self.remove_dropped(i);
                }
            }
            After::Equip {
                at,
                sound,
                equips,
                who,
            } => {
                // `equip_item_effects` rebuilt from the entity it names: the
                // sculk context reads the mob as it is at the root commit.
                let ctx = self.who_context(Some(horizon_client::mobs::Who::Mob(who)), None);
                self.equip_item_effects(at, sound, equips, ctx);
            }
        }
    }
    fn root_commit(&mut self, level: Level) {
        let mut told = std::collections::HashSet::new();
        let mut biome_columns = std::collections::HashSet::new();
        let mut cauldron_data = std::collections::HashSet::new();
        let mut block_flags: std::collections::HashMap<Pos, i32> = std::collections::HashMap::new();
        for after in &level.after {
            if let After::Block(pos, flags) = *after {
                *block_flags.entry(pos).or_insert(0) |= flags;
            }
        }
        for after in level.after {
            match after {
                // Each storage tells the world once, after every write.
                After::Changed(pos) if !told.insert(Ok(pos)) => {}
                After::CauldronData(pos) if !cauldron_data.insert(pos) => {}
                After::Block(pos, flags) => {
                    if !told.insert(Err(pos)) {
                        continue;
                    }
                    let flags = block_flags.get(&pos).copied().unwrap_or(flags);
                    let now = self.world.block(pos.0, pos.1, pos.2);
                    let was = level.blocks[&pos];
                    // A block entity the transaction removed comes back where a later write
                    // there put back a block of the kind that had it.
                    let b = self.res.behaviours();
                    if level.removed_block_entities.contains(&pos)
                        && b.block(now) == b.block(was)
                        && let Some(kept) = level.block_entities.get(&pos)
                    {
                        self.restore_removed_block_entity(pos, kept);
                    }
                    if now != was {
                        // The stored state back, so the one real write sees the change.
                        self.world.set_stored(pos.0, pos.1, pos.2, was);
                        let _ = self.level_set_with_flags([pos.0, pos.1, pos.2], now, flags);
                    }
                }
                After::Biome(key) if !biome_columns.insert(key) => {}
                after => self.run_after(after),
            }
        }
        // A crafting grid the transaction changed has its result made again, once for each
        // player however many writes it took (`InventoryMenu.slotsChanged`).
        for (conn, kept) in &level.menus {
            let mut guests = self.lan.iter().flat_map(|host| host.hub.guests.iter());
            let changed =
                guests.any(|g| g.placed && g.conn == *conn && g.craft_grid != kept.craft_grid);
            if changed {
                self.guest_craft_result(*conn);
            }
        }
        for (pos, kept) in level.block_entities {
            let record = |entity: Option<&BlockEntity>| match entity {
                Some(BlockEntity::Jukebox(j)) => j.record().cloned(),
                _ => None,
            };
            let was = record(kept.entity.as_ref());
            let now = record(self.world.block_entities.get(&pos));
            if was == now {
                continue;
            }
            // The song of the record it had stops; the one it has now starts.
            let pos = [pos.0, pos.1, pos.2];
            if was.is_some() {
                self.jukebox_stopped(pos);
            }
            if now.is_some() {
                self.jukebox_inserted(pos);
            }
        }
    }
    fn roll_back(&mut self, mut level: Level) {
        self.roll_back_in_flight(&mut level);
        self.scratch_roll_back(std::mem::take(&mut level.scratch_kept));
        // Discard deferred effects before undoing tentative action storage.
        level.after.clear();
        // Each mob's equipment goes back as it was, and the attribute map is
        // made over it again (arismoko/horizon#932).
        let equipment = std::mem::take(&mut level.equipment);
        for (id, kept) in equipment {
            match kept {
                KeptEquipment::Mob(stacks) => {
                    let Some(mob) = self.mobs.iter_mut().find(|m| m.id == id && !m.removed) else {
                        continue;
                    };
                    for (slot, stack) in stacks.into_iter().enumerate() {
                        mob.set_equipment_stack(slot, stack);
                    }
                    self.collect_mob_equipment_attributes(id);
                }
                // An armor stand keeps no live attribute map of its gear; the
                // plain write puts its slots back as they were.
                KeptEquipment::Stand(stacks) => {
                    let Some(stand) = self.armor_stands.iter_mut().find(|a| a.id == id) else {
                        continue;
                    };
                    for (slot, stack) in stacks.into_iter().enumerate() {
                        stand.equipment.set(slot, stack);
                    }
                }
            }
        }

        for (pos, kept) in level.block_entities {
            // A block write the transaction doesn't keep (`LevelRef::set_block` stores at once)
            // put another block there: the old block entity and what it kept stay gone, as
            // vanilla's `setBlock` drops a block entity its new block can't hold.
            let block = match level.blocks.get(&pos) {
                Some(&kept_block) => kept_block,
                None => self.world.block(pos.0, pos.1, pos.2),
            };
            if kept.entity.is_some() && !self.same_block(kept.block, block) {
                continue;
            }
            // Another block entity than the kept one, where such a write replaced the block (stone,
            // then a chest again), is that write's: it and its own side data stay.
            if level.unjournaled_blocks.contains(&pos)
                && self.world.block_entities.generation(&pos) != kept.generation
            {
                continue;
            }
            match (&kept.entity, self.world.block_entities.get_mut(&pos)) {
                (Some(entity), Some(now)) => {
                    *now = entity.clone();
                    self.world
                        .block_entities
                        .restore_generation(pos, kept.generation.unwrap());
                }
                // One this transaction removed comes back.
                (Some(_), None) if level.removed_block_entities.contains(&pos) => {
                    self.restore_removed_block_entity(pos, &kept);
                }
                (None, Some(_)) => {
                    self.world.block_entities.remove(&pos);
                }
                _ => {}
            }
            self.world
                .block_entities
                .put_back_attachments(pos, kept.generation, kept.attachments);
            match kept.name {
                Some(name) => self.world.block_names.insert(pos, name),
                None => self.world.block_names.remove(&pos),
            };
            self.world.set_block_entity_extras(pos, kept.extras);
            match kept.hopper {
                Some(hopper) => self.hoppers.insert(pos, hopper),
                None => self.hoppers.remove(&pos),
            };
            let at = [pos.0, pos.1, pos.2];
            match kept.gateway {
                Some(gateway) => self.be_anims.gateway_servers.insert(at, gateway),
                None => self.be_anims.gateway_servers.remove(&at),
            };
        }
        // After the whole entities: a slot kept here was kept before any whole capture of its
        // entity at this depth, so its stack is the older one. Only into the block entity it
        // was taken from: one a write replaced (a `set_block` in the transaction) is left as is.
        for ((pos, slot), kept) in level.slots {
            if self.world.block_entities.generation(&pos) != kept.generation {
                continue;
            }
            if let Some(target) = self
                .world
                .block_entities
                .get_mut(&pos)
                .and_then(|entity| entity.slots_mut().get_mut(slot))
            {
                *target = kept.stack;
                #[cfg(test)]
                if let Some(trace) = &self.transactions.trace {
                    trace
                        .lock()
                        .unwrap()
                        .push(format!("restore:{},{},{}:{slot}", pos.0, pos.1, pos.2));
                }
            }
        }
        let bottom_quart = self.world.bottom_y() >> 2;
        for ((qx, qy, qz), biome) in level.biomes {
            self.world.chunks.mutate_chunk((qx >> 2, qz >> 2), |chunk| {
                std::sync::Arc::make_mut(chunk).set_biome_cell(
                    qx & 3,
                    qy - bottom_quart,
                    qz & 3,
                    biome,
                );
            });
        }
        for (pos, state) in level.blocks {
            self.world.set_stored(pos.0, pos.1, pos.2, state);
        }
        for (chunk, randoms) in level.composter_randoms {
            self.transactions
                .composter_randoms
                .entry(chunk)
                .or_default()
                .extend(randoms);
        }
        for (id, kept) in level.entities {
            self.edit_entity_slots(id, |slots, _| {
                for (slot, kept) in slots.iter_mut().zip(kept) {
                    *slot = kept;
                }
            });
        }
        for (id, len) in level.mob_lengths {
            if let Some(m) = self.mobs.iter_mut().find(|m| m.id == id) {
                m.extra.items.truncate(len);
            }
        }
        for (id, kept) in level.item_entities {
            if let Some(e) = self.dropped.iter_mut().find(|e| e.id == id) {
                e.stack = kept;
            }
        }
        if let Some(host) = self.lan.as_mut() {
            host.hub.guests.update_all(|g| {
                if let Some(kept) = level.menus.get(&g.conn).filter(|_| g.placed) {
                    g.ender_items.clone_from(&kept.ender_items);
                    g.craft_grid.clone_from(&kept.craft_grid);
                    g.native_menu.clone_from(&kept.native_menu);
                }
            });
        }
        for (holder, kept) in level.attachments {
            if let Ok(map) = self.attachment_slot(holder, mod_api::AttachmentAccess::Existing) {
                map.replace_contents(kept.contents);
                if !kept.indexed {
                    map.unbind_index();
                }
            }
            if !kept.indexed
                && let Holder::Entity(id) = holder
                && let Some(id) = std::num::NonZeroU32::new(id)
            {
                self.with_resident_slot(&self.dim.key(), id, |slot| {
                    *slot = Default::default();
                });
            }
        }
        self.restore_travelled(std::mem::take(&mut level.travelled));
        // After the maps: putting a chunk's map back marks it again.
        for (chunk, mark) in level.chunk_marks {
            self.world.modified.restore(chunk, mark);
        }
        for (id, kept) in level.mob_health {
            if let Some(mob) = self.mobs.iter_mut().find(|m| m.id == id) {
                mob.health = kept.health;
                mob.absorption = kept.absorption;
                mob.needs_sync = kept.needs_sync;
                mob.death_time = kept.death_time;
                mob.death_canceled = kept.death_canceled;
                if kept.processed {
                    self.died.insert(id);
                } else {
                    self.died.remove(&id);
                }
            }
        }
        for (uuid, kept) in level.player_health {
            // Restoration must also reach a body tentatively set to zero health:
            // native_as_player deliberately refuses dead bodies for public writes.
            let target = if uuid == self.native_acting_id() {
                Some(super::commands::Target::Player)
            } else {
                self.lan
                    .as_ref()
                    .and_then(|host| host.hub.holder_guest(uuid, self.dim.id()))
                    .map(|guest| super::commands::Target::Guest(guest.conn))
            };
            if let Some(target) = target {
                self.for_player(target, |g| {
                    if let Some(player) = g.player.as_mut() {
                        player.health.data = kept.data;
                        player.events.truncate(kept.events_len);
                        player.health.dead = kept.dead;
                    }
                    if let Some((conn, canceled, time)) = kept.guest
                        && let Some(host) = g.lan.as_mut()
                        && let Some(gi) =
                            host.hub.guests.iter().position(|guest| guest.conn == conn)
                    {
                        host.hub.guests.update(gi, |guest| {
                            guest.death_canceled = canceled;
                            guest.death_time = time;
                        });
                    }
                });
            }
        }
        level.actions.rollback_in(self);
        for (uuid, kept) in level.players {
            self.native_as_player(uuid, |g| {
                g.ender_items = kept.ender_items;
                g.level.player_extra = kept.player_extra;
                g.inventory = kept.inventory;
                g.armor = kept.armor;
                g.offhand = kept.offhand;
                g.equipment = kept.equipment;
                g.carried = kept.carried;
            });
        }
    }
}

include!("transactions/item_entity.rs");


#[cfg(test)]
mod staged_tests {
    use super::{After, Level};

    fn changed(level: &Level) -> Vec<(i32, i32, i32)> {
        level
            .after
            .iter()
            .map(|after| match after {
                After::Changed(pos) => *pos,
                _ => unreachable!("only `Changed` is staged here"),
            })
            .collect()
    }

    fn with_staged() -> Level {
        let mut level = Level::default();
        level.after.push(After::Changed((0, 0, 0)));
        level.staged.borrow_mut().push(After::Changed((1, 0, 0)));
        level.staged.borrow_mut().push(After::Changed((2, 0, 0)));
        level
    }

    #[test]
    fn what_a_shared_host_staged_follows_the_commit_in_order() {
        let mut level = with_staged();
        level.settle_staged(true);
        assert_eq!(changed(&level), [(0, 0, 0), (1, 0, 0), (2, 0, 0)]);
    }

    #[test]
    fn what_a_shared_host_staged_is_dropped_by_an_abort() {
        let mut level = with_staged();
        level.settle_staged(false);
        assert_eq!(changed(&level), [(0, 0, 0)]);
        // Nothing is left to run at a later close either.
        level.settle_staged(true);
        assert_eq!(changed(&level), [(0, 0, 0)]);
    }
}

#[cfg(test)]
mod tests {
    
    
    
    
    
    
    

}

