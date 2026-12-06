//! `PortalForcer.findClosestPortalPosition` may read a portal from a saved
//! chunk, but `getLargestRectangleAround` reads the level's blocks: a portal
//! whose rectangle reaches a chunk that has not loaded must wait for it, not
//! be read as air.

use super::*;

/// The walk stops at the first position missing from `portals`, and that
/// position is read by `largest_rectangle_around` to end the rectangle. When
/// the portal-block scan was cut short, the position can be portal in the
/// level, so its chunk has to load before the rectangle is measured.
#[test]
fn the_chunk_of_the_first_non_portal_position_waits() {
    let found = BlockPos::new(30, 64, 8);
    // A run the scan cut at x=47: the rectangle continues to x=50 once
    // chunk (3, 0) is loaded.
    let portals: Vec<_> = (31..=47)
        .map(|x| BlockPos::new(x, 64, 8))
        .collect();
    assert_eq!(
        exit_rectangle_chunks(&portals, found),
        vec![(1, 0), (2, 0), (3, 0)]
    );
}
