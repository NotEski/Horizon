// game-module-visibility: pub(crate)
//! The `friction` Part method (`IBlockExtension.getFriction`). The client library asks through
//! `native_client_hooks`; only a state whose block has a subscribing part is converted.
use super::api_values::{TryIntoApi, block_state};
use super::{Game, boats::Boat};
use horizon_core::position::BlockPos;
use horizon_world::{native_load_context::LoopContext, registry::BlockStateId};

/// The game's side of `horizon_client::motion::native_friction`.
pub(crate) fn friction(
    context: &LoopContext,
    entity: u32,
    kind: &str,
    pos: BlockPos,
    state: BlockStateId,
    friction: &mut f32,
) {
    if !block_state::block_listens(mod_api::HookId::Friction, state) {
        return;
    }
    let Ok(state) = state.try_into_api() else {
        return;
    };
    mod_api::dispatch_friction(
        &horizon_client_render::api_context::LoopReader(context).context(),
        entity,
        kind,
        pos,
        state,
        friction,
    );
}

impl Game<'_> {
    /// The friction of `state` at `pos` under the boat `b` (`AbstractBoat.getGroundFriction`,
    /// `Leashable.angularFriction`), from `own`, the block's value. A boat's type is a built
    /// name, so it is built only when the block has a part to answer.
    pub(super) fn boat_friction(
        &self,
        b: &Boat,
        pos: BlockPos,
        state: BlockStateId,
        own: f32,
    ) -> f32 {
        if !block_state::block_listens(mod_api::HookId::Friction, state) {
            return own;
        }
        let mut friction = own;
        let kind = b.entity_type();
        horizon_client::motion::native_friction(
            &self.loop_context,
            b.id,
            &kind,
            pos,
            state,
            &mut friction,
        );
        friction
    }
}

#[cfg(test)]
mod tests {
    
    
    
    
    
    
    


}
