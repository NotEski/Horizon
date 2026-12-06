use crate::common;

use std::path::PathBuf;

use common::{query, tick_rows};

fn committed() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/pacing_slow_frames.hzperf")
}

#[test]
fn the_committed_pacing_fixture_lists_its_slow_frames_slowest_first_with_the_ring_from_before_the_capture()
 {
    let path = committed();
    let reply = query(&[
        "ticks",
        path.to_str().unwrap(),
        "--side",
        "client",
        "--worst",
        "1000",
    ]);
    let frames: Vec<_> = tick_rows(&reply)
        .iter()
        .map(|t| (t.id.as_str(), t.wall_ms, t.cpu_ms))
        .collect();
    assert_eq!(
        frames,
        [
            ("k:30", 300.0, 280.0),
            ("k:340", 130.0, 18.0),
            ("k:410", 62.5, 60.0),
            ("k:120", 45.0, 12.0),
            ("k:500", 21.0, 5.0),
            ("k:520", 15.0, 5.0),
        ]
    );
    let before: Vec<_> = tick_rows(&reply).iter().map(|t| t.before_capture).collect();
    assert_eq!(before, [true, false, false, false, false, false]);
    let spans: Vec<_> = tick_rows(&reply)[1]
        .spans
        .iter()
        .map(|s| (s.0.as_str(), s.1, s.2, s.3))
        .collect();
    assert_eq!(spans, [("submit", 0, 110.0, 1.0), ("tick", 0, 12.0, 11.0)]);
}
