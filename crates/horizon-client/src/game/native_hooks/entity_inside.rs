use super::*;

/// The hook points. Each does nothing in Horizon.
impl HitLevel<'_> {
    /// `Block.entityInside`: an entity's sweep crossed a block with a part for it
    /// (`precise` is `Entity.checkInsideBlocks`' flag), told mid-sweep, on the level
    /// host a hit or a landing uses. The part draws the level's random in vanilla's
    /// order and queues its writes on the event: the typed entity writes and effects
    /// apply to the swept entity inside its own tick, and the level writes land at the
    /// touched block at the batch end, guarded on the state. Generated dispatch stages
    /// every requested API `InsideWrite` before committing; an invalid state refuses
    /// the whole callback's output.
    pub(in crate::game) fn native_entity_inside(
        &mut self,
        call: super::fire::EntityInsideCall<'_>,
    ) {
        self.fire_entity_inside(call);
    }
}


