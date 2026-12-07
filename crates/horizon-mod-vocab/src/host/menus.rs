//! Host method declarations; access defaults and game forwarders are generated.
#![allow(unused_variables)]
use crate::*;
/// The server host's methods of the `menus` area, implemented by the game and reached through [`ServerHost`].
#[horizon_mod_api_macros::host_area]
pub trait MenusServerHost {
    /// Side: server.
    /// Opens a chest menu of `rows` rows (1 to 6) titled `title` for the
    /// player, showing `items` (by slot, padded with empty ones), in place of
    /// the menu they had open: its window id, a new one each time
    /// (`ServerPlayer.openMenu`). The old menu closes as a close does, its
    /// cursor stack going back to the player's inventory; `replace` says
    /// whether the client is first sent a close for it
    /// (`MenuProvider.shouldTriggerClientSideContainerClosingOnOpen`).
    /// `MenuReplace::InPlace` changes the title and rows without the client
    /// centring the mouse again. Packets for the old window are ignored. The
    /// items of an open menu change through its slots (`menu`), not by
    /// opening it again.
    #[access(WorldOnly)]
    fn open_menu(
        &mut self,
        uuid: u128,
        rows: u8,
        title: Text,
        items: Vec<Option<ItemStack>>,
        replace: MenuReplace,
    ) -> Result<Option<i32>, StackWriteError>;
    /// Side: server.
    /// Side: server.
    /// Opens a menu showing another player's live storage, `kind` of `target`, titled `title`, to
    /// `viewer`, in place of the menu they had open (the window id, a new one each time;
    /// `replace` as for `open_menu`). The slots are the target's own: what a click moves is
    /// moved in the target's inventory or ender chest at once, by the vanilla click rules
    /// (cursor, shift click, number keys, double click, drag, throws that drop at the viewer),
    /// and what the target does meanwhile shows in the menu on the next tick. The mod's
    /// `menu_click` hook may veto any click (a read-only view); `menu_clicked` is not told of
    /// these clicks, since the game runs them. `menu_closed` is told when it closes, which it
    /// also does when the target leaves. The armour and off hand slots take any stack. Refused,
    /// with the old menu left as it was, as `PlayerViewRefusal` says. `Ok(None)` when no window
    /// could be opened. Read the owner back with `MenuRef::owner`.
    #[access(WorldOnly)]
    fn open_player_view(
        &mut self,
        viewer: u128,
        target: u128,
        kind: PlayerViewKind,
        title: Text,
        replace: MenuReplace,
    ) -> Result<Option<i32>, PlayerViewRefusal>;
    /// Side: server.
    /// `open_player_view` for the target's inventory with more of the menu shown: a six-row
    /// chest (`minecraft:generic_9x6`) whose slots 0 to 44 are the inventory view's and whose
    /// slots 45 to 49 are what `extras` names (the cursor stack, the 2x2 crafting grid or the
    /// workstation the target has open; the slots it leaves out show nothing and take no
    /// click). The cursor and the grid follow the
    /// vanilla click rules like the rest: a stack put at 45 becomes the target's cursor, one put
    /// in the grid goes into their crafting grid, and the target's screen is updated if they
    /// have no other menu open. The grid's result is shown at slot 50 and can be taken: the
    /// click crafts as the viewer (the ingredients leave the target's grid, the product goes to
    /// the viewer's cursor or inventory, and the viewer's recipe book and statistics count it);
    /// a click that changes the target's grid clears their result until the game makes it again.
    /// `PlayerViewExtras::Workstation` shows the own slots of the anvil, grindstone, smithing
    /// table, stonecutter, loom, cartography table, enchanting table, beacon, furnace, blast
    /// furnace or smoker the target has open at 46 to 49, inputs first, then the result, and
    /// follows it as the target changes it or opens another. A click on them is the game's
    /// workstation click with the viewer's inventory, cursor, levels and hooks (the viewer pays an
    /// anvil's levels and a shift click goes to the viewer's inventory), and the target's menu
    /// is sent what it changed. The slots show nothing and take no click while the target has no
    /// such menu open.
    /// Refused as `open_player_view` is, with the old menu left as it was. Read the owner back
    /// with `MenuRef::owner`: it answers `PlayerViewKind::Inventory`.
    #[access(WorldOnly)]
    fn open_player_view_extras(
        &mut self,
        viewer: u128,
        target: u128,
        extras: PlayerViewExtras,
        title: Text,
        replace: MenuReplace,
    ) -> Result<Option<i32>, PlayerViewRefusal>;
    /// Side: server.
    /// The menu `open_menu` opened that the player has open as window
    /// `window` (the window id `open_menu`, `menu_clicked` and `menu_closed`
    /// give). Its slots are written as `ItemPlace::MenuSlot` in a
    /// transaction, and the client is sent each changed slot with the next
    /// tick's container sync (`AbstractContainerMenu.broadcastChanges`), as
    /// for any open menu. None for another window, a menu the game opened, or
    /// a player who isn't here.
    #[access(WorldOnly)]
    fn menu(&self, uuid: u128, window: i32) -> Option<MenuRef>;
    /// Side: server.
    /// Closes the player's native menu (a `menu_closed` follows).
    #[access(WorldOnly)]
    fn close_menu(&mut self, uuid: u128);
    /// Side: server.
    /// Replaces everything the player's open `open_menu` menu `window` shows with `items` (by
    /// slot, padded with empty ones, extra ones dropped, as `open_menu` takes them) and sends
    /// it at once as one `ClientboundContainerSetContentPacket`
    /// (`AbstractContainerMenu.sendAllDataToRemote`), without reopening the menu: the title,
    /// the cursor and the screen stay. Writing slots through `menu` sends each changed slot with
    /// the next tick's sync instead; this is the whole-contents form, for a page turned or a
    /// list rebuilt. Each refusal sends nothing and changes nothing, and is named by
    /// `MenuItemsRefusal`: `Client`, `NoPlayer` (no placed player of that UUID), `NotOpen`
    /// (`window` is not their open `open_menu` menu) and `Stack` (a stack the game's item
    /// conversion refuses).
    #[access(WorldOnly)]
    fn menu_set_items(
        &mut self,
        uuid: u128,
        window: i32,
        items: Vec<Option<ItemStack>>,
    ) -> Result<(), MenuItemsRefusal>;
}
/// The client host's methods of the `menus` area, implemented by the game and reached through [`crate::ClientHost`].
#[horizon_mod_api_macros::host_area]
pub trait MenusClientHost {
    /// Side: client.
    /// The local player in a logged-in client world.
    #[access(ClientSetup)]
    fn local_player(&self) -> Option<PlayerRef>;
    /// Side: client.
    /// The live menu shown by the current container screen (including the normal player
    /// inventory), or `None` without a supported open container screen. The creative
    /// screen is excluded: its tab slots cannot be addressed by normal menu clicks.
    #[access(WorldOnly)]
    fn screen_menu(&self) -> Option<MenuRef>;
}
/// The handles' reads of the `menus` area, implemented by the game and reached through [`Backend`].
// hidden: a handle's backend, reached through `Backend`; mods call the handle, never this trait
#[doc(hidden)]
#[horizon_mod_api_macros::host_area]
pub trait MenusBackend {
    /// Side: server.
    /// Container id (0 for the player's inventory menu).
    #[access(WorldOnly)]
    fn menu_container_id(&self, menu: MenuRef) -> Option<i32>;
    /// Side: server.
    /// Registry menu type; the inventory menu has no MenuType in vanilla.
    /// The outer None means an unavailable menu.
    #[access(WorldOnly)]
    fn menu_kind(&self, menu: MenuRef) -> Option<Option<String>>;
    /// Side: both.
    /// Number of slots in AbstractContainerMenu.slots.
    #[access(WorldOnly)]
    fn menu_slot_count(&self, menu: MenuRef) -> Option<usize>;
    /// Side: both.
    /// Full stack at a menu index. Outer None means unavailable or out of
    /// range; Some(None) means an empty slot. `slot` is the slot's position in the menu's slot
    /// list, vanilla's `Slot.index`, the number container click packets carry; vanilla has no other
    /// player-visible slot number. `menu_slot_backing` gives the index inside the backing container.
    #[access(WorldOnly)]
    fn menu_slot(&self, menu: MenuRef, slot: usize) -> Option<Option<ItemStack>>;
    /// Side: both.
    /// Carried (cursor) stack; outer None means unavailable.
    #[access(WorldOnly)]
    fn menu_carried(&self, menu: MenuRef) -> Option<Option<ItemStack>>;
    /// Side: server.
    /// Side: server.
    /// Whose inventory the menu shows: the viewer's own inventory menu or ender chest, or
    /// another player's storage a mod opened with `open_player_view`. `None` for every other
    /// menu (a chest, a furnace, a trade, a mod's own) and for a stale menu or a client's.
    /// Paper's `InventoryHolder` of a player's inventory, for a mod that audits which
    /// inventory a window is. Read-only.
    #[access(WorldOnly)]
    fn menu_owner(&self, menu: MenuRef) -> Option<MenuOwner>;
    /// Side: server.
    /// The storage menu slot `slot` shows (`Slot.container` and `getContainerSlot`): the
    /// player's inventory by `ENTITY_ITEMS` index (`InventoryMenu`'s armour slots 5..9 go head
    /// to feet), a block entity's or an entity's slot, the ender chest's, the crafting grid's
    /// or a mod's chest menu's.
    #[access(WorldOnly)]
    fn menu_slot_backing(&self, menu: MenuRef, slot: usize) -> Option<MenuSlotBacking>;
    /// Side: both.
    /// Total capacity for `stack` in menu slot `slot` (`Slot.mayPlace` and
    /// `Slot.getMaxStackSize`), including the item's own stack cap. This is not
    /// remaining space. `Some(0)` means insertion is refused, not necessarily
    /// that the slot is a result. `None` means unavailable or out of range; on
    /// the client this is a prediction for the open container screen.
    #[access(WorldOnly)]
    fn menu_slot_holds(&self, menu: MenuRef, slot: usize, stack: &ItemStack) -> Option<u32>;
    /// Side: server.
    /// Whether menu slot `slot` gives up what it holds (`Slot.mayPickup`): bound armour stays
    /// on outside creative.
    #[access(WorldOnly)]
    fn menu_slot_gives(&self, menu: MenuRef, slot: usize) -> Option<bool>;
}
/// The handles' client reads of the `menus` area, implemented by the game and reached through [`ClientBackend`].
// hidden: a handle's backend, reached through `ClientBackend`; mods call the handle, never this trait
#[doc(hidden)]
#[horizon_mod_api_macros::host_area]
pub trait MenusClientBackend {
    /// Side: client.
    /// The open inventory screen's slot boxes in menu slot order
    /// (`AbstractContainerScreen.leftPos`/`topPos` plus each `Slot.x`/`Slot.y`, 16x16). A box
    /// is `[x, y, width, height]` in GUI pixels, with `None` for a hidden slot.
    /// Returns `None` for a stale menu, another screen, or an inventory covered
    /// by the recipe book. The boxes follow the actual layout, including GUI
    /// scale and the recipe book's horizontal offset.
    #[access(WorldOnly)]
    fn menu_slot_boxes(&self, menu: MenuRef) -> Option<Vec<Option<[f32; 4]>>>;
    /// Side: client.
    /// Slot roles from the client layout and content menu declaration, in menu order.
    /// The length equals `slot_count`. Unknown roles are `Other`; these describe
    /// neither server backing nor rules for accepting items. Returns `None` outside
    /// a world, without an open menu, for stale/foreign menus or missing content types.
    /// Game types with no known slot count return `None`; workstations without
    /// classified layouts give all `Other` when their count is known. Creative returns the underlying inventory menu, not tab wrappers:
    /// read the screen type to distinguish them. Stable until the menu changes.
    /// Built per call with one Vec allocation and a table lookup; cache for the menu.
    #[access(WorldOnly)]
    fn menu_slot_kinds(&self, menu: MenuRef) -> Option<Vec<MenuSlotKind>>;
    /// Side: client.
    /// The menu index under the current GUI pointer, using the screen's own hit test
    /// (`AbstractContainerScreen.getHoveredSlot`). Hidden slots, creative tabs,
    /// a menu covered by the recipe book, and stale or foreign menus return `None`.
    /// Works whether the slot holds a stack or not.
    #[access(WorldOnly)]
    fn menu_hovered_slot(&self, menu: MenuRef) -> Option<usize>;
    /// Side: client.
    /// The local player's open merchant menu's offers, copied in display order
    /// (`MerchantMenu.getOffers`): the latest `ClientboundMerchantOffersPacket` the server
    /// sent for it (`MerchantMenu.setOffers`), what the merchant screen shows. Includes both
    /// payments, the result with its components, and the synchronized stock and price data;
    /// an offer the server sent out of stock has its uses at its maximum. Use
    /// [`MerchantOffer::cost_a_count`] for the adjusted first payment. Reading does not
    /// select or take a trade or send a packet.
    ///
    /// `Ok(None)` means the menu is stale, foreign, closed, or not a merchant menu.
    /// An open merchant menu without offers returns `Ok(Some(Vec::new()))`.
    /// Returns [`LevelReadError::Unavailable`] when the phase or backend cannot supply the
    /// read, or an offer cannot be converted to an API value.
    #[access(WorldOnly)]
    fn menu_merchant_offers(
        &self,
        menu: MenuRef,
    ) -> Result<Option<Vec<MerchantOffer>>, LevelReadError>;
}
/// The handles' client writes of the `menus` area, implemented by the game and reached through [`ClientBackendMut`].
// hidden: a handle's backend, reached through `Backend`; mods call the handle, never this trait
#[doc(hidden)]
#[horizon_mod_api_macros::host_area]
pub trait MenusClientBackendMut {
    /// Side: client.
    /// Submit clicks on the local player's live menu through normal prediction
    /// and `ContainerClick`. Slots use the same menu order as `slot`; `None`
    /// is outside (-999). All clicks are validated before any prediction or send.
    /// A drag expands to one complete quick-craft gesture.
    /// Refuses stale menus, invalid slots/hotbar indices, spectators, non-client hosts,
    /// the creative inventory screen and empty batches without changing items.
    /// True means submitted, not accepted by the server: its corrections win.
    #[access(WorldOnly)]
    fn menu_click(&mut self, menu: MenuRef, clicks: &[MenuClick]) -> bool;
    /// Side: client.
    /// Close the local player's open container screen as Escape does
    /// (`AbstractContainerScreen.onClose`, `LocalPlayer.closeContainer`): the
    /// server is told (`ContainerClose`) and the screen goes. Refuses stale
    /// menus, non-client hosts and a menu whose screen is not open, such as
    /// the inventory menu while playing. A server closes a menu with `close_container`.
    #[access(WorldOnly)]
    fn menu_close(&mut self, menu: MenuRef) -> bool;
    /// Side: client.
    /// Press button `button` of the local player's open menu as a click on
    /// one of its buttons does (`MultiPlayerGameMode.handleInventoryButtonClick`,
    /// `ContainerButtonClick`): the server's menu decides what it does
    /// (`clickMenuButton`, and `menu_button` for a mod's menu). For a client
    /// mod's own input on a menu's screen where `screen_click` doesn't come,
    /// such as a key or the wheel; no sound, that is the screen's. Refuses
    /// stale menus, non-client hosts and the inventory menu, which no server
    /// opened. True means sent, not that the menu took it.
    #[access(WorldOnly)]
    fn menu_click_button(&mut self, menu: MenuRef, button: i32) -> bool;
}
/// The handles' server writes of the `menus` area, implemented by the game and reached through [`Backend`].
// hidden: a handle's backend, reached through `Backend`; mods call the handle, never this trait
#[doc(hidden)]
#[horizon_mod_api_macros::host_area]
pub trait MenusBackendMut {
    /// Side: server.
    /// Close a player's open menu as `ServerPlayer.closeContainer` does, running the normal
    /// lifecycle once: the container's lid, a vehicle's or a trade's stand-in, the crafting,
    /// station and mount menus, the carried stack back to the inventory,
    /// `player_container_close`, then the client's window closed (`ContainerClose`). Refuses
    /// stale menus, clients, a player whose state is swapped in for a turn, and the player's own
    /// inventory menu, which is never closed. A client closes its own screen with `close`.
    #[access(WorldOnly)]
    fn menu_close_container(&mut self, menu: MenuRef) -> bool;
}
