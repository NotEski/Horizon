//! Level sound requests on each logical side: the mods' `PlayLevelSoundEvent`,
//! then server broadcast or client playback.

use std::borrow::Cow;

use mod_api::{HookId, Identifier, SoundSource};

use super::Game;
use super::native_hooks::level_sound_playable;

/// A sound the server's level is about to play, as vanilla asked for it.
pub(super) struct LevelSound<'a> {
    pub name: &'a str,
    pub at: [f64; 3],
    pub volume: f32,
    pub pitch: f32,
    pub source: SoundSource,
    /// The entity vanilla binds the sound to (`playSound(except, sourceEntity, ...)`);
    /// none for a sound at a position, as `Entity.playSound`'s.
    pub emitter: Option<u32>,
}

impl<'a> LevelSound<'a> {
    /// A sound at `at` in the source its event name belongs to.
    pub fn new(name: &'a str, at: [f64; 3], volume: f32, pitch: f32) -> Self {
        let source = SoundSource::ALL
            .get(horizon_client::settings::sound_source(name))
            .copied()
            .unwrap_or(SoundSource::Master);
        Self {
            name,
            at,
            volume,
            pitch,
            source,
            emitter: None,
        }
    }

    pub fn in_source(self, source: SoundSource) -> Self {
        Self { source, ..self }
    }
}

/// A sound bound to an entity (`level.playSound(except, entity, ...)`),
/// waiting for the end of the tick to be asked of the mods and sent.
pub(super) struct BoundSound {
    pub name: String,
    pub at: [f64; 3],
    pub volume: f32,
    pub pitch: f32,
    pub source: SoundSource,
    pub emitter: u32,
    /// The connection of the player vanilla leaves out, who played it already.
    pub except: Option<u32>,
}

/// A sound after the mods: what goes in the packet.
pub(super) struct HeardSound<'a> {
    pub name: Cow<'a, str>,
    pub source: SoundSource,
    pub volume: f32,
    pub pitch: f32,
}

/// Whether a mod listens to either level sound hook.
fn listened() -> bool {
    mod_api::__private::listened(HookId::PlayLevelSoundAtPosition)
        || mod_api::__private::listened(HookId::PlayLevelSoundAtEntity)
}

impl Game<'_> {
    /// `ClientLevel.playSeededSound`: ask this client's mods before playback.
    /// A packet reaches this independently of the server's level event.
    pub(super) fn play_client_level_sound(&mut self, mut sound: LevelSound<'_>, seed: i64) {
        let entity = match sound.emitter {
            Some(id) => {
                let Some(state) = self.remote_sound_entity_state(id as i32) else {
                    return;
                };
                sound.at = state.position;
                let entity = horizon_client::sound_engine::SoundEntity::new(
                    id,
                    state.position,
                    state.silent,
                );
                entity.update(state);
                Some(entity)
            }
            None => None,
        };
        let at = sound.at;
        let Some(heard) = self.ask_level_sound(self.dim.id(), sound) else {
            return;
        };
        match entity {
            Some(entity) => self.audio.play_entity_seeded(
                &heard.name,
                heard.source.index(),
                heard.volume,
                heard.pitch,
                seed,
                entity,
            ),
            None => self.audio.play_on_seeded(
                heard.source.index(),
                &heard.name,
                Some(at),
                heard.volume,
                heard.pitch,
                seed,
            ),
        }
    }

    /// A client-local level request without a packet seed. LocalPlayer.playSound
    /// asks AtEntity but still creates a positional, not entity-bound, instance.
    pub(super) fn play_client_local_sound(&mut self, sound: LevelSound<'_>) {
        let seed = self.audio.next_sound_seed();
        let at = sound.at;
        if let Some(heard) = self.ask_level_sound(self.dim.id(), sound) {
            self.audio.play_on_seeded(
                heard.source.index(),
                &heard.name,
                Some(at),
                heard.volume,
                heard.pitch,
                seed,
            );
        }
    }

    /// `LocalPlayer.playSound`, including inherited step, fall and consume sounds.
    pub(super) fn play_client_player_sound(&mut self, name: &str, volume: f32, pitch: f32) {
        let Some(player) = self.player.as_ref() else {
            return;
        };
        let at = [player.position.x, player.position.y, player.position.z];
        let Some(remote) = self.remote.as_ref() else {
            return;
        };
        let mut sound = LevelSound::new(name, at, volume, pitch).in_source(SoundSource::Players);
        sound.emitter = Some(remote.entity_id as u32);
        self.play_client_local_sound(sound);
    }

    /// `ServerLevel.playSeededSound`'s entity overload, `playSound(except,
    /// emitter, ...)`: `sound` plays here and, while the level's sounds are
    /// captured for others, joins the tick's bound sounds. `lan_broadcast_effects` asks
    /// them of the mods (`play_level_sound_at_entity`) after the tick's
    /// other sounds, and sends them to the players around but the one on
    /// connection `except`.
    pub(super) fn play_bound_sound(
        &mut self,
        sound: LevelSound<'_>,
        emitter: u32,
        except: Option<u32>,
    ) {
        self.audio
            .play_unshared(sound.name, Some(sound.at), sound.volume, sound.pitch);
        // Kept while the level's sounds are captured for others, as
        // `Audio.play` keeps the rest.
        if self.audio.capture.is_some() {
            self.bound_sounds.push(BoundSound {
                name: sound.name.to_owned(),
                at: sound.at,
                volume: sound.volume,
                pitch: sound.pitch,
                source: sound.source,
                emitter,
                except,
            });
        }
    }

    /// The tick's bound sounds, in the order they played, for the players.
    pub(super) fn send_bound_sounds(&mut self) {
        for s in std::mem::take(&mut self.bound_sounds) {
            let sound = LevelSound {
                name: &s.name,
                at: s.at,
                volume: s.volume,
                pitch: s.pitch,
                source: s.source,
                emitter: Some(s.emitter),
            };
            self.send_level_sound(sound, s.except);
        }
    }

    /// `Level.playSound`'s packet for the players near the sound's position in
    /// the level in place, but the player on connection `except`, once the
    /// mods allowed it.
    pub(super) fn send_level_sound(&mut self, sound: LevelSound<'_>, except: Option<u32>) {
        let at = sound.at;
        let dimension = self.dim.id();
        let Some(heard) = self.ask_level_sound(dimension, sound) else {
            return;
        };
        if let Some(host) = self.lan.as_ref() {
            host.hub.sound(
                &heard.name,
                at,
                heard.volume,
                heard.pitch,
                heard.source as i32,
                except,
            );
        }
    }

    /// `ServerLevel.playSeededSound`'s `EventHooks.onPlaySoundAtEntity` or
    /// `onPlaySoundAtPosition`: `play_level_sound_at_entity` when the sound's
    /// emitter is an entity a mod can name, `play_level_sound_at_position`
    /// otherwise. None when a mod cancels it or leaves it unplayable (a volume
    /// or pitch that isn't finite and at least 0). With no listener, the sound
    /// as asked, borrowed.
    pub(super) fn ask_level_sound<'a>(
        &mut self,
        dimension: &str,
        sound: LevelSound<'a>,
    ) -> Option<HeardSound<'a>> {
        let LevelSound {
            name,
            at,
            volume,
            pitch,
            source,
            emitter,
        } = sound;
        let asked = HeardSound {
            name: Cow::Borrowed(name),
            source,
            volume,
            pitch,
        };
        if !listened() {
            return Some(asked);
        }
        // The mods see a namespaced id (`minecraft:entity.pig.ambient`).
        let Ok(mut id) = Identifier::parse(name) else {
            return Some(asked);
        };
        let (mut source_now, mut volume_now, mut pitch_now, mut cancel) =
            (source, volume, pitch, false);
        let entity = emitter.and_then(|id| self.entity(id));
        // A missing client emitter must not become an AtPosition request.
        if emitter.is_some() && entity.is_none() && !self.is_logical_server() {
            return None;
        }
        match entity {
            Some(entity) => self.native_play_level_sound_at_entity(
                mod_api::__private::PlayLevelSoundAtEntityCall {
                    entity,
                    sound: &mut id,
                    source: &mut source_now,
                    volume: &mut volume_now,
                    pitch: &mut pitch_now,
                    original_volume: volume,
                    original_pitch: pitch,
                    cancel: &mut cancel,
                },
            ),
            None => {
                let level = self.level(dimension)?;
                self.native_play_level_sound_at_position(
                    mod_api::__private::PlayLevelSoundAtPositionCall {
                        level,
                        position: at,
                        sound: &mut id,
                        source: &mut source_now,
                        volume: &mut volume_now,
                        pitch: &mut pitch_now,
                        original_volume: volume,
                        original_pitch: pitch,
                        cancel: &mut cancel,
                    },
                );
            }
        }
        if cancel || !level_sound_playable(at, volume_now, pitch_now) {
            return None;
        }
        Some(HeardSound {
            name: Cow::Owned(id.to_string()),
            source: source_now,
            volume: volume_now,
            pitch: pitch_now,
        })
    }
}

#[cfg(test)]
mod tests {
    
    
    
    
    
    
    
    
    


}
