//! `player_ban_until`, `player_mute_until` and `player_muted`: a server mod bans and mutes with the
//! dedicated server's own lists (`game/administration/tempban.rs`, `mutes.rs`). `ban_player`,
//! `ban_ip`, their unbans and the list reads work on `banned-players.json` and `banned-ips.json` as
//! the console's `/ban`, `/ban-ip`, `/pardon`, `/pardon-ip` and `/banlist` do.

use super::{Game, dedicated, tempban};
use horizon_protocol::text::translatable;
use horizon_server_files::duration::{MAX_DURATION, duration_text, now_millis};
use horizon_server_files::user_lists::{self, NameAndId};
use mod_api::{BanRefusal, PlayerRef};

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

/// A player ban as the mod API reads it.
pub(super) fn api_ban(ban: &user_lists::BanEntry<NameAndId>) -> mod_api::BanEntry {
    mod_api::BanEntry::new(
        ban.user.id,
        ban.user.name.clone(),
        ban.created,
        ban.source.clone(),
        ban.expires,
        ban.reason.clone(),
    )
}

/// An address ban as the mod API reads it.
pub(super) fn api_ip_ban(ban: &user_lists::BanEntry<String>) -> mod_api::IpBanEntry {
    mod_api::IpBanEntry::new(
        ban.user.clone(),
        ban.created,
        ban.source.clone(),
        ban.expires,
        ban.reason.clone(),
    )
}

/// A ban's `source`: the one the mod gave, else the mod's id.
fn source(given: &str) -> String {
    if given.is_empty() {
        by().to_owned()
    } else {
        given.to_owned()
    }
}

/// Whether a ban that hasn't ended is listed (`get` drops ended ones first).
fn has_ban<E: user_lists::Entry>(list: &mut user_lists::UserList<E>, user: &E::User) -> bool {
    list.get(user).is_some()
}

/// The key of `banned-ips.json` that bans `ip`, in whatever spelling the file has it.
fn listed_ip_key(list: &user_lists::IpBanList, ip: std::net::IpAddr) -> Option<String> {
    let entries = list.entries();
    dedicated::ip_ban_key(entries.iter().map(|e| e.user.as_str()), ip).map(str::to_owned)
}

impl Game<'_> {
    /// `BanPlayerCommands.banPlayers` for one player, by a mod: the entry, then the kick.
    pub(super) fn ban_player(
        &mut self,
        uuid: u128,
        name: &str,
        reason: Option<&str>,
        source_name: &str,
        until: Option<i64>,
    ) -> Result<mod_api::BanEntry, BanRefusal> {
        let lists = self.server_lists.clone().ok_or(BanRefusal::NotDedicated)?;
        if until.is_some_and(|until| until <= now_millis()) {
            return Err(BanRefusal::Expired);
        }
        let user = NameAndId {
            id: uuid,
            name: name.to_owned(),
        };
        let ban = user_lists::BanEntry::new(
            user.clone(),
            Some(source(source_name)),
            until,
            reason.map(str::to_owned),
        );
        {
            let mut lists = lists.lock().unwrap();
            if has_ban(&mut lists.bans, &user) {
                return Err(BanRefusal::AlreadyBanned);
            }
            lists.bans.add(ban.clone());
        }
        self.kick_uuid(uuid, translatable("multiplayer.disconnect.banned", &[]));
        Ok(api_ban(&ban))
    }

    /// `PardonCommand.pardonPlayers` for one player, by a mod.
    pub(super) fn unban_player(&mut self, uuid: u128) -> bool {
        let Some(lists) = &self.server_lists else {
            return false;
        };
        let mut lists = lists.lock().unwrap();
        // The list is keyed by UUID; the name plays no part in finding the entry.
        let user = NameAndId {
            id: uuid,
            name: String::new(),
        };
        // An ended ban is no ban: dropped like `ban_entry` does, and not reported as removed.
        has_ban(&mut lists.bans, &user) && lists.bans.remove(&user)
    }

    /// `BanIpCommands.banIp`, by a mod: the entry, then every player on that address is kicked.
    pub(super) fn ban_ip(
        &mut self,
        address: &str,
        reason: Option<&str>,
        source_name: &str,
        until: Option<i64>,
    ) -> Result<Vec<u128>, BanRefusal> {
        let lists = self.server_lists.clone().ok_or(BanRefusal::NotDedicated)?;
        let Ok(ip) = address.parse::<std::net::IpAddr>() else {
            return Err(BanRefusal::InvalidAddress);
        };
        if until.is_some_and(|until| until <= now_millis()) {
            return Err(BanRefusal::Expired);
        }
        let address = address.to_owned();
        {
            let mut lists = lists.lock().unwrap();
            // Another spelling of the address (`::1` for `0:0:0:0:0:0:0:1`) is the same ban.
            if let Some(key) = listed_ip_key(&lists.ip_bans, ip)
                && has_ban(&mut lists.ip_bans, &key)
            {
                return Err(BanRefusal::AlreadyBanned);
            }
            lists.ip_bans.add(user_lists::BanEntry::new(
                address.clone(),
                Some(source(source_name)),
                until,
                reason.map(str::to_owned),
            ));
        }
        let kicked = self.ip_ban_players(&address);
        for &uuid in &kicked {
            self.kick_uuid(uuid, translatable("multiplayer.disconnect.ip_banned", &[]));
        }
        Ok(kicked)
    }

    /// `PardonIpCommand.unban`, by a mod.
    pub(super) fn unban_ip(&mut self, address: &str) -> bool {
        let Some(lists) = &self.server_lists else {
            return false;
        };
        let Ok(ip) = address.parse::<std::net::IpAddr>() else {
            return false;
        };
        let mut lists = lists.lock().unwrap();
        // Every row of the address, whichever way each is spelled.
        let mut removed = false;
        while let Some(key) = listed_ip_key(&lists.ip_bans, ip) {
            if !lists.ip_bans.remove(&key) {
                break;
            }
            removed = true;
        }
        removed
    }

    /// The player bans that haven't ended.
    pub(super) fn bans(&self) -> Vec<mod_api::BanEntry> {
        let Some(lists) = &self.server_lists else {
            return Vec::new();
        };
        let now = now_millis();
        let lists = lists.lock().unwrap();
        lists
            .bans
            .entries()
            .into_iter()
            .filter(|ban| ban.expires.is_none_or(|expires| expires > now))
            .map(api_ban)
            .collect()
    }

    /// The address bans that haven't ended.
    pub(super) fn ip_bans(&self) -> Vec<mod_api::IpBanEntry> {
        let Some(lists) = &self.server_lists else {
            return Vec::new();
        };
        let now = now_millis();
        let lists = lists.lock().unwrap();
        lists
            .ip_bans
            .entries()
            .into_iter()
            .filter(|ban| ban.expires.is_none_or(|expires| expires > now))
            .map(api_ip_ban)
            .collect()
    }

    /// The ban of one player, if it hasn't ended.
    pub(super) fn ban_entry(&self, uuid: u128) -> Option<mod_api::BanEntry> {
        let lists = self.server_lists.as_ref()?;
        let mut lists = lists.lock().unwrap();
        let user = NameAndId {
            id: uuid,
            name: String::new(),
        };
        lists.bans.get(&user).map(api_ban)
    }

    /// The ban of one address, as the login check finds it, if it hasn't ended.
    pub(super) fn ip_ban_entry(&self, address: &str) -> Option<mod_api::IpBanEntry> {
        let ip = address.parse::<std::net::IpAddr>().ok()?;
        let lists = self.server_lists.as_ref()?;
        let mut lists = lists.lock().unwrap();
        let key = listed_ip_key(&lists.ip_bans, ip)?;
        lists.ip_bans.get(&key).map(api_ip_ban)
    }
}
