//! Ticking eligibility through the same predicates as the server's tick phases.
use super::Game;
use mod_api::LevelRef;

impl Game<'_> {
    fn native_tick_position(&self, level: LevelRef, pos: [i32; 3]) -> Option<bool> {
        if !self.level_in_place(level) {
            return None;
        }
        Some(
            self.level_in_world_bounds(level, pos)?
                && self.chunk(level, [pos[0] >> 4, pos[2] >> 4]).is_some(),
        )
    }

    pub(super) fn level_entity_ticking(&self, level: LevelRef, pos: [i32; 3]) -> Option<bool> {
        Some(self.native_tick_position(level, pos)? && self.entity_ticking_area()(pos[0], pos[2]))
    }

    pub(super) fn level_should_tick_blocks_at(
        &self,
        level: LevelRef,
        pos: [i32; 3],
    ) -> Option<bool> {
        Some(self.native_tick_position(level, pos)? && self.block_ticking_at(pos[0], pos[2]))
    }
}

#[cfg(test)]
mod tests {
    
    
    
    
    

}
