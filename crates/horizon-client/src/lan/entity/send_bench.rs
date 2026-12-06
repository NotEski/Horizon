//! Opt-in measurements of this PR's send strategies, with identical inputs and packet checks.
//! See docs/performance/tracker-send.md. Normal tests and `--ignored` alone do not measure.

#[cfg(feature = "tracker-send-bench")]
#[global_allocator]
static ALLOCATOR: horizon_threads::GameAllocator = horizon_threads::GAME_ALLOCATOR;
