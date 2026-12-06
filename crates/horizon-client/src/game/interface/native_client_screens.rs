//! A client mod's screen control (`ClientHost::close_screen` and
//! `ClientHost::open_inventory`) and the sign it edits
//! (`ClientHost::sign_editor`): the same paths Escape and the inventory key
//! take, so the packets and follow-ups are vanilla's.
use super::Game;
use crate::game::Screen;
use mod_api::{BlockPos, SignEditView};
use winit::keyboard::KeyCode;

impl Game<'_> {
    /// `Minecraft.setScreen` through Escape for a container screen, and the
    /// screen's own close for any other: Escape closes a container with the
    /// menu's `ServerboundContainerClosePacket` first (a bare local close would
    /// leave the server's menu open), while a pause menu closes to the game.
    /// The sign editor is an overlay beside the screen, and Escape on it sends
    /// its `ServerboundSignUpdatePacket` like any other close. False when no
    /// screen is open, and for the death screen, which Escape does not close.
    pub(in crate::game) fn close_screen(&mut self) -> bool {
        if self.player.is_none() {
            return false;
        }
        if self.sign_edit.is_some() {
            self.close_sign_editor();
            return true;
        }
        if self.screen == Screen::Playing {
            return false;
        }
        let before = self.screen;
        // The Escape path itself, so every screen's own close and follow-ups
        // (and the screen hooks' closing notices) are exactly the key's.
        let _ = self.key_pressed(KeyCode::Escape, KeyCode::Escape);
        self.screen != before
    }
    /// `Minecraft.handleKeybinds` for `key.inventory`: the player's inventory
    /// opens locally and nothing is sent (the player menu is always open on the
    /// server), or, riding a vehicle with its own inventory, the key queues the
    /// open-inventory player command instead (`ServerboundPlayerCommandPacket`,
    /// sent at the player's next tick as the key's press is). False with a
    /// screen already open, for a spectator, in a portal transition, or with no
    /// world.
    pub(in crate::game) fn open_inventory(&mut self) -> bool {
        if self.player.is_none()
            || self.screen != Screen::Playing
            || self.sign_edit.is_some()
            || self.spectator()
            || self.in_portal_transition()
        {
            return false;
        }
        let vehicle = self.riding_mount_with_menu() || self.riding_chest_boat();
        let _ = self.key_pressed(KeyCode::KeyE, KeyCode::KeyE);
        vehicle || self.screen != Screen::Playing
    }
    /// `AbstractSignEditScreen`'s sign: its block position and the side the
    /// editor is on. None when no sign editor is open, or outside a world.
    pub(in crate::game) fn sign_editor(&self) -> Option<SignEditView> {
        self.player.as_ref()?;
        let edit = self.sign_edit.as_ref()?;
        Some(SignEditView {
            pos: BlockPos::new(edit.pos.0, edit.pos.1, edit.pos.2),
            front: edit.front,
        })
    }
}


