//! `server_list_ping`: the game's half of a status request. The connection thread cannot reach
//! the mods, so it queues the request (`lan::Shared::status_for`) and waits a moment; the game
//! thread asks the mods here, once a tick, and answers each request.
use super::Game;
use crate::game::api_values::{TryIntoApi, TryIntoEngine};
use horizon_client::{
    lan::{self, StatusAsk, StatusParts},
    server::json::Json,
    text::Text,
};

/// The first bytes of every PNG file.
const PNG_SIGNATURE: [u8; 8] = [0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A];

impl Game<'_> {
    /// Tells the connection threads whether a mod listens, and puts each waiting status request
    /// to the mods.
    pub(in crate::game) fn answer_status_pings(&mut self) {
        let Some(shared) = self.lan.as_ref().map(|host| host.hub.lan.shared.clone()) else {
            return;
        };
        let listened = mod_api::__private::listened(mod_api::HookId::ServerListPing);
        shared.set_status_hook(listened);
        for ask in shared.take_status_asks() {
            // A request that was queued just before the last listener went is answered as it was.
            let answer = if listened {
                self.ask_server_list_ping(&ask)
            } else {
                Some(ask.parts.clone())
            };
            // A connection that gave up has dropped its end.
            let _ = ask.reply.send(answer);
        }
    }

    /// What the mods make of one status request: `None` when one cancels it. A text the mods made
    /// that cannot be converted leaves the whole answer as it was.
    fn ask_server_list_ping(&mut self, ask: &StatusAsk) -> Option<StatusParts> {
        let StatusParts {
            description,
            favicon,
            online,
            max_players,
            sample,
            hide_players,
        } = ask.parts.clone();
        let plain = match &description {
            Json::String(text) => text.clone(),
            _ => String::new(),
        };
        let Ok(mut motd) = Text::untrusted(plain).try_into_api() else {
            return Some(ask.parts.clone());
        };
        let (mut favicon, mut online, mut max_players) = (favicon, online, max_players);
        let (mut sample, mut hide_players, mut cancel) = (sample, hide_players, false);
        self.native_server_list_ping(mod_api::__private::ServerListPingCall {
            protocol: ask.protocol,
            virtual_host: &ask.virtual_host,
            motd: &mut motd,
            favicon: &mut favicon,
            online: &mut online,
            max_players: &mut max_players,
            sample: &mut sample,
            hide_players: &mut hide_players,
            cancel: &mut cancel,
        });
        if cancel {
            return None;
        }
        let Ok(motd) = motd.try_into_engine(&()) else {
            return Some(ask.parts.clone());
        };
        sample.truncate(lan::STATUS_SAMPLE_LIMIT);
        Some(StatusParts {
            description: lan::conn::component_value(&lan::data::component_nbt(&motd.component())),
            // Bytes that are not a PNG send no icon.
            favicon: favicon.filter(|bytes| bytes.starts_with(&PNG_SIGNATURE)),
            online,
            max_players,
            sample,
            hide_players,
        })
    }
}

#[cfg(test)]
mod tests {
    
    



}
