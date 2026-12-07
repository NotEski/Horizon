//! The `merchant_trade_selected` hook: declarations the mod API generator reads (see `hooks/mod.rs`).
// catalog-order: 0580

pub trait Hooks {
    /// A server player selected offer `index` in the trading screen a mod opened for them with
    /// `PlayerRef::open_merchant` (no villager behind it), after the screen has updated: the
    /// payments were moved into the trade slots as the selection does. `window` is the id
    /// `open_merchant` returned, so a mod with several screens open knows which is meant, and
    /// `index` the offer's position in the list it opened with. A villager's selection is
    /// `trade_select`'s, which is told for both. The player's state is not swapped in.
    /// Server-side.
    #[hook(
        side = "server",
        contract = "listen",
        neoforge = "none (NeoForge has no such event)",
        paper = "TradeSelectEvent"
    )]
    fn merchant_trade_selected(player: u128, window: i32, index: i32);
}
