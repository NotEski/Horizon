//! `player_ban_until`, `player_mute_until` and `player_muted`: a server mod bans and mutes with the
//! dedicated server's own lists (`game/administration/tempban.rs`, `mutes.rs`).

use super::{Game, tempban};
use horizon_server_files::duration::{MAX_DURATION, duration_text, now_millis};
use horizon_server_files::user_lists::NameAndId;
use mod_api::PlayerRef;

/// Who a mod's ban or mute is by: the mod's id.
fn by() -> &'static str {
    mod_api::content::crash::current_native_mod().unwrap_or("Server")
}

impl Game<'_> {
    /// The real player behind a handle that is still theirs.
    fn moderation_target(&self, player: PlayerRef) -> Option<NameAndId> {
        (self.native_lifecycle.epoch()? == player.entity().epoch()).then_some(())?;
        let hub = &self.lan.as_ref()?.hub;
        let guest = hub.guests.get(
            hub.guests
                .identity_index(player.uuid(), player.entity().id())?,
        )?;
        (guest.placed && !guest.is_fake()).then(|| NameAndId {
            id: guest.uuid,
            name: guest.name.clone(),
        })
    }

    /// A temporary ban in `banned-players.json`, as `/tempban`'s, and the kick.
    pub(super) fn player_ban_until(&mut self, player: PlayerRef, until: i64, reason: &str) -> bool {
        let now = now_millis();
        let millis = until.saturating_sub(now);
        if !(1..=MAX_DURATION).contains(&millis) {
            return false;
        }
        let (Some(user), Some(lists)) = (self.moderation_target(player), self.server_lists.clone())
        else {
            return false;
        };
        let Some(host) = self.lan.as_mut() else {
            return false;
        };
        let reason = (!reason.is_empty()).then(|| reason.to_owned());
        tempban::ban_and_kick(&lists, &mut host.hub, user, by(), now, millis, reason).is_some()
    }

    /// A mute until `until`; one that already lasts as long stays as it is.
    pub(super) fn player_mute_until(
        &mut self,
        player: PlayerRef,
        until: i64,
        reason: &str,
    ) -> bool {
        let now = now_millis();
        let millis = until.saturating_sub(now);
        if !(1..=MAX_DURATION).contains(&millis) {
            return false;
        }
        let Some(user) = self.moderation_target(player) else {
            return false;
        };
        let Some(host) = self.lan.as_mut() else {
            return false;
        };
        let Some(mutes) = host.hub.mutes.as_ref() else {
            return false;
        };
        if mutes
            .get(user.id, now)
            .is_some_and(|m| m.until.is_none_or(|u| u >= until))
        {
            return true;
        }
        let by = by();
        let why = if reason.is_empty() {
            String::new()
        } else {
            format!(": {reason}")
        };
        super::dedicated::log(
            "INFO",
            &format!(
                "[mute] {by} muted {} for {}{why}",
                user.name,
                duration_text(millis)
            ),
        );
        let reason = (!reason.is_empty()).then(|| reason.to_owned());
        host.hub.mute(user.id, &user.name, Some(until), by, reason)
    }

    pub(super) fn player_muted(&self, player: PlayerRef) -> bool {
        let Some(user) = self.moderation_target(player) else {
            return false;
        };
        self.lan
            .as_ref()
            .and_then(|host| host.hub.mutes.as_ref())
            .is_some_and(|m| m.get(user.id, now_millis()).is_some())
    }
}
