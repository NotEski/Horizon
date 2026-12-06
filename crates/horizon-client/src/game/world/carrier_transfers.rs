//! Carrier transfers in the server's game: the fences that hold the
//! world's cells and the carrier still while an operation is between
//! prepared and committed, and the assembly that runs at a tick
//! boundary (issue arismoko/horizon#2413, slice 2 part C).
//!
//! A transfer is one synchronous call on the server's thread at a tick
//! boundary: no tick runs between `prepared` and `committed`, so routes
//! without their own fence chokepoint (the player's manual block
//! placement, guest container clicks, attachment writes) cannot
//! interleave today. If the commit ever becomes asynchronous, those
//! routes need chokepoints of their own.
//!
//! The fences are one set of locked world cells plus locked carriers on
//! the server's level. Each refusal route is checked at one chokepoint:
//! breaking (`Game::break_block`), every mod write through the level's
//! write gate (`native_level_write_allowed`), pistons
//! (`Game::allow_piston_move`) and block-entity container opening
//! (`refuse_locked_container`). With no operation in flight the check is
//! one load of an empty set.

use crate::carrier_store::Store;
use crate::game::Game;

impl Game<'_> {

    /// The world's carrier state at open (`Game::load_world_state`):
    /// the store's first-use gate reads the data folder's existence
    /// now — a folder created later this session (by the first save)
    /// does not pass for an old one — and a transfer that never
    /// finished recovers before the first tick and any player. A
    /// refusal fails the open, and no save runs after it.
    pub(in crate::game) fn carrier_world_opened(&mut self) -> crate::Result<()> {
        self.world.carrier_data_existed_at_open = self.world_root.join("data").is_dir();
        self.carrier_retention_snapshot = match Store::open(&self.world_root) {
            Ok(crate::carrier_store::Opened::Live(store)) => store.retention_snapshot(),
            Ok(crate::carrier_store::Opened::NeverUsed) => Vec::new(),
            Err(error) => {
                self.world.carrier_fences.mark_broken();
                return Err(format!("world load refused: {error}").into());
            }
        };
        let result = self.carrier_recover_all_levels();
        if result.is_err() {
            self.world.carrier_fences.mark_broken();
        }
        result
    }

    /// `Game::break_block` behind the carrier fence: a cell held
    /// between prepared and committed refuses before the break runs.
    pub(in crate::game) fn carrier_break_block(&mut self, pos: [i32; 3]) -> crate::Result<()> {
        if self.world.carrier_fences.locks_cell(&pos) {
            return Err("a carrier transfer holds this cell".into());
        }
        self.player_break_block(pos).map(|_| ())
    }

    /// Recovers the world's carrier store at open, before any chunk
    /// ticks and before any player joins: the level in place first, then
    /// every parked level through the same enter/return route the
    /// autosave uses. A refusal fails the world's load with a clear
    /// message — and nothing saves after it: the open itself aborts,
    /// while the store stays exactly as recovery found it.
    pub(crate) fn carrier_recover_all_levels(&mut self) -> crate::Result<()> {
        // No pending operation: no level is touched at all.
        let dimension = match crate::carrier_store::Store::open(&self.world_root) {
            Ok(crate::carrier_store::Opened::Live(store)) => {
                match store.journal().in_progress.as_ref() {
                    Some(op) => op.dimension.clone(),
                    // No pending operation — but retention still runs: the
                    // production cleanup clears finished disassemblies'
                    // tombstones and orphaned files at every open.
                    None => {
                        self.carrier_cleanup();
                        return Ok(());
                    }
                }
            }
            Ok(crate::carrier_store::Opened::NeverUsed) => return Ok(()),
            Err(error) => return Err(format!("world load refused: {error}").into()),
        };
        // Recovery enters the operation's own dimension and no other: a
        // transfer in the Nether recovers in the Nether even when the
        // world opens in the Overworld with the Nether not parked -
        // enter_level opens an unheld level on demand. A dimension id
        // the world cannot hold at all refuses the load.
        let target = match dimension.as_str() {
            "minecraft:overworld" => crate::game::Dim::Overworld,
            "minecraft:the_nether" => crate::game::Dim::Nether,
            "minecraft:the_end" => crate::game::Dim::End,
            _ => match crate::game::Dim::extra(&dimension) {
                Some(dim) => dim,
                None => {
                    return Err(format!(
                        "world load refused: the pending carrier operation names \
                         {dimension}, which this world does not hold"
                    )
                    .into());
                }
            },
        };
        let back = self.dim;
        if target != back {
            self.enter_level(target).map_err(|e| {
                format!("world load refused: carrier recovery could not enter {dimension}: {e}")
            })?;
        }
        let recovered = self.carrier_recover_current();
        if target != back {
            self.enter_level(back).map_err(|e| {
                format!("world load refused: recovery could not return from {dimension}: {e}")
            })?;
        }
        recovered.map_err(|e| format!("world load refused: {e}"))?;
        // Production cleanup, as every open runs it: orphans, stale
        // operation files and tombstones of durably deleted carriers
        // clear here. New session deletions remain bounded by the journal's
        // capacity, not by an assumption that unlink is durable.
        self.carrier_cleanup();
        Ok(())
    }

    /// Cleans the store by the valid journal — the validated cleanup of
    /// the storage layer, run from world open. Errors are logged and
    /// swallowed: cleanup is retention work, never a load refusal.
    fn carrier_cleanup(&mut self) {
        let mut store = match crate::carrier_store::Store::open(&self.world_root) {
            Ok(crate::carrier_store::Opened::Live(store)) => store,
            _ => return,
        };
        if let Err(error) = store.cleanup() {
            log::warn!("carrier store cleanup: {error}");
        }
    }

    /// Recovers the level in place: no store means nothing to do; a live
    /// store's in-progress operation replays against this level's region
    /// directory, and only if the operation names this level.
    fn carrier_recover_current(&mut self) -> Result<(), String> {
        let mut store = match crate::carrier_store::Store::open(&self.world_root) {
            Ok(crate::carrier_store::Opened::Live(store)) => store,
            Ok(crate::carrier_store::Opened::NeverUsed) => return Ok(()),
            Err(error) => return Err(error.to_string()),
        };
        if store.journal().in_progress.is_none() {
            return Ok(());
        }
        // SaveDir::root is the dimension folder; the regions live in its
        // region/ child.
        let region = self.save.root.join("region");
        let states = crate::carrier_store::RegistryStates::new(self.pack.assets.registry);
        crate::carrier_store::recover(&mut store, &region, &states, self.dim.id())
            .map(|_| ())
            .map_err(|e| e.to_string())
    }

}

#[cfg(test)]
mod tests {
    use super::*;
    
    
    
    
    

    /// The arismoko/horizon#2488 obligation is what autosave and `save-all` refuse on:
    /// holding it refuses, releasing it admits again.
    #[test]
    fn the_save_obligation_gates_saves() {
        use horizon_client::join_seq::visibility::{PassLease, passes_settled};
        let _lease = PassLease::enter();
        assert!(!passes_settled());
        assert!(Game::admit_entity_save().is_err());
        drop(_lease);
        assert!(passes_settled());
        assert!(Game::admit_entity_save().is_ok());
    }

}
