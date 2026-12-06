//! What a server mod's diagnostics read (a profiler's mob costs, PacketEvents' counters): the
//! time each mob type takes and each player's packets. Nothing is kept unless a mod asks.
use super::{Game, native_server::PlayerRead};
use horizon_client::lan::packet_counts;
use mod_api::{MobTickCost, PacketCount, PlayerRef};

impl Game<'_> {
    /// The mod's own mob tick sampling (`tick_profile::set_mod_sampling`), apart from the
    /// report's. False on a client.
    pub(super) fn mob_cost_sampling(&mut self, on: bool) -> bool {
        if !self.is_logical_server() {
            return false;
        }
        super::tick_profile::set_mod_sampling(on);
        true
    }
    /// What the mod's sampling summed since the last call, costliest first. Empty on a client.
    pub(super) fn take_mob_costs(&mut self) -> Vec<MobTickCost> {
        if !self.is_logical_server() {
            return Vec::new();
        }
        super::tick_profile::take_mod()
            .into_iter()
            .map(|c| MobTickCost::new(c.dimension.to_owned(), c.kind, c.nanos, c.mob_ticks))
            .collect()
    }
    /// The server's packet counting switch (`packet_counts::set_counting`). False on a client.
    pub(super) fn count_packets(&mut self, on: bool) -> bool {
        if !self.is_logical_server() {
            return false;
        }
        packet_counts::set_counting(on);
        true
    }
    /// The server stopped: packet counting and the mod's mob sampling go off, so they cannot carry
    /// into a later server of this process.
    pub(in crate::game) fn stop_mod_diagnostics(&mut self) {
        packet_counts::set_counting(false);
        super::tick_profile::set_mod_sampling(false);
    }
    /// A connected player's packet counts since the last take. None on a client, for a stale
    /// or unavailable player and for one with no connection.
    pub(super) fn player_take_packet_counts(
        &mut self,
        player: PlayerRef,
    ) -> Option<Vec<PacketCount>> {
        if !self.is_logical_server() {
            return None;
        }
        let conn = match self.player_handle_read(player)? {
            PlayerRead::Acting { .. } => self.lan_acting?,
            PlayerRead::Guest(g) => g.conn,
        };
        let guest = self.lan.as_ref()?.hub.guest(conn)?;
        if guest.is_fake() {
            return None;
        }
        Some(
            guest
                .sender
                .packet_counts
                .take()
                .into_iter()
                .map(|(outbound, id, c)| PacketCount::new(outbound, id, c.packets, c.bytes))
                .collect(),
        )
    }
}

#[cfg(test)]
mod tests {
    
    

}
