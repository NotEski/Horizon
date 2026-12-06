//! A server player's advancement progress for mods that carry it between servers, read and
//! replaced whole.
use super::{Game, native_server::PlayerRead};
use mod_api::PlayerRef;

impl Game<'_> {
    /// `PlayerAdvancements.save`'s JSON of a player's progress now.
    pub(super) fn player_advancements(&self, player: PlayerRef) -> Option<String> {
        if self.remote.is_some() {
            return None;
        }
        let progress = match self.player_handle_read(player)? {
            PlayerRead::Acting { .. } => &self.adv.progress,
            PlayerRead::Guest(g) => &g.advancements,
        };
        serde_json::to_string_pretty(&progress.to_json(&self.adv.tree, horizon_world::DATA_VERSION))
            .ok()
    }
    /// `PlayerAdvancements.reload` from `json`, then a full advancement packet: the player's
    /// visible list is forgotten, so the next update resets the client's tree.
    pub(super) fn player_set_advancements(&mut self, player: PlayerRef, json: &str) -> bool {
        if self.remote.is_some() {
            return false;
        }
        let Ok(value @ serde_json::Value::Object(_)) = serde_json::from_str(json) else {
            return false;
        };
        // A fake player first: its connection id is made up and would pass the check below.
        let conn = match self.player_handle_read(player) {
            Some(PlayerRead::Acting { .. }) if !self.lan_acting_fake => self.lan_acting,
            Some(PlayerRead::Guest(g)) if !g.is_fake() => Some(g.conn),
            _ => None,
        };
        let Some(conn) = conn else {
            return false;
        };
        let tree = self.advancement_tree();
        // An advancement this server has must come with a `criteria` object: a malformed entry would be
        // dropped silently by the read below and the snapshot would still replace the progress.
        if value.as_object().is_some_and(|all| {
            all.iter().any(|(id, entry)| {
                id != "DataVersion"
                    && tree.get(id).is_some()
                    && !entry
                        .get("criteria")
                        .is_some_and(serde_json::Value::is_object)
            })
        }) {
            return false;
        }
        let mut progress = horizon_client::advancements::Progress::from_json(&value);
        // As a reload does: an advancement or a criterion this server lacks is dropped.
        progress.criteria.retain(|id, got| match tree.get(id) {
            Some(a) => {
                got.retain(|name, _| a.criteria.iter().any(|c| &c.name == name));
                true
            }
            None => false,
        });
        // What stays must be a date the client can be told: a number or a text out of range is refused whole.
        if progress
            .criteria
            .values()
            .flat_map(|got| got.values())
            .any(|date| horizon_client::advancements::date_millis(date).is_none())
        {
            return false;
        }
        let set = self.native_as_player_handle(player, |game| {
            game.adv.progress = progress;
            game.adv.changed.clear();
            game.note_replacement();
        });
        if set && let Some(host) = self.lan.as_mut() {
            host.hub.guests.update_connection(conn, |g| {
                g.advancements_loaded = true;
                g.advancements_visible.clear();
            });
        }
        set
    }
}

#[cfg(test)]
mod tests {
    

}
