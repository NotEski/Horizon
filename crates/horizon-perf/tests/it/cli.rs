use crate::common;

use std::fs::{self};
use std::time::Duration;

use common::{SERVER, TempDir, health, start, stop, write_capture};
use horizon_perf::cli::{CliError, Env, run};
use horizon_perf::watch::{Event, HealthNote, SlowNote, SlowSpan};
use horizon_perf::wire::{SideName, UnitKind};
use horizon_perf_format::Field;
use horizon_perf_format::v1::*;

fn env(home: Option<&std::path::Path>) -> Env {
    Env {
        horizon_home: home.map(Into::into),
        poll: Duration::from_millis(2),
    }
}

fn args(parts: &[&str]) -> Vec<String> {
    parts.iter().map(|s| s.to_string()).collect()
}

fn output(parts: &[&str], env: &Env) -> Result<String, CliError> {
    let mut out = Vec::new();
    run(&args(parts), env, &mut out)?;
    Ok(String::from_utf8(out).unwrap())
}

fn watched_fields() -> Vec<Field> {
    vec![
        start(SERVER, Kind::Dedicated),
        health(SERVER, 1.0, 20.0),
        Field::String(StringEntry {
            side: SERVER,
            id: 5,
            text: "tick_lan".into(),
        }),
        health(SERVER, 2.0, 19.5),
        Field::Slow(SlowEvent {
            side: SERVER,
            t: 2.5,
            unit: Unit::Tick as i32,
            counter: 48812,
            wall_ms: 312.4,
            top: vec![
                SpanCost {
                    name: 5,
                    wall_ms: 180.2,
                    ..Default::default()
                },
                SpanCost {
                    name: 9,
                    wall_ms: 61.0,
                    ..Default::default()
                },
            ],
            ..Default::default()
        }),
        Field::Mark(Mark {
            side: SERVER,
            t: 2.75,
            name: "after the fix".into(),
        }),
        health(SERVER, 3.0, 10.0),
        stop(SERVER, 3.0),
    ]
}

const WATCHED_LINES: [&str; 7] = [
    "   0.0s  server  capture started (dedicated)",
    "   1.0s  server  TPS 20.0 · RSS 0 MB · 0 players",
    "   2.0s  server  TPS 19.5 · RSS 0 MB · 0 players",
    "   2.5s  server  slow tick 48812: 312.4 ms (tick_lan 180.2, #9 61.0)",
    "   2.8s  server  mark after the fix",
    "   3.0s  server  TPS 10.0 · RSS 0 MB · 0 players",
    "   3.0s  server  stopped (normal)",
];

fn lines(skip: &[usize]) -> String {
    WATCHED_LINES
        .iter()
        .enumerate()
        .filter(|(i, _)| !skip.contains(i))
        .map(|(_, l)| format!("{l}\n"))
        .collect()
}

#[test]
fn follow_prints_health_slow_events_marks_and_the_end_of_a_finished_file() {
    let dir = TempDir::new("follow-done");
    let path = dir.path().join("a.hzperf");
    fs::write(&path, write_capture(&watched_fields()).bytes).unwrap();
    let text = output(&["follow", path.to_str().unwrap()], &env(None)).unwrap();
    assert_eq!(text, lines(&[]));
}

#[test]
fn every_keeps_health_lines_at_least_that_far_apart_but_never_drops_slow_events() {
    let dir = TempDir::new("follow-every");
    let path = dir.path().join("a.hzperf");
    fs::write(&path, write_capture(&watched_fields()).bytes).unwrap();
    let text = output(
        &["follow", path.to_str().unwrap(), "--every", "2"],
        &env(None),
    )
    .unwrap();
    assert_eq!(text, lines(&[2]));
}

#[test]
fn follow_json_prints_one_object_per_line() {
    let dir = TempDir::new("follow-json");
    let path = dir.path().join("a.hzperf");
    fs::write(&path, write_capture(&watched_fields()).bytes).unwrap();
    let text = output(&["follow", path.to_str().unwrap(), "--json"], &env(None)).unwrap();
    let lines: Vec<Event> = text
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect();
    assert_eq!(lines.len(), 7);
    assert_eq!(
        lines[1],
        Event::Health(HealthNote {
            side: SideName::Server,
            t: 1.0,
            rss_mb: 0.0,
            tps: Some(20.0),
            mspt_avg: None,
            mspt_p95: None,
            mspt_max: None,
            fps: None,
            frame_ms_p95: None,
            players: Some(0),
        })
    );
    assert_eq!(
        lines[3],
        Event::Slow(SlowNote {
            side: SideName::Server,
            t: 2.5,
            unit: UnitKind::Tick,
            counter: 48812,
            wall_ms: f64::from(312.4f32),
            top: vec![
                SlowSpan {
                    name: "tick_lan".into(),
                    wall_ms: f64::from(180.2f32)
                },
                SlowSpan {
                    name: "#9".into(),
                    wall_ms: 61.0
                },
            ],
        })
    );
}
