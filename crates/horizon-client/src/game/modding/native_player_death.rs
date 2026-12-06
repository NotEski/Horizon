//! A server player's last death location for native mods, through a
//! `PlayerRef` (docs/modding/src/how-to/native-mods.md): `Player.getLastDeathLocation` and
//! `setLastDeathLocation`, as a `GlobalPos` (the dimension's key and the
//! block), so a death in a dimension that is not open still reads. It is kept
//! in the player's record (swapped into `level.last_death` for the player's
//! turn), saved as `LastDeathLocation`, and sent with their next respawn
//! packet, which is what the recovery compass follows. Players resolve
//! through the shared player-handle path (`native_server.rs`), so reads return
//! None for a stale handle, for a player who isn't online here or whose record
//! is swapped out, and when the player never died. A write needs a living
//! player (`native_as_player`), so it is refused inside `player_died`, where
//! the read still works.
use super::Game;
use horizon_core::position::BlockPos;
use mod_api::{GlobalPos, Identifier, PlayerRef};

impl Game<'_> {
    /// The dimension and block of the player's last death
    /// (`Player.getLastDeathLocation`).
    pub(super) fn player_last_death_location(&self, player: PlayerRef) -> Option<GlobalPos> {
        let (dimension, [x, y, z]) = self.native_player_last_death_record(player)?;
        let dimension = Identifier::parse(&dimension).ok()?;
        Some(GlobalPos::new(dimension, BlockPos::new(x, y, z)))
    }

    /// `Player.setLastDeathLocation`: stores where the player died, or
    /// forgets it for None. The client hears of it with the player's next
    /// respawn, as in vanilla. False in the cases a read gives None.
    pub(super) fn player_set_last_death_location(
        &mut self,
        player: PlayerRef,
        location: Option<GlobalPos>,
    ) -> bool {
        if self.player(player.uuid()) != Some(player) {
            return false;
        }
        let stored = location.map(|l| {
            let p = l.pos();
            (l.dimension().to_string(), [p.x, p.y, p.z])
        });
        let mut done = false;
        self.native_as_player(player.uuid(), |game| {
            game.level.last_death = stored;
            done = true;
        }) && done
    }
}

#[cfg(test)]
pub(in crate::game) mod tests {
    

    
    
    

    /// A placed guest record.
    pub(in crate::game) fn new_guest(conn: u32, uuid: u128) -> horizon_client::lan::guest::Guest {
        use horizon_client::lan::{Joined, PlayerSender, guest::Guest};
        use horizon_protocol::packets::configuration::ClientInformation;
        use std::sync::{Arc, atomic::AtomicI32, mpsc};

        let (tx, _rx) = mpsc::channel();
        let mut guest = Guest::new(
            Joined {
                conn,
                uuid,
                name: "guest".into(),
                properties: Vec::new(),
                info: ClientInformation::new(8),
                brand: String::new(),
                sender: PlayerSender::new(tx, Arc::default()),
                latency: Arc::new(AtomicI32::new(0)),
                address: "127.0.0.1:1".parse().unwrap(),
                expected: false,
            },
            20,
            [0.0; 3],
            8,
        );
        guest.placed = true;
        guest
    }

}
