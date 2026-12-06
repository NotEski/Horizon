//! The players of a level and of a chunk through `LevelRef::online_players` and
//! `ChunkRef::watchers` (docs/modding/src/how-to/native-mods.md, "Entity and level
//! handles"). Both name players by the same UUID enumeration the spawn code
//! reads, and resolve each through `Host::player`, so a guest's turn names its
//! player once and a player whose handle cannot resolve is left out.
use super::Game;
use mod_api::{ChunkRef, EntityRef, LevelRef, PlayerRef};

impl Game<'_> {
    /// `ServerLevel.players`: the online players of an open server level, each once.
    pub(super) fn level_online_players(&self, level: LevelRef) -> Option<Vec<PlayerRef>> {
        self.native_level_world(level)?;
        Some(
            self.level_player_uuids(level.dimension_id())
                .filter_map(|uuid| self.player(uuid))
                .collect(),
        )
    }

    /// `ChunkMap.getPlayers(pos, false)`: the players the chunk was sent to and is
    /// inside the view of.
    pub(super) fn chunk_watchers(&self, chunk: ChunkRef) -> Option<Vec<PlayerRef>> {
        self.native_level_world(chunk.level())?;
        let dimension = chunk.level().dimension_id();
        let [x, z] = chunk.pos();
        Some(
            self.lan
                .iter()
                .flat_map(|h| h.hub.guests.iter())
                .filter(|g| g.tracks_chunk(dimension, (x, z)))
                .filter_map(|g| self.player(g.uuid))
                .collect(),
        )
    }

    /// `TrackedEntity.seenBy`: the online players currently tracking `entity` (in its level
    /// or via a viewed level), excluding the entity itself.
    pub(super) fn entity_trackers(&self, entity: EntityRef) -> Option<Vec<PlayerRef>> {
        if self.remote.is_some() || !self.entity_is_valid(entity) {
            return None;
        }
        let level = entity.level(self)?;
        self.native_level_world(level)?;
        let dimension = level.dimension_id();
        let id = entity.id() as i32;
        Some(
            self.lan
                .iter()
                .flat_map(|h| h.hub.guests.iter())
                .filter(|g| g.tracks_entity(dimension, id))
                .filter_map(|g| self.player(g.uuid))
                .collect(),
        )
    }
}

#[cfg(test)]
mod tests {
    
    

}
