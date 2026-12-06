//! `player_set_sidebar`: a sidebar only one player's client holds.
use super::{Game, api_values::TryIntoEngine, native_server::NativeSidebar};
use mod_api::{PlayerRef, Sidebar, TextFormError};

/// The lines of a sidebar the client shows (`Objective` scores sorted, the 15 highest).
const SIDEBAR_LINES: usize = 15;
/// The deepest NBT the packet writer takes.
const NBT_DEPTH: usize = 512;

impl Game<'_> {
    /// Shows `sidebar` to that player, or takes it away (None). Ok(false) when they
    /// aren't on, whatever the text; for a player who is on, a text the boundary refuses
    /// (also one whose NBT form is deeper than the writer takes) changes nothing. Only
    /// the first 15 lines are read: the rest are never shown. A title or line the network
    /// NBT codec refuses (a string over 65,535 modified UTF-8 bytes) is `Malformed`.
    pub(super) fn player_set_sidebar(
        &mut self,
        player: PlayerRef,
        sidebar: Option<Sidebar>,
    ) -> Result<bool, TextFormError> {
        self.apply_player_sidebar(player, sidebar, true)
    }

    /// `player_set_sidebar`'s checks, then a one-shot sidebar on an objective of its own
    /// (`native_send_sidebar`): the world's scoreboard may take the slot back.
    pub(super) fn player_send_sidebar(
        &mut self,
        player: PlayerRef,
        sidebar: Option<Sidebar>,
    ) -> Result<bool, TextFormError> {
        self.apply_player_sidebar(player, sidebar, false)
    }

    fn apply_player_sidebar(
        &mut self,
        player: PlayerRef,
        sidebar: Option<Sidebar>,
        track_display: bool,
    ) -> Result<bool, TextFormError> {
        let online = self.native_acting_player() == Some(player)
            || self.online_player_record(player).is_some();
        if !online {
            return Ok(false);
        }
        let sidebar = match sidebar {
            Some(sidebar) => {
                let title = sidebar.title.try_into_engine(&())?;
                let mut texts = vec![title.clone()];
                let mut lines = Vec::with_capacity(sidebar.lines.len().min(SIDEBAR_LINES));
                for line in sidebar.lines.iter().take(SIDEBAR_LINES) {
                    let text = line.text.try_into_engine(&())?;
                    let value: Option<horizon_client::text::Text> =
                        line.value.try_into_engine(&())?;
                    texts.extend([Some(text.clone()), value.clone()].into_iter().flatten());
                    lines.push((text, value));
                }
                // Checked before the old sidebar is taken away: a text the packet writer
                // refuses would leave the player with none.
                let tags: Vec<_> = texts
                    .iter()
                    .map(|text| horizon_client::lan::data::component_nbt(&text.component()))
                    .collect();
                if tags
                    .iter()
                    .any(|tag| !horizon_core::nbt::within_depth(tag, NBT_DEPTH))
                {
                    return Err(TextFormError::TooDeep);
                }
                // The network form: a string over 65,535 modified UTF-8 bytes, or a tag past the
                // network limits, is not written (an End tag goes out instead).
                // What is written must also be read by the client under vanilla's heap quota (2 MiB of
                // `NbtAccounter` bytes): the written bytes are read back with `from_network_bytes(.., None)`,
                // which accounts the heap (the reader inside `check_network_nbt` does not).
                if tags.iter().any(|tag| {
                    horizon_core::nbt::write_network(tag, horizon_core::nbt::Limits::network())
                        .ok()
                        .and_then(|bytes| {
                            horizon_core::nbt::Tag::from_network_bytes(&bytes, None).ok()
                        })
                        .is_none()
                }) {
                    return Err(TextFormError::Malformed);
                }
                Some(NativeSidebar { title, lines })
            }
            None => None,
        };
        let uuid = player.uuid();
        let sidebar = sidebar.as_ref();
        Ok(if track_display {
            self.native_sidebar(uuid, sidebar)
        } else {
            self.native_send_sidebar(uuid, sidebar)
        })
    }
}

#[cfg(test)]
mod tests {
    
    
    
    
    

}
