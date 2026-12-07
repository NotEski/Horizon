//! The `menu_click` hook: declarations the mod API generator reads (see `hooks/mod.rs`).

pub trait Hooks {
    /// Paper's `InventoryClickEvent` for a click in a menu a mod opened (`open_menu`, `open_player_menu`
    /// and the like), asked on the server before the game or `menu_clicked` acts on it
    /// (`ServerGamePacketListenerImpl.handleContainerClick`). `slot` is the menu slot the packet names
    /// (the menu's own first, then the player's inventory; -999 outside the window), `button` and
    /// `mode` are its button and `ClickType` id (0 pickup, 1 quick move, 2 swap, 3 clone, 4 throw,
    /// 6 pickup all). `carried` is the stack on the cursor, `clicked` the stack the client was last
    /// sent for that slot; either is none when empty. Set `canceled` and nothing runs: the click is
    /// not told to `menu_clicked`, a mod's backed slots do not answer it, and the whole menu and the
    /// cursor go back to the player's client (`sendAllDataToRemote`). A click that is not canceled
    /// goes on exactly as before. A drag (`mode` 5) is `inventory_drag`'s. A spectator's or a dead
    /// player's click is not asked, as it changes nothing. Server-side.
    ///
    /// `menu_click(host, event)` lets a mod veto a click in its own menu before anything acts on it,
    /// as `container_click` does for the player's inventory and block containers. A menu that wants
    /// every click to do nothing (a read-only view, a button page) returns `Flow::Cancel` for all of
    /// them. `event.player` is the clicking player's UUID, and the usual player helpers reach them
    /// (their state is swapped in).
    #[hook(
        side = "server",
        contract = "cancel",
        out = "canceled",
        cancellable = true,
        neoforge = "none (NeoForge has no event for a container click)"
    )]
    fn menu_click(
        player: u128,
        window: i32,
        slot: i32,
        button: i32,
        mode: i32,
        carried: Option<&ItemStack>,
        clicked: Option<&ItemStack>,
        canceled: &mut bool,
    );
}
