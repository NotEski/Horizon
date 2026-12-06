//! Scoreboard teams for server mods (`/team add|join|leave|remove|modify color`).
use super::Game;
use mod_api::__private::game::{Fields, team_ref};
use mod_api::{ScoreHolder, TeamColor, TeamError, TeamRef};

/// Whether the scoreboard's save keeps `text` as it is: the disk writer empties an NBT string whose modified
/// UTF-8 form (U+0000 as two bytes, a character past the basic plane as a surrogate pair of three bytes each)
/// exceeds 65535 bytes, so a team or a holder named by it could not be loaded under that name; and the
/// team packet's own limit of 32767 UTF-16 units.
fn saves_intact(text: &str) -> bool {
    // The team packet writes a name and a holder as strings of at most 32767 UTF-16 units; a longer one is
    // refused by the client, which then misses the team or the membership.
    if text.encode_utf16().count() > 32_767 {
        return false;
    }
    let encoded: usize = text
        .chars()
        .map(|c| match c as u32 {
            0 => 2,
            1..=0x7f => 1,
            0x80..=0x7ff => 2,
            0x800..=0xffff => 3,
            _ => 6,
        })
        .sum();
    encoded <= usize::from(u16::MAX)
}

/// The chat colour name `PlayerTeam.setColor` and the scoreboard keep.
fn color_name(color: TeamColor) -> &'static str {
    match color {
        TeamColor::Black => "black",
        TeamColor::DarkBlue => "dark_blue",
        TeamColor::DarkGreen => "dark_green",
        TeamColor::DarkAqua => "dark_aqua",
        TeamColor::DarkRed => "dark_red",
        TeamColor::DarkPurple => "dark_purple",
        TeamColor::Gold => "gold",
        TeamColor::Gray => "gray",
        TeamColor::DarkGray => "dark_gray",
        TeamColor::Blue => "blue",
        TeamColor::Green => "green",
        TeamColor::Aqua => "aqua",
        TeamColor::Red => "red",
        TeamColor::LightPurple => "light_purple",
        TeamColor::Yellow => "yellow",
        TeamColor::White => "white",
        _ => "white",
    }
}

impl Game<'_> {
    /// The name of a team handle that still names a team: of this open of the world and on a server.
    fn live_team(&mut self, team: &TeamRef) -> Option<String> {
        if self.remote.is_some() || self.native_lifecycle.epoch()? != team.fields().epoch {
            return None;
        }
        self.load_scoreboard();
        let name = team.fields().name;
        self.score.board.team(name).map(|_| name.to_owned())
    }
    /// What the scoreboard keys a holder by: a player's name, an entity's UUID, a name as written.
    fn holder_key(&mut self, holder: &ScoreHolder) -> Option<String> {
        let key = match holder {
            ScoreHolder::Player(player) => self.player_name(*player)?,
            ScoreHolder::Entity(entity) => {
                horizon_protocol::crypto::uuid_string(self.entity_uuid(*entity)?)
            }
            ScoreHolder::Name(name) => name.clone(),
            _ => return None,
        };
        (!key.is_empty() && saves_intact(&key)).then_some(key)
    }

    /// `Scoreboard.getPlayerTeam`: the team of that name, or None.
    pub(super) fn team(&self, name: &str) -> Option<TeamRef> {
        if self.remote.is_some() {
            return None;
        }
        let epoch = self.native_lifecycle.epoch()?;
        // The board loads with the world; a team no one has touched yet is read from it first.
        self.score.board.team(name)?;
        Some(team_ref(epoch, name.to_owned()))
    }
    /// `Scoreboard.addPlayerTeam`: a new team with no colour. `NameTaken` when it exists;
    /// `Unavailable` on a client and for a name that is empty, has a space or is one the saved
    /// scoreboard could not keep.
    pub(super) fn add_team(&mut self, name: &str) -> Result<TeamRef, TeamError> {
        if self.remote.is_some()
            || name.is_empty()
            || name.contains(char::is_whitespace)
            || !saves_intact(name)
        {
            return Err(TeamError::Unavailable);
        }
        let epoch = self
            .native_lifecycle
            .epoch()
            .ok_or(TeamError::Unavailable)?;
        self.load_scoreboard();
        if self.score.board.team(name).is_some() {
            return Err(TeamError::NameTaken);
        }
        self.score.board.add_team(name);
        Ok(team_ref(epoch, name.to_owned()))
    }
    /// `PlayerTeam.setColor`: true when the colour changed.
    pub(super) fn team_set_color(&mut self, team: TeamRef, color: Option<TeamColor>) -> bool {
        let Some(name) = self.live_team(&team) else {
            return false;
        };
        let color = color.map(|color| color_name(color).to_owned());
        let Some(existing) = self.score.board.team(&name) else {
            return false;
        };
        if existing.color == color {
            return false;
        }
        self.score.board.add_team(&name).color = color;
        true
    }
    /// `Scoreboard.addPlayerToTeam`: `holder` leaves its team and joins `team`; Ok(false) when it
    /// is on that team already.
    pub(super) fn team_join(
        &mut self,
        team: TeamRef,
        holder: ScoreHolder,
    ) -> Result<bool, TeamError> {
        if self.remote.is_some() {
            return Err(TeamError::Unavailable);
        }
        let name = self.live_team(&team).ok_or(TeamError::Stale)?;
        let key = self.holder_key(&holder).ok_or(TeamError::UnknownHolder)?;
        if self
            .score
            .board
            .players_team(&key)
            .is_some_and(|current| current.name == name)
        {
            return Ok(false);
        }
        self.score.board.add_to_team(&key, &name);
        Ok(true)
    }
    /// `Scoreboard.removePlayerFromTeam`: true when `holder` was on `team`.
    pub(super) fn team_leave(&mut self, team: TeamRef, holder: ScoreHolder) -> bool {
        let Some(name) = self.live_team(&team) else {
            return false;
        };
        let Some(key) = self.holder_key(&holder) else {
            return false;
        };
        if self
            .score
            .board
            .players_team(&key)
            .is_none_or(|current| current.name != name)
        {
            return false;
        }
        self.score.board.remove_from_team(&key)
    }
    /// `Scoreboard.removePlayerTeam`: true when the team existed.
    pub(super) fn team_remove(&mut self, team: TeamRef) -> bool {
        let Some(name) = self.live_team(&team) else {
            return false;
        };
        self.score.board.remove_team(&name);
        true
    }
}

#[cfg(test)]
mod tests {
    
    

}
