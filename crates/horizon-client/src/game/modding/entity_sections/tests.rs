use super::*;











fn scope(level: crate::game::Dim) -> Scope {
    Scope {
        epoch: WorldEpoch::new(1),
        level: level.key(),
    }
}

use crate::game::Dim::{Nether, Overworld};

/// The crossings queued since the last call, as a telling takes them.
fn told(sections: &mut EntitySections) -> Vec<Crossing> {
    match sections.begin_telling() {
        Some(batch) => {
            let out = batch.clone();
            sections.end_telling(batch);
            out
        }
        None => Vec::new(),
    }
}

fn crossing(id: u32, old: [i32; 3], new: [i32; 3]) -> Crossing {
    Crossing { id, old, new }
}

#[test]
fn a_section_is_the_floored_block_shifted_by_four() {
    // Blocks 0..=15 are section 0, -1..=-16 section -1, -17 section -2.
    assert_eq!(section_of([0.0, 15.999, 15.0]), [0, 0, 0]);
    assert_eq!(section_of([16.0, 64.0, 31.5]), [1, 4, 1]);
    assert_eq!(section_of([-0.001, -16.0, -16.001]), [-1, -1, -2]);
    // Java's cast saturates and NaN is 0; `Mth.floor` then wraps `MIN - 1` to `MAX`.
    assert_eq!(section_coord(f64::NAN), 0);
    assert_eq!(section_coord(1e300), i32::MAX >> 4);
    assert_eq!(section_coord(f64::from(i32::MIN)), -134_217_728);
    assert_eq!(section_coord(f64::from(i32::MIN) - 0.5), 134_217_727);
    assert_eq!(section_coord(f64::NEG_INFINITY), 134_217_727);
}

#[test]
fn moving_inside_a_section_is_quiet_and_each_edge_is_one_crossing() {
    let mut s = EntitySections::default();
    let w = scope(Overworld);
    s.placed(w, 5, [15.5, 70.0, 3.0]);
    s.moved(w, 5, None, [1.0, 64.0, 15.9]);
    assert!(told(&mut s).is_empty());
    // East over x = 16, then down over y = 64, then north into negative z.
    s.moved(w, 5, None, [16.2, 64.0, 15.9]);
    s.moved(w, 5, None, [16.2, 63.9, 15.9]);
    s.moved(w, 5, None, [16.2, 63.9, -0.1]);
    assert_eq!(
        told(&mut s),
        [
            crossing(5, [0, 4, 0], [1, 4, 0]),
            crossing(5, [1, 4, 0], [1, 3, 0]),
            crossing(5, [1, 3, 0], [1, 3, -1]),
        ]
    );
}

#[test]
fn two_moves_in_one_tick_through_three_sections_are_two_crossings() {
    let mut s = EntitySections::default();
    let w = scope(Overworld);
    // A, then B and C before anything is told: A -> B and B -> C, not A -> C.
    s.placed(w, 9, [8.0, 70.0, 8.0]);
    s.moved(w, 9, None, [24.0, 70.0, 8.0]);
    s.moved(w, 9, None, [-1000.0, -40.0, 5000.0]);
    assert_eq!(
        told(&mut s),
        [
            crossing(9, [0, 4, 0], [1, 4, 0]),
            crossing(9, [1, 4, 0], [-63, -3, 312]),
        ]
    );
}

#[test]
fn a_move_out_and_back_in_one_tick_is_two_crossings() {
    let mut s = EntitySections::default();
    let w = scope(Overworld);
    s.placed(w, 3, [0.5, 70.0, 0.5]);
    s.moved(w, 3, None, [-0.5, 70.0, 0.5]);
    s.moved(w, 3, None, [0.5, 70.0, 0.5]);
    assert_eq!(
        told(&mut s),
        [
            crossing(3, [0, 4, 0], [-1, 4, 0]),
            crossing(3, [-1, 4, 0], [0, 4, 0]),
        ]
    );
}

#[test]
fn a_move_before_the_first_tick_is_told() {
    let mut s = EntitySections::default();
    let w = scope(Overworld);
    // Filed where it joined, then moved before its first tick.
    s.placed(w, 1, [0.5, 70.0, 0.5]);
    s.moved(w, 1, None, [0.5, 90.0, 0.5]);
    // Moved before its join was filed: the boundary's own start is where it was.
    s.moved(w, 2, Some([40.0, 0.0, 40.0]), [56.0, 0.0, 40.0]);
    // Neither filed nor a known start: filed untold.
    s.moved(w, 4, None, [56.0, 0.0, 40.0]);
    assert_eq!(
        told(&mut s),
        [
            crossing(1, [0, 4, 0], [0, 5, 0]),
            crossing(2, [2, 0, 2], [3, 0, 2]),
        ]
    );
}

#[test]
fn another_level_a_respawn_and_another_world_start_untold() {
    let mut s = EntitySections::default();
    s.placed(scope(Overworld), 4, [0.5, 70.0, 0.5]);
    // Changing level files it in the new one, untold; a move there is told.
    s.moved(scope(Nether), 4, None, [100.0, 70.0, 0.5]);
    s.moved(scope(Nether), 4, None, [116.0, 70.0, 0.5]);
    assert_eq!(told(&mut s), [crossing(4, [6, 4, 0], [7, 4, 0])]);
    // Forgotten (a respawn, a removal): filed again untold.
    s.forget(4);
    s.moved(scope(Nether), 4, None, [0.5, 70.0, 0.5]);
    assert!(told(&mut s).is_empty());
    // Another world open reuses ids: what the last one filed is dropped.
    let next = Scope {
        epoch: WorldEpoch::new(2),
        level: Nether.key(),
    };
    s.moved(next, 4, None, [100.0, 70.0, 0.5]);
    assert!(told(&mut s).is_empty());
}

#[test]
fn what_a_listener_moves_waits_for_the_next_telling() {
    let mut s = EntitySections::default();
    let w = scope(Overworld);
    s.placed(w, 6, [0.5, 70.0, 0.5]);
    s.moved(w, 6, None, [16.5, 70.0, 0.5]);
    let batch = s.begin_telling().unwrap();
    assert_eq!(batch, [crossing(6, [0, 4, 0], [1, 4, 0])]);
    // A listener moves it on while the first crossing is told: not told from inside.
    s.moved(w, 6, None, [32.5, 70.0, 0.5]);
    assert!(s.begin_telling().is_none());
    s.end_telling(batch);
    assert_eq!(told(&mut s), [crossing(6, [1, 4, 0], [2, 4, 0])]);
}






