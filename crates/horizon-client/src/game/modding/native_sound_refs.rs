//! Sounds to one player and sounds that follow an entity, for native server
//! mods, through a `PlayerRef` and an `EntityRef` (docs/modding/src/how-to/native-mods.md):
//! `StopSoundCommand`'s packet, a `ClientboundSoundPacket` for one player
//! (`PlaySoundCommand`) and `Level.playSound(null, entity, ...)`, which
//! sends a `ClientboundSoundEntityPacket` to the players in range. They
//! return false for a stale handle, a player who isn't online here, an
//! unknown `minecraft:` event, and a volume or pitch that isn't a finite
//! non-negative number.
use super::{
    Game,
    commands::Target,
    native_hooks::{mod_sound_ok, sound_id},
};
use horizon_core::random::RandomSource;
use mod_api::{EntityRef, PlayerRef, SoundSource};

impl Game<'_> {
    /// Where `player` is reached now: the window's own player or a guest.
    fn native_player_sound_target(&self, player: PlayerRef) -> Option<Target> {
        if self.player(player.uuid()) != Some(player) {
            return None;
        }
        match self.native_entity_target(player.entity())? {
            t @ (Target::Player | Target::Guest(_)) => Some(t),
            _ => None,
        }
    }
    /// Whether the server's registry has `sound`, when it is a vanilla
    /// event; a mod's goes by name.
    pub(super) fn native_sound_known(&self, sound: &str) -> bool {
        !sound.starts_with("minecraft:")
            || self.lan.as_ref().is_none_or(|host| {
                host.hub
                    .registry_id("minecraft:sound_event", sound)
                    .is_some()
            })
    }
    /// `StopSoundCommand` for one player: their client stops the playing
    /// sounds that match `sound` (an event id) and `source`; `None` matches
    /// any. True means sent.
    pub(super) fn player_stop_sound(
        &mut self,
        player: PlayerRef,
        sound: Option<&str>,
        source: Option<SoundSource>,
    ) -> bool {
        let Some(target) = self.native_player_sound_target(player) else {
            return false;
        };
        if sound.is_some_and(|s| !sound_id(s)) {
            return false;
        }
        self.stop_sound_for(&[target], sound, source.map(SoundSource::index));
        true
    }
    /// `PlaySoundCommand` for one player: plays sound event `sound` at the
    /// player, for them only, under `source`'s volume slider. The seed is the
    /// level random's `nextLong`, drawn once per call. True means sent, not
    /// heard.
    pub(super) fn player_play_sound(
        &mut self,
        player: PlayerRef,
        sound: &str,
        source: SoundSource,
        volume: f32,
        pitch: f32,
    ) -> bool {
        let Some(target) = self.native_player_sound_target(player) else {
            return false;
        };
        let Some(at) = self.target_position(target) else {
            return false;
        };
        if !mod_sound_ok(sound, at, source.index(), volume, pitch)
            || !self.native_sound_known(sound)
        {
            return false;
        }
        let seed = self.world.random.next_long();
        self.play_sound_to(target, sound, at, volume, pitch, source.index(), seed);
        true
    }
    /// `Level.playSound(null, entity, sound, source, volume, pitch)`: plays
    /// sound event `sound` bound to the entity, so that it follows it, for
    /// the players within range (16 blocks, times the volume above 1) of
    /// where it is now, the entity's own player too. True means queued, not
    /// heard; false for an entity outside the level in place.
    pub(super) fn entity_play_bound_sound(
        &mut self,
        entity: EntityRef,
        sound: &str,
        source: SoundSource,
        volume: f32,
        pitch: f32,
    ) -> bool {
        let Some(target) = self.native_entity_target(entity) else {
            return false;
        };
        let (Some(level), Some(at), Ok(id)) = (
            self.entity_level(entity),
            self.target_position(target),
            i32::try_from(entity.id()),
        ) else {
            return false;
        };
        self.native_queue_sound(level, sound, at, source, volume, pitch, None)
            .map(|queued| queued.entity = Some(id))
            .is_some()
    }
}

#[cfg(test)]
pub(super) mod tests {
    
    
    use horizon_client::lan::Out;
    
    
    use horizon_protocol::packets::play::Clientbound;
    
    use std::sync::mpsc::Receiver;


    pub(in crate::game) fn packets(rx: &Receiver<Out>) -> Vec<Clientbound> {
        let mut out = Vec::new();
        while let Ok(Out::Packet(body)) = rx.try_recv() {
            let mut reader = horizon_protocol::buf::Reader::new(&body);
            let id = reader.varint().unwrap();
            if let Ok(p) = Clientbound::decode(id, reader.rest()) {
                out.push(p);
            }
        }
        out
    }

}
