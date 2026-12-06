//! `player_latency`: the ping the Tab list shows for a player.
use super::Game;
use mod_api::PlayerRef;
use std::sync::atomic::Ordering;

impl Game<'_> {
    /// The player's keep-alive latency in milliseconds
    /// (`ServerCommonPacketListenerImpl.latency`), 0 for an acting player with no known
    /// connection; None for a stale or unavailable player.
    pub(super) fn player_latency(&self, player: PlayerRef) -> Option<i32> {
        if let Some(guest) = self.online_player_record(player) {
            return Some(guest.latency.load(Ordering::Relaxed));
        }
        (self.native_acting_player() == Some(player)).then_some(0)
    }
}

#[cfg(test)]
mod tests {
    
    

}
