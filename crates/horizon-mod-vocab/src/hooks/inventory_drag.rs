//! The `inventory_drag` hook: declarations the mod API generator reads (see `hooks/mod.rs`).

pub trait Hooks {
    /// Paper's `InventoryDragEvent`: a player's stack dragged over several slots (`ClickType.QUICK_CRAFT`)
    /// of their inventory menu (`window` 0), an open block container menu or a menu a mod opened,
    /// asked on the server once, when the drag ends and before the game spreads the stack
    /// (`ServerGamePacketListenerImpl.handleContainerClick`). `kind` is the drag's type (0 the stack
    /// split evenly, 1 one item per slot, 2 a creative clone), `slots` the menu slots the drag
    /// collected (the menu's own first, then the player's inventory), `carried` the stack on the
    /// cursor. Set `canceled` and nothing moves: the drag ends empty, and the whole menu and the
    /// cursor go back to the player's client. A drag that is not canceled goes on exactly as
    /// before. The start and each slot added are not asked. A spectator's or a dead player's drag is
    /// not asked. Server-side.
    ///
    /// `inventory_drag(host, event)` is the drag counterpart of `container_click` and `menu_click`.
    /// A menu that must stay as it is cancels every drag, and a guard that keeps stacks out of
    /// certain slots reads `event.slots`. `event.player` is the dragging player's UUID.
    #[hook(
        side = "server",
        contract = "cancel",
        out = "canceled",
        cancellable = true,
        neoforge = "none (NeoForge has no event for a container drag)"
    )]
    fn inventory_drag(
        player: u128,
        window: i32,
        kind: i32,
        slots: &[i32],
        carried: Option<&ItemStack>,
        canceled: &mut bool,
    );
}
