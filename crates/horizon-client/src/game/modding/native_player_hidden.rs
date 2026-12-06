//! `player_hidden`: reads back what `player_hide` set.
use super::Game;
use mod_api::PlayerRef;

impl Game<'_> {
    /// The level `player_hide` hides the player from, None when shown. The outer None is a
    /// stale world epoch or a client.
    pub(super) fn player_hidden(&self, player: PlayerRef) -> Option<Option<u8>> {
        if self.native_lifecycle.epoch() != Some(player.entity().epoch()) {
            return None;
        }
        let host = self.lan.as_ref()?;
        Some(host.hub.hidden.get(&player.uuid()).copied())
    }
}

#[cfg(test)]
mod tests {
    

}
