//! `player_nickname`: reads back what `player_set_nickname` set.
use super::Game;
use mod_api::PlayerRef;

impl Game<'_> {
    /// The player's nickname, None when they have none; the outer None is a stale or
    /// offline player, or no server list.
    pub(super) fn player_nickname(&self, player: PlayerRef) -> Option<Option<String>> {
        let online = self.native_acting_player() == Some(player)
            || self.online_player_record(player).is_some();
        if !online {
            return None;
        }
        let host = self.lan.as_ref()?;
        Some(host.hub.nicknames.get(&player.uuid()).cloned())
    }
}

#[cfg(test)]
mod tests {
    

}
