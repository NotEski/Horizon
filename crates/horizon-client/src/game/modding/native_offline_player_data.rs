//! A saved player file (`players/data/<uuid>.dat`) read and written whole for native server mods,
//! for a player who is not online: the vanilla player compound `PlayerDataStorage` keeps.
use super::Game;
use horizon_client::{
    lan::playerdata,
    save::{read_dat, write_dat},
};
use horizon_core::nbt::{Compound, Tag};
use mod_api::OfflinePlayerDataRefusal;

impl Game<'_> {
    /// Whether the player `uuid` is connected here: the host's own player or a guest.
    fn offline_player_online(&self, uuid: u128) -> bool {
        // The owner is not in the hub's guests, and `player` skips them while a guest is acting.
        self.level.player_uuid.map(playerdata::ints_uuid) == Some(uuid)
            || self.player(uuid).is_some()
            || self
                .lan
                .as_ref()
                .is_some_and(|host| host.hub.guests.iter().any(|g| g.uuid == uuid))
    }

    /// The player file of `uuid` as a compound, None for no file, a file that is not a compound,
    /// a client or a remote world.
    pub(super) fn offline_player_data(&self, uuid: u128) -> Option<Compound> {
        if self.remote.is_some() {
            return None;
        }
        match read_dat(&playerdata::path(&self.world_root, uuid))? {
            Tag::Compound(data) => Some(data),
            _ => None,
        }
    }

    /// Replaces the player file of `uuid` with `data`, refusing while the player is connected.
    pub(super) fn set_offline_player_data(
        &mut self,
        uuid: u128,
        data: Compound,
    ) -> Result<(), OfflinePlayerDataRefusal> {
        if self.remote.is_some() || self.lan.is_none() {
            return Err(OfflinePlayerDataRefusal::NoServer);
        }
        if self.offline_player_online(uuid) {
            return Err(OfflinePlayerDataRefusal::Online);
        }
        playerdata::directory(&self.world_root);
        let path = playerdata::path(&self.world_root, uuid);
        let written = write_dat(&path, Tag::Compound(data));
        if written.is_err() {
            // `write_dat` moves the old file to its backup before the new one goes in: a write
            // that failed in between must not leave the player with no file.
            let backup = path.with_extension("dat_old");
            if !path.exists() && backup.exists() {
                let _ = std::fs::rename(backup, &path);
            }
        }
        written.map_err(|_| OfflinePlayerDataRefusal::Write)
    }
}

#[cfg(test)]
mod tests {
    
    

}
