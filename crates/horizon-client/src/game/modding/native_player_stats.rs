//! A player's statistics and recipe book for native server mods, through a
//! `PlayerRef` (docs/modding/src/how-to/native-mods.md): `ServerStatsCounter` and
//! `ServerRecipeBook`. Reads return None for a stale handle or a player who
//! isn't online here. Writes return false (or None) for those, for a dead
//! player, and, inside another player's turn, for anyone but that player.
use super::{Game, stats::Stats};
use mod_api::{PlayerRef, StatType};

use super::native_namespaced_id::namespaced;

impl Game<'_> {
    /// Whether `player` still names the same player on this server.
    pub(super) fn native_player_current(&self, player: PlayerRef) -> bool {
        self.player_handle_read(player).is_some()
    }
    /// The guest record `player` reads from outside their turn, or None
    /// when their state is in the game (they act, or they are the host).
    pub(super) fn native_player_resting(
        &self,
        player: PlayerRef,
    ) -> Option<&horizon_client::lan::guest::Guest> {
        match self.player_handle_read(player)? {
            super::native_server::PlayerRead::Guest(guest) => Some(guest),
            super::native_server::PlayerRead::Acting { .. } => None,
        }
    }
    /// The player's statistics, where they are kept now.
    fn native_player_stats(&self, player: PlayerRef) -> Option<Option<&Stats>> {
        if !self.native_player_current(player) {
            return None;
        }
        Some(match self.native_player_resting(player) {
            Some(g) => self.lan.as_ref()?.play.get(&g.conn).map(|p| &p.stats),
            None => Some(&self.stats),
        })
    }

    /// The value of statistic `stat_type` for `key` (`minecraft:stone`,
    /// `minecraft:jump`...), as `ServerStatsCounter.getValue`: 0 when never
    /// counted.
    pub(super) fn player_stat(
        &self,
        player: PlayerRef,
        stat_type: StatType,
        key: &str,
    ) -> Option<i32> {
        let ty = stat_type.path();
        let stats = self.native_player_stats(player)?;
        Some(stats.map_or(0, |s| s.get(ty, &namespaced(key))))
    }
    /// `Player.awardStat(stat, amount)`: adds `amount`, as the game does
    /// for its own counts, so `player_stat_award` hears it and may rewrite or cancel
    /// it, and scoreboard criteria follow. False for a player it can't
    /// reach.
    pub(super) fn player_award_stat(
        &mut self,
        player: PlayerRef,
        stat_type: StatType,
        key: &str,
        amount: i32,
    ) -> bool {
        let ty = stat_type.path();
        let key = namespaced(key);
        self.native_player_current(player)
            && self.native_as_player_handle(player, |game| game.award_stat(ty, &key, amount))
    }
    /// `Player.resetStat`: sets the statistic back to 0, which scoreboard
    /// criteria follow. False for a player it can't reach.
    pub(super) fn player_reset_stat(
        &mut self,
        player: PlayerRef,
        stat_type: StatType,
        key: &str,
    ) -> bool {
        let ty = stat_type.path();
        let key = namespaced(key);
        self.native_player_current(player)
            && self.native_as_player_handle(player, |game| game.stats.reset(ty, &key))
    }

    /// `ServerStatsCounter.toJson` of all the player's statistics.
    pub(super) fn player_statistics(&self, player: PlayerRef) -> Option<String> {
        if self.remote.is_some() {
            return None;
        }
        let json = match self.native_player_stats(player)? {
            Some(stats) => stats.to_json(),
            None => Stats::default().to_json(),
        };
        serde_json::to_string(&json).ok()
    }
    /// `ServerStatsCounter.parseLocal`'s counters of `json` in place of the player's own,
    /// each set as `StatsCounter.setValue` sets it.
    pub(super) fn player_set_statistics(&mut self, player: PlayerRef, json: &str) -> bool {
        if self.remote.is_some() {
            return false;
        }
        let Ok(value @ serde_json::Value::Object(_)) = serde_json::from_str(json) else {
            return false;
        };
        // Checked whole first: a snapshot with a missing `stats`, a malformed entry or a number that does not fit
        // changes nothing (`{"stats":{}}` is the explicit reset).
        let Some(snapshot) = Stats::from_snapshot(&value) else {
            return false;
        };
        self.native_player_current(player)
            && self.native_as_player_handle(player, |game| game.stats.replace(snapshot))
    }

    /// Whether the player's recipe book knows `recipe`
    /// (`ServerRecipeBook.contains`).
    pub(super) fn player_has_discovered_recipe(
        &self,
        player: PlayerRef,
        recipe: &str,
    ) -> Option<bool> {
        if !self.native_player_current(player) {
            return None;
        }
        let id = namespaced(recipe);
        Some(match self.native_player_resting(player) {
            Some(g) => g.recipe_book.recipes.contains(&id),
            None => self.level.recipe_book.recipes.contains(&id),
        })
    }
    /// Every recipe the player's recipe book knows (`ServerRecipeBook.recipes`), qualified ids in
    /// order. None for a player it can't reach.
    pub(super) fn player_discovered_recipes(&self, player: PlayerRef) -> Option<Vec<String>> {
        if !self.native_player_current(player) {
            return None;
        }
        let book = match self.native_player_resting(player) {
            Some(g) => &g.recipe_book.recipes,
            None => &self.level.recipe_book.recipes,
        };
        Some(book.iter().cloned().collect())
    }
    /// `ServerPlayer.awardRecipes`, as `/recipe give` does: the recipes
    /// unlock in the player's book, with their toasts and the
    /// `player_recipe_discovered` hook, and the client hears of them.
    /// Unknown ids are skipped. The number of recipe displays added, None
    /// for a player it can't reach.
    pub(super) fn player_award_recipes(
        &mut self,
        player: PlayerRef,
        recipes: &[&str],
    ) -> Option<i32> {
        self.native_player_change_recipes(player, true, recipes)
    }
    /// `ServerPlayer.resetRecipes`, as `/recipe take` does. The number of
    /// recipe displays taken out, None for a player it can't reach.
    pub(super) fn player_reset_recipes(
        &mut self,
        player: PlayerRef,
        recipes: &[&str],
    ) -> Option<i32> {
        self.native_player_change_recipes(player, false, recipes)
    }
    fn native_player_change_recipes(
        &mut self,
        player: PlayerRef,
        give: bool,
        recipes: &[&str],
    ) -> Option<i32> {
        if !self.native_player_current(player) {
            return None;
        }
        // `awardRecipes` takes recipes the server has: an id no recipe has
        // would otherwise go into the book.
        let index = &self.stations().recipe_index;
        let ids: Vec<String> = recipes
            .iter()
            .map(|r| namespaced(r))
            .filter(|id| index.contains(id))
            .collect();
        let mut count = 0;
        self.native_as_player_handle(player, |game| {
            count = game.change_recipes(give, &ids);
        })
        .then_some(count)
    }
}

#[cfg(test)]
mod tests {
    
    

    /// Each changed statistic is reset then set for the scoreboard criteria; unchanged ones
    /// are not touched.
    #[test]
    fn a_replaced_statistic_is_reset_then_set_for_the_criteria() {
        let mut stats = super::Stats::default();
        stats.add("custom", "minecraft:jump", 7);
        stats.add("custom", "minecraft:walk_one_cm", 3);
        stats.add("mined", "minecraft:stone", 2);
        stats.events.clear();
        let json = serde_json::json!({"stats": {"minecraft:custom": {
            "minecraft:jump": 9, "minecraft:walk_one_cm": 3}}});
        stats.replace(super::Stats::from_json(&json));
        let (custom, mined) = ("minecraft:custom".to_owned(), "minecraft:mined".to_owned());
        let (jump, stone) = ("minecraft:jump".to_owned(), "minecraft:stone".to_owned());
        assert_eq!(
            stats.events,
            [
                (custom.clone(), jump.clone(), None),
                (custom, jump, Some(9)),
                (mined, stone, None),
            ]
        );
    }
}
