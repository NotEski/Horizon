//! Chunk aliases: a level whose chunk positions name other, stored chunks.
//!
//! A level may say that chunk (`cx`, `cz`) is the same chunk as a stored one, moved by a whole
//! number of chunks: a block at any alias of a position is the block stored at the stored one.
//! The level keeps each stored chunk once, and everything keyed by a position (chunks, blocks,
//! block entities, scheduled ticks, block events) reads and writes it from any alias. A level
//! whose X repeats is one alias; a torus or two linked regions are others. Vanilla levels have
//! none, and every lookup then takes the path it always did.

use std::sync::Arc;

/// Which stored chunk each chunk position of a level names.
pub trait ChunkAlias: std::fmt::Debug + Send + Sync {
    /// The stored chunk that chunk (`cx`, `cz`) names: itself, when it is stored. Pure, and
    /// stored chunks name themselves (`stored(stored(c)) == stored(c)`).
    fn stored(&self, cx: i32, cz: i32) -> [i32; 2];
}

/// A level's chunk alias, or none: what storage keys by. Cheap to clone.
#[derive(Clone, Debug, Default)]
pub struct LevelAlias(Option<Arc<dyn ChunkAlias>>);

impl LevelAlias {
    pub fn new(alias: Option<Arc<dyn ChunkAlias>>) -> Self {
        Self(alias)
    }
    /// Whether the level has an alias.
    #[inline(always)]
    pub fn is_some(&self) -> bool {
        self.0.is_some()
    }
    /// The stored chunk chunk (`cx`, `cz`) names.
    #[inline(always)]
    pub fn chunk(&self, cx: i32, cz: i32) -> (i32, i32) {
        match &self.0 {
            None => (cx, cz),
            Some(alias) => {
                let [x, z] = alias.stored(cx, cz);
                (x, z)
            }
        }
    }
    /// The stored block column block column (`x`, `z`) names: moved by its chunk's offset.
    #[inline(always)]
    pub fn block(&self, x: i32, z: i32) -> (i32, i32) {
        match &self.0 {
            None => (x, z),
            Some(alias) => {
                let [sx, sz] = alias.stored(x >> 4, z >> 4);
                (x + ((sx - (x >> 4)) << 4), z + ((sz - (z >> 4)) << 4))
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A stand-in: X repeats every `.0` chunks.
    #[derive(Debug)]
    struct RepeatX(i32);
    impl ChunkAlias for RepeatX {
        fn stored(&self, cx: i32, cz: i32) -> [i32; 2] {
            [cx.rem_euclid(self.0), cz]
        }
    }

    #[test]
    fn no_alias_is_identity_and_blocks_move_by_their_chunks_offset() {
        let none = LevelAlias::default();
        assert_eq!(none.chunk(-9, 4), (-9, 4));
        assert_eq!(none.block(-130, 7), (-130, 7));
        let ring = LevelAlias::new(Some(Arc::new(RepeatX(4))));
        assert_eq!(ring.chunk(5, -2), (1, -2));
        assert_eq!(ring.chunk(-1, 0), (3, 0));
        // Block -1 is in chunk -1, stored as chunk 3: block 63, same Z.
        assert_eq!(ring.block(-1, -20), (63, -20));
        assert_eq!(ring.block(64 + 17, 3), (17, 3));
        assert_eq!(ring.block(17, 3), (17, 3));
    }
}
