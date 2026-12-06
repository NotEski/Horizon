use super::*;

/// The hook points. Each does nothing in Horizon.
impl Game<'_> {
    /// NeoForge's `ClientInformationUpdatedEvent`: a server player's client sent new
    /// client information (language, view distance, chat, skin parts, main hand,
    /// filtering, listing, particles) in play. `old` and `new` are the values before and
    /// after this packet, one call per packet; they can be equal. The join's own
    /// information is reported too, once, just before `player_logged_in`, with
    /// `old` the defaults (`ClientInformation.createDefault`) and `new` what the
    /// client joined with, as NeoForge fires it when `ServerPlayer` first sets
    /// it. The player is not swapped in. Server-side.
    pub(in crate::game) fn native_client_information_updated(
        &mut self,
        player: u128,
        player_entity_id: i32,
        name: &str,
        old: &mod_api::ClientInfo,
        new: &mod_api::ClientInfo,
    ) {
        self.fire_client_information_updated(player, player_entity_id, name, old, new);
    }

    /// A placed player's login as the mods hear it: the client information
    /// they joined with (`client_information_updated`, from the defaults),
    /// then `player_logged_in`.
    pub(in crate::game) fn announce_login(&mut self, player: u128, name: &str) {
        if mod_api::__private::listened(mod_api::HookId::ClientInformationUpdated)
            && let Some(g) = self
                .lan
                .as_ref()
                .and_then(|host| host.hub.guests.iter().find(|g| g.uuid == player))
        {
            let entity_id = g.entity_id;
            let new = crate::game::lan::client_info(&g.info);
            // `ClientInformation.createDefault`: no skin parts, not listed.
            let defaults = horizon_protocol::packets::configuration::ClientInformation {
                model_customisation: 0,
                allows_listing: false,
                ..horizon_protocol::packets::configuration::ClientInformation::new(2)
            };
            let old = crate::game::lan::client_info(&defaults);
            self.native_client_information_updated(player, entity_id, name, &old, &new);
        }
        self.native_player_logged_in(player, name);
    }
}

