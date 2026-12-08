//! `player_ban_until`: a server mod bans with the dedicated server's own ban list. The entry has
//! `expires` set, so the login check, `/banlist` and vanilla's `/pardon` treat it as they treat any
//! ban, and it survives a restart.

use super::{Game, dedicated};
use horizon_server_files::duration::{MAX_DURATION, duration_text, now_millis};
use horizon_server_files::user_lists::{BanEntry, BanList, NameAndId, format_date};
use mod_api::PlayerRef;

/// Who a mod's ban is by: the mod's id.
fn by() -> &'static str {
    mod_api::content::crash::current_native_mod().unwrap_or("Server")
}

/// Puts a ban ending `millis` after `now` on the list, which saves it; `None` when the player is
/// already banned (as vanilla's `/ban`, it never replaces a ban). A ban that has ended is no ban.
fn add_ban(
    bans: &mut BanList,
    user: NameAndId,
    by: &str,
    now: i64,
    millis: i64,
    reason: Option<String>,
) -> Option<BanEntry<NameAndId>> {
    if bans.get(&user).is_some() {
        return None;
    }
    let mut ban = BanEntry::new(user, Some(by.to_owned()), Some(now + millis), reason);
    ban.created = now;
    bans.add(ban.clone());
    Some(ban)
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

    /// A temporary ban in `banned-players.json`, and the kick.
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
        let by = by();
        let reason = (!reason.is_empty()).then(|| reason.to_owned());
        let Some(ban) = add_ban(
            &mut lists.lock().unwrap().bans,
            user.clone(),
            by,
            now,
            millis,
            reason.clone(),
        ) else {
            return false;
        };
        let what = duration_text(millis);
        let why = reason
            .as_deref()
            .map(|r| format!(": {r}"))
            .unwrap_or_default();
        dedicated::log(
            "INFO",
            &format!("[tempban] {by} banned {} for {what}{why}", user.name),
        );
        let kick = dedicated::ban_message(&ban);
        let conns: Vec<u32> = host
            .hub
            .guests
            .iter()
            .filter(|g| g.uuid == user.id)
            .map(|g| g.conn)
            .collect();
        for conn in conns {
            host.hub.kick(conn, kick.clone());
        }
        dedicated::events::record(
            "ban",
            &user.name,
            user.id,
            serde_json::json!({
                "reason": reason,
                "by": by,
                "until": ban.expires.map(format_date),
            }),
        );
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn user(id: u128, name: &str) -> NameAndId {
        NameAndId {
            id,
            name: name.into(),
        }
    }

    #[test]
    fn a_ban_in_force_is_not_replaced_but_an_ended_one_is() {
        let file =
            std::env::temp_dir().join(format!("horizon-mod-ban-{}.json", std::process::id()));
        let _ = std::fs::remove_file(&file);
        let mut bans = BanList::new(&file);
        let now = now_millis();
        assert!(add_ban(&mut bans, user(1, "A"), "Op", now, 3_600_000, None).is_some());
        assert!(add_ban(&mut bans, user(1, "A"), "Op", now, 60_000, None).is_none());
        // Permanent ban: not replaced by a shorter one.
        assert!(bans.add(BanEntry::new(user(2, "B"), Some("Op".into()), None, None)));
        assert!(add_ban(&mut bans, user(2, "B"), "Op", now, 60_000, None).is_none());
        // An ended ban is dropped when asked about, so a new one can be made.
        assert!(bans.add(BanEntry::new(
            user(3, "C"),
            Some("Op".into()),
            Some(now - 1),
            None
        )));
        assert!(add_ban(&mut bans, user(3, "C"), "Op", now, 60_000, None).is_some());
        let _ = std::fs::remove_file(&file);
    }
}
