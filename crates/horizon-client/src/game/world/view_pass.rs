//! The view pass (arismoko/horizon#3716): a level that only viewed `Loaded` areas name is not ticked, but its
//! chunks are loaded, generated and sent to the players whose clients view it.
//!
//! After the ticked levels, `tick_server` runs a pass for each such level: it enters the level,
//! rebuilds `Streaming.extra` (`lan_update_streaming`, where the areas are added: no `tick_lan`
//! runs here to call it), collects the finished columns (`update_world`), postprocesses them as
//! vanilla does before a chunk is sent (`postprocess_chunks`: what it schedules waits for a tick),
//! then runs only the hub's viewed-level sending, with the level's entities as they stand for its
//! viewers to track. Nothing ticks there: no block, fluid, scheduled or random ticks, no
//! entities, no weather cycle, no level tick hooks and no player work. Its time is the server's,
//! as in 26.3, where no level but the Overworld runs a clock of its own: `enter_level` gives it
//! the clocks as they are, and its viewers get its game time every 20 ticks. A level whose last
//! area was withdrawn keeps its passes, with no ticket, until its chunks were forgotten and it was
//! closed on the clients.
use super::{Dim, Game};
use horizon_client::{Result, lan::hub::TickCtx};

impl Game<'_> {
    /// What the players' viewed areas ask of level `dim`: None for nothing, else whether one of
    /// them ticks.
    pub(super) fn viewed_level(&self, dim: Dim) -> Option<bool> {
        self.lan.as_ref()?.hub.viewed_level(dim.id())
    }

    /// Whether level `dim` needs a view pass when it is not ticked: areas name it, or a client
    /// still holds chunks of it whose linger, forgets and `close` are not done.
    pub(super) fn needs_view_pass(&self, dim: Dim) -> bool {
        self.viewed_level(dim).is_some()
            || self
                .lan
                .as_ref()
                .is_some_and(|h| h.hub.viewed_open(dim.id()))
    }

    /// A view pass for each level the viewed areas name that `ticked` does not hold.
    pub(super) fn run_view_passes(&mut self, ticked: &[Dim]) -> Result<()> {
        if !self.lan.as_ref().is_some_and(|h| h.hub.viewed.active()) {
            return Ok(());
        }
        let viewed: Vec<Dim> = Dim::all()
            .into_iter()
            .filter(|d| !ticked.contains(d) && self.needs_view_pass(*d))
            .collect();
        for dim in viewed {
            let _span = horizon_client::spans::guard("view_pass");
            self.enter_level(dim)?;
            self.update_dedicated_streaming();
            self.lan_update_streaming();
            self.update_world();
            // `LevelChunk.postProcessGeneration` comes before a chunk is sent
            // (`ChunkMap.prepareTickingChunk`, then `onChunkReadyToSend`), ticked or not.
            self.postprocess_chunks()?;
            self.view_pass_send();
        }
        Ok(())
    }

    /// The hub's viewed-level sending for the level in place, without its tick.
    fn view_pass_send(&mut self) {
        let states = self.view_pass_states();
        let spawn = self.world_spawn_position();
        let clock_rate = self.network_clock_rate();
        let sea_level = self.end.locator().map_or(63, |terrain| terrain.sea_level());
        let Some(host) = self.lan.as_mut() else {
            return;
        };
        let mut ctx = TickCtx {
            sea_level,
            world: &mut self.world,
            entities: states.as_slice(),
            next_entity: &mut self.next_entity,
            spawn,
            spawn_angle: self.level.world_spawn_angle,
            spawn_dimension: self.level.spawn_dimension(),
            difficulty: i32::from(self.ui.difficulty),
            difficulty_locked: self.level.difficulty_locked,
            clock_rate,
            tick_rate: self.clock.rate(),
            tick_frozen: self.clock.frozen(),
            tick_steps: self.clock.step_state(),
            collision: Some(self.collision),
            border: &self.border,
            streaming: Some(&self.streaming),
        };
        host.hub.viewed_pass(&mut ctx);
    }

    /// The level's entities as `tick_lan` describes them for the tracking pass: nobody is in the
    /// level, so no player rides one.
    fn view_pass_states(&mut self) -> horizon_client::lan::entity::States {
        let mut states = horizon_client::lan::entity::States::default();
        if !self.lan.as_ref().is_some_and(|h| h.hub.viewed_here()) {
            return states;
        }
        self.lan_assign_ids();
        let Some(host) = self.lan.as_mut() else {
            return states;
        };
        let mut riding = std::mem::take(&mut host.hub.riding);
        self.lan_riding(&[], &mut riding);
        if let Some(host) = self.lan.as_mut() {
            host.hub.riding = riding;
        }
        self.lan_entities(&mut states, true, 0, None);
        self.lan_hook_states(&mut states);
        self.lan_entity_uuids(&mut states);
        self.lan_syncs_looked();
        states
    }
}

#[cfg(test)]
pub(in crate::game) mod tests {
    
    
    


}
