//! The `block_changed_by` hook: declarations the mod API generator reads (see `hooks/mod.rs`).

pub trait Hooks {
    /// `block_changed` for a change made while a player acts: the same moment and the same
    /// `dimension`, `pos`, `old` and `new`, plus `player`, the uuid of the guest (or dedicated
    /// server player) whose action is being carried out. It is told for the block the player
    /// placed, broke or filled with a bucket and equally for what that action sets off in the
    /// same turn (a piston the player powered, a door they opened), so it names who caused the
    /// change, not who stands beside it. A change nobody acts on (fire, mobs, fluid flow, the
    /// world tick) is told by `block_changed` only. Heard right after `block_changed`, before
    /// block side effects and neighbour updates. No player state is swapped in. Server-side.
    #[hook(
        side = "server",
        contract = "listen",
        target = "horizon_client::game::native_hooks::base::GameLevel<'_>::native_block_changed_by",
        neoforge = "none (NeoForge has no set-block event; BlockEvent.EntityPlaceEvent and BreakBlockEvent name the player but fire before the write)"
    )]
    fn block_changed_by();
}
