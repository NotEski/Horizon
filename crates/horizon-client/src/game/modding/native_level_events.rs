//! Events, explosions and lightning in a level for native server mods,
//! through a `LevelRef` (docs/modding/src/how-to/native-mods.md, "Entity and level handles"):
//! `Level.levelEvent`, `Level.gameEvent`, `ServerLevel.blockEvent`,
//! `Level.explode` and a summoned lightning bolt. Like the level's block
//! writes, they act on the level in place, the one the hook runs in; a parked
//! level, a stale handle or a client returns false. Reaching a parked level, as `play_sound` and the
//! reads do through `native_level_world`, is a follow-up.
use super::{Game, GameLevel};
use horizon_world::level::{BlockEventData, LevelEvent};
use mod_api::{
    BlockKey, EntityRef, ExplodeError, ExplosionInteraction, ExplosionSettings, LevelRef,
};

/// A position inside the world's horizontal and vertical bounds.
fn in_bounds(at: [f64; 3]) -> bool {
    at.iter().all(|v| v.is_finite())
        && at[0].abs() < 30_000_000.0
        && at[2].abs() < 30_000_000.0
        && at[1].abs() < 20_000_000.0
}

/// Whether level event `id` can play with `data`: the events that carry a
/// block state (2001, 2014, 3008) need `data` to be one of the `states`.
fn level_event_data_ok(id: i32, data: i32, states: usize) -> bool {
    !matches!(id, 2001 | 2014 | 3008) || usize::try_from(data).is_ok_and(|d| d < states)
}

impl GameLevel<'_> {
    /// `Level.levelEvent(null, id, pos, data)` for a hook that holds the
    /// level's write host: the event joins the ones the block behaviour
    /// emits, in order, and plays when the write that runs the hook is
    /// done (`process_level_events`), with the guests told as for any event
    /// the behaviour raises. False off an authoritative server, or for an
    /// event that carries a block state (see `level_level_event`)
    /// when `data` isn't one.
    pub(super) fn native_level_event(&mut self, id: i32, pos: [i32; 3], data: i32) -> bool {
        if !self.native_authoritative || !level_event_data_ok(id, data, self.facts.states.len()) {
            return false;
        }
        self.events.push(LevelEvent::LevelEvent {
            id,
            pos: horizon_core::position::BlockPos::new(pos[0], pos[1], pos[2]),
            data,
            source: None,
        });
        true
    }
}

impl Game<'_> {
    /// Plays level event `id` at `pos` with `data` for the players near it
    /// (`Level.levelEvent(null, id, pos, data)`): `1000`s are sounds, `2000`s
    /// particles, as vanilla's `LevelEvent` numbers them (`2001` breaks a
    /// block with state id `data`). No player is left out, the acting one
    /// included. False for an event that carries a block state (2001, 2014,
    /// 3008) when `data` isn't one.
    pub(super) fn level_level_event(
        &mut self,
        level: LevelRef,
        id: i32,
        pos: [i32; 3],
        data: i32,
    ) -> bool {
        if !self.level_in_place(level) {
            return false;
        }
        if !level_event_data_ok(id, data, self.res.facts().states.len()) {
            return false;
        }
        self.level_event_at(id, pos, data);
        true
    }
    /// Plays level event `id` for every player on the server
    /// (`ServerLevel.globalLevelEvent`), or for the players near `pos` when the
    /// `global_sound_events` rule is off. Refuses what `level_level_event` refuses.
    pub(super) fn level_global_level_event(
        &mut self,
        level: LevelRef,
        id: i32,
        pos: [i32; 3],
        data: i32,
    ) -> bool {
        if !self.level_in_place(level) {
            return false;
        }
        if !level_event_data_ok(id, data, self.res.facts().states.len()) {
            return false;
        }
        self.global_level_event(id, pos, data);
        true
    }
    /// Sends game event `event` (`minecraft:block_change`...) from `at`, as
    /// `Level.gameEvent(event, at, context)`, with validated source and state.
    pub(super) fn level_game_event(
        &mut self,
        level: LevelRef,
        event: &str,
        at: [f64; 3],
        context: mod_api::GameEventContext,
    ) -> bool {
        let Some(event) = horizon_client::sculk::intern(event) else {
            return false;
        };
        if !self.level_in_place(level) || !in_bounds(at) {
            return false;
        }
        self.post_contextual_game_event(event, at, context)
    }
    /// Queues block event `a`, `b` for `block` at `pos` in the level in place
    /// (`ServerLevel.blockEvent`): `run_block_events` hands it to the block's
    /// `triggerEvent` after this tick's scheduled ticks if `pos` still holds
    /// `block`. False for an unresolved block key, a position outside the
    /// build height (it could never reach a block), a parked level, a stale
    /// handle or a client.
    pub(super) fn level_block_event(
        &mut self,
        level: LevelRef,
        pos: [i32; 3],
        block: BlockKey,
        a: i32,
        b: i32,
    ) -> bool {
        let Some(block) = super::api_values::behavior_block(block, self.res.behaviours()) else {
            return false;
        };
        if !self.level_in_place(level) || !self.world.shape.contains_y(pos[1]) {
            return false;
        }
        self.block_ticks.queue_block_event(BlockEventData {
            pos: horizon_core::position::BlockPos::new(pos[0], pos[1], pos[2]),
            block,
            param_a: a,
            param_b: b,
            note_override: None,
        });
        true
    }
    /// Explodes at `center` as vanilla's full `Level.explode(source,
    /// damageSource, calculator, x, y, z, radius, fire, interaction, particles...,
    /// sound)` does (`native_explode`), the causing entity derived from
    /// `source`. Refused, with nothing exploded, for another level, a stale
    /// `source` or one in another level, once the entity ids are exhausted, and as
    /// `native_explode` refuses.
    pub(super) fn level_explode(
        &mut self,
        level: LevelRef,
        source: Option<EntityRef>,
        center: [f64; 3],
        radius: f32,
        fire: bool,
        interaction: ExplosionInteraction,
        settings: ExplosionSettings,
    ) -> Result<(), ExplodeError> {
        if self.entity_ids_exhausted() {
            return Err(ExplodeError::Unavailable);
        }
        if !self.level_in_place(level) {
            return Err(ExplodeError::Unavailable);
        }
        let source = match source {
            Some(entity) => Some(
                self.native_explosion_source(entity)
                    .ok_or(ExplodeError::Unavailable)?,
            ),
            None => None,
        };
        self.native_explode(source, center, radius, fire, interaction, settings)
    }
    /// Strikes lightning at `at`, as summoning a `minecraft:lightning_bolt`
    /// does: it sets fire, hurts and converts what it hits (a pig to a
    /// zombified piglin...) and every player hears the thunder. With
    /// `visual_only` it only flashes and sounds (`setVisualOnly`). The
    /// `lightning_strike` hook hears it first with the cause `mod` and may
    /// cancel it. False for a chunk that isn't loaded or a canceled strike.
    pub(super) fn level_strike_lightning(
        &mut self,
        level: LevelRef,
        at: [f64; 3],
        visual_only: bool,
    ) -> bool {
        if !self.level_in_place(level) || !in_bounds(at) {
            return false;
        }
        let chunk = ((at[0].floor() as i32) >> 4, (at[2].floor() as i32) >> 4);
        if !self.world.chunks.contains_key(&chunk) {
            return false;
        }
        let block = [
            at[0].floor() as i32,
            at[1].floor() as i32,
            at[2].floor() as i32,
        ];
        if !self.lightning_strike_allowed(None, block, "mod") {
            return false;
        }
        self.spawn_bolt(at, visual_only);
        true
    }
}

#[cfg(test)]
mod tests {
    
    
    


}
