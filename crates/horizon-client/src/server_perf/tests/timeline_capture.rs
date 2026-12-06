use super::*;
use crate::spans;
use timeline::Caps;

fn timeline_options(caps: Caps) -> CaptureOptions {
    CaptureOptions {
        timeline: Some(caps),
        ..options(100.0)
    }
}

#[test]
fn a_second_capture_does_not_take_over_a_running_timeline() {
    let _timeline = timeline::test_lock();
    let scratch = Scratch::new("timeline-twice");
    let (mut first, mut second) = (ServerPerf::new(0.0, 250.0), ServerPerf::new(0.0, 250.0));
    first
        .start_capture(0.0, &scratch.0, timeline_options(Caps::default()))
        .unwrap();
    second
        .start_capture(0.0, &scratch.0, timeline_options(Caps::default()))
        .unwrap();
    let second = stop(&mut second, 1.0, R::Normal).unwrap().unwrap();
    assert!(
        spans::timeline::on(),
        "the second capture left the first one's timeline alone"
    );
    let first = stop(&mut first, 1.0, R::Normal).unwrap().unwrap();
    let on = |path: &Path| read(path).start[0].options.as_ref().unwrap().timeline;
    assert_eq!((on(&first.path), on(&second.path)), (true, false));
}
