//! Block-state facts a mod reads without a position (light, friction, solid render, the
//! correct-tool rule) and a player's harvest rule: the game's own tables (`StateFacts`, the
//! world's `Items::correct_for_drops` as the dig reads it).
use super::Game;
use super::native_server::PlayerRead;
use horizon_client::items::ItemStack;
use horizon_world::registry::BlockStateId;
use mod_api::PlayerRef;

impl Game<'_> {
    /// `BlockState.getLightEmission()`. None for an unknown state.
    pub(super) fn block_state_light_emission(&self, state: BlockStateId) -> Option<u8> {
        self.pack.assets.registry.state(state)?;
        Some(self.res.facts().get(state).emission)
    }
    /// `Block.getFriction()`. None for an unknown state.
    pub(super) fn block_state_friction(&self, state: BlockStateId) -> Option<f32> {
        self.pack.assets.registry.state(state)?;
        Some(self.res.facts().get(state).friction)
    }
    /// `BlockState.isSolidRender()`. None for an unknown state.
    pub(super) fn block_state_solid_render(&self, state: BlockStateId) -> Option<bool> {
        self.pack.assets.registry.state(state)?;
        Some(self.res.facts().get(state).solid_render)
    }
    /// `BlockTags.FIRE` (`minecraft:fire`, `minecraft:soul_fire`): the state's block is in the tag.
    /// None for an unknown state.
    pub(super) fn block_state_is_fire(&self, state: BlockStateId) -> Option<bool> {
        self.pack.assets.registry.state(state)?;
        let name = &self.res.facts().get(state).name;
        Some(self.items().block_in_tag("minecraft:fire", name))
    }
    /// `BlockState.isRedstoneConductor` for the state alone (without a level). None for an unknown
    /// state.
    pub(super) fn block_state_is_redstone_conductor(&self, state: BlockStateId) -> Option<bool> {
        self.pack.assets.registry.state(state)?;
        Some(
            self.res.behaviours().facts(state).flags
                & horizon_world::level::data::state_flags::CONDUCTOR
                != 0,
        )
    }
    /// `BlockState.requiresCorrectToolForDrops()`. None for an unknown state.
    pub(super) fn block_state_requires_correct_tool(&self, state: BlockStateId) -> Option<bool> {
        self.pack.assets.registry.state(state)?;
        Some(self.res.facts().get(state).requires_tool)
    }
    /// `ItemStack.isCorrectToolForDrops(state)`. None for an unknown state.
    pub(super) fn block_state_correct_tool_for_drops(
        &self,
        state: BlockStateId,
        stack: &ItemStack,
    ) -> Option<bool> {
        self.pack.assets.registry.state(state)?;
        let name = &self.res.facts().get(state).name;
        Some(self.items().correct_for_drops(Some(stack), name))
    }
    /// `Player.hasCorrectToolForDrops(state)` for the stack in the player's selected slot,
    /// without the mods' harvest hooks. None for an unknown state or an unavailable player.
    pub(super) fn player_has_correct_tool_for_drops(
        &self,
        player: PlayerRef,
        state: BlockStateId,
    ) -> Option<bool> {
        self.pack.assets.registry.state(state)?;
        // The selected hotbar stack (`Inventory.getSelectedItem`), never the acting hand: an
        // off-hand use leaves the player's tool rule as it was.
        let held = match self.player_read_both(player)? {
            PlayerRead::Acting { .. } => self.stack_in(self.selected),
            PlayerRead::Guest(guest) => guest.inventory.get(guest.selected)?.as_ref(),
        };
        let facts = self.res.facts().get(state);
        Some(
            self.items()
                .has_correct_tool_for_drops(held, facts.requires_tool, &facts.name),
        )
    }
}

#[cfg(test)]
mod tests {
    
    
    
    

}
