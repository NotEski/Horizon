use super::*;
use horizon_client::items::BlockLootRoll;

impl GameLevel<'_> {
    /// A block's loot table reads an enchantment's level
    /// (`ApplyBonusCount.run`, `BonusLevelTableCondition.test`): NeoForge's
    /// `EnchantedBlockLootEvent`. Change `level` to change what that read
    /// uses. Server-side, authoritative levels only.
    #[inline(always)]
    pub(in crate::game) fn native_enchanted_block_loot(
        &self,
        call: super::fire::EnchantedBlockLootCall<'_>,
    ) {
        self.fire_enchanted_block_loot(call);
    }
    /// `Block.getDrops` of `state` at `pos` for `entity`, from its table's
    /// random sequence, else the level random, the mods having their say on
    /// the levels the table reads. The roll decides each read, the level
    /// fires the hook and the roll goes on with the answer; so the listeners
    /// can hold this level, the roll keeps the randoms until it ends.
    pub(in crate::game) fn roll_block_loot(
        &mut self,
        pos: BlockPos,
        state: BlockStateId,
        entity: Option<EntityRef>,
        roll: BlockLootRoll<'_>,
    ) -> Vec<ItemStack> {
        let (items, registry, seed) = (self.items, self.registry, self.seed);
        if !self.native_authoritative
            || !mod_api::__private::listened(mod_api::HookId::EnchantedBlockLoot)
        {
            let sequences = Some((&mut *self.rand_sequences, seed));
            return items.block_drops(registry, state, roll, &mut self.world.random, sequences);
        }
        let mut random = self.world.random.clone();
        let mut sequences = std::mem::take(&mut *self.rand_sequences);
        let tool = roll.held;
        let level = &*self;
        let levels = |enchantment: &str, mut read: u32| {
            if let Some(enchantment) = horizon_client::enchantment_levels::identifier(enchantment) {
                level.native_enchanted_block_loot(super::fire::EnchantedBlockLootCall {
                    dimension: level.dimension,
                    pos,
                    state,
                    tool,
                    enchantment: &enchantment,
                    level: &mut read,
                    entity,
                });
            }
            read
        };
        let roll = BlockLootRoll {
            levels: Some(&levels),
            ..roll
        };
        let drops = items.block_drops(
            registry,
            state,
            roll,
            &mut random,
            Some((&mut sequences, seed)),
        );
        self.world.random = random;
        *self.rand_sequences = sequences;
        drops
    }
}

#[cfg(test)]
mod tests {
    
    
    
    
    
    
    



}
