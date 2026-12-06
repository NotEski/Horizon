//! The portal blocks of saved chunks an exit portal search read (`SaveDir::saved_portal_blocks`),
//! each kept until its chunk is written again (#15798).
use super::super::*;

/// Saved chunks whose portal blocks are kept: an Overworld exit search reads 19 x 19 of them.
const KEPT: usize = 1 << 16;

/// The cache behind [`SaveDir::saved_portal_blocks`].
#[derive(Default)]
pub(super) struct SavedPortals(Mutex<Kept>);

/// `writes` counts the region writes queued, so a search that read a chunk while it was being
/// written again doesn't keep what it read.
#[derive(Default)]
struct Kept {
    chunks: crate::fast_hash::FxHashMap<(i32, i32), Arc<[BlockPos]>>,
    writes: u64,
}

/// The blocks of a chunk without a portal: one allocation shared by every such chunk.
fn none() -> Arc<[BlockPos]> {
    static NONE: std::sync::OnceLock<Arc<[BlockPos]>> = std::sync::OnceLock::new();
    NONE.get_or_init(|| Arc::new([])).clone()
}

impl SavedPortals {
    /// The folder queued these chunks to be written: a search reads them again from now on (the
    /// queued records are already where a read finds them).
    pub(super) fn written(&self, folder: Folder, chunks: impl Iterator<Item = (i32, i32)>) {
        if folder != Folder::Region {
            return;
        }
        if let Ok(mut kept) = self.0.lock() {
            kept.writes += 1;
            for key in chunks {
                kept.chunks.remove(&key);
            }
        }
    }
}

impl SaveDir {
    /// The blocks `is_portal` finds in the saved chunk at `x, z` (none without one), read once and
    /// kept until this folder writes the chunk again: an exit portal search
    /// (`PortalForcer.findClosestPortalPosition`) reads up to 19 x 19 chunks that aren't loaded,
    /// for every entity that arrives, and decoding them each time held the tick up for tens of
    /// milliseconds. `is_portal` must be the same test on every call.
    pub fn saved_portal_blocks(
        &self,
        x: i32,
        z: i32,
        registry: &BlockRegistry,
        biomes: &Biomes,
        is_portal: impl Fn(BlockStateId) -> bool,
    ) -> Arc<[BlockPos]> {
        let writes = match self.outstanding.portals.0.lock() {
            Ok(kept) => {
                if let Some(found) = kept.chunks.get(&(x, z)) {
                    return found.clone();
                }
                kept.writes
            }
            Err(_) => u64::MAX,
        };
        // A read that failed finds none now, but isn't kept: the next search reads it again.
        let (found, confirmed): (Arc<[BlockPos]>, bool) =
            match self.try_load(x, z, registry, biomes) {
                Ok(Some(chunk)) => {
                    let blocks = chunk.blocks_where(&is_portal);
                    (
                        if blocks.is_empty() {
                            none()
                        } else {
                            blocks.into()
                        },
                        true,
                    )
                }
                Ok(None) => (none(), true),
                Err(()) => (none(), false),
            };
        if confirmed
            && let Ok(mut kept) = self.outstanding.portals.0.lock()
            && kept.writes == writes
        {
            if kept.chunks.len() >= KEPT {
                kept.chunks.clear();
            }
            kept.chunks.insert((x, z), found.clone());
        }
        found
    }
}

#[cfg(test)]
mod tests {}
