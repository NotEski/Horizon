//! Read-only chunk facts that never request residency.
use super::Game;
use horizon_core::random::{RandomSource, slime_chunk_random};
use mod_api::ChunkRef;

impl Game<'_> {
    pub(super) fn chunk_is_slime_chunk(&self, chunk: ChunkRef) -> Option<bool> {
        let seed = self.level_seed(chunk.level())?;
        let [x, z] = chunk.pos();
        // Reuse the same world-bound validation as handles for unloaded chunks.
        self.level_chunk_ref(chunk.level(), [x, z])?;
        Some(
            slime_chunk_random(x, z, seed, 987_234_911)
                .next_int_bound(10)
                .unwrap_or(1)
                == 0,
        )
    }
}

#[cfg(test)]
mod tests {
    
    

}
