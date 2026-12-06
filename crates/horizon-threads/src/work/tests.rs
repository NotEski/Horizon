use std::hint::black_box;
use std::sync::mpsc;
use std::thread;
use std::time::Duration;

use super::*;
use crate::sampler::test_support::{cpu_count, cpu_hz, ensure, first_passing_run};
use crate::sampler::{self, Config, Kind, Record};

fn cpu_ns() -> u64 {
    let mut t = libc::timespec {
        tv_sec: 0,
        tv_nsec: 0,
    };
    // SAFETY: `t` is a valid out pointer.
    unsafe { libc::clock_gettime(libc::CLOCK_THREAD_CPUTIME_ID, &mut t) };
    t.tv_sec as u64 * 1_000_000_000 + t.tv_nsec as u64
}

fn spin(cpu_ms: u64) {
    let (until, mut x) = (cpu_ns() + cpu_ms * 1_000_000, 1u64);
    while cpu_ns() < until {
        for _ in 0..1 << 16 {
            x = black_box(x.wrapping_mul(6364136223846793005).wrapping_add(1));
        }
    }
    black_box(x);
}

/// Runs `body` on a thread sampled at 1 kHz under `name`, returning its records.
fn sampled(name: &'static str, body: fn()) -> Vec<Record> {
    cpu_hz();
    let (ready, wait) = mpsc::channel();
    let (go, start) = mpsc::channel::<()>();
    let worker = thread::spawn(move || {
        assert!(sampler::sampled_thread(name));
        ready.send(()).unwrap();
        start.recv().unwrap();
        body();
    });
    wait.recv().unwrap();
    let config = Config {
        hz: 1000,
        ..Config::default()
    };
    let mut session = sampler::start(config, |n| n == name).unwrap();
    go.send(()).unwrap();
    let mut records = Vec::new();
    while !worker.is_finished() {
        thread::sleep(Duration::from_millis(20));
        session.drain(|_, r| records.push(*r));
    }
    worker.join().unwrap();
    session.stop(|_, r| records.push(*r));
    records
}

/// The CPU samples of `body` run under `name`.
fn cpu_samples(name: &'static str, body: fn()) -> Vec<Record> {
    sampled(name, body)
        .into_iter()
        .filter(|r| r.kind == Kind::Cpu)
        .collect()
}

#[test]
fn entity_samples_split_by_the_work_done_under_each_type() {
    first_passing_run(|| {
        let samples = cpu_samples("p-entity", || {
            let (a, b) = (entity_id("p-test:a"), entity_id("p-test:b"));
            for _ in 0..8 {
                set_entity(a);
                spin(30);
                set_entity(b);
                spin(10);
            }
            clear_work();
        });
        ensure(samples.len() as u64 > cpu_count(200), || {
            format!("{} samples", samples.len())
        })?;
        let share = |n: &str| {
            let hits = samples
                .iter()
                .filter(|r| name(Space::Entity, r.ctx.entity_type) == Some(n))
                .count();
            hits as f64 / samples.len() as f64
        };
        ensure(
            (share("p-test:a") - 0.75).abs() < 0.1 && (share("p-test:b") - 0.25).abs() < 0.1,
            || format!("A {} B {}", share("p-test:a"), share("p-test:b")),
        )
    });
}

#[test]
fn spans_nest_and_restore_the_outer_one() {
    first_passing_run(|| {
        let samples = cpu_samples("p-span", || {
            let outer = enter_span("p-test-outer");
            spin(20);
            let inner = enter_span("p-test-inner");
            spin(20);
            leave_span(inner);
            spin(20);
            leave_span(outer);
            spin(20);
        });
        ensure(samples.len() as u64 > cpu_count(50), || {
            format!("{} samples", samples.len())
        })?;
        let share = |n: Option<&str>| {
            let hits = samples
                .iter()
                .filter(|r| name(Space::Span, r.ctx.span) == n)
                .count();
            hits as f64 / samples.len() as f64
        };
        let (outer, inner, none) = (
            share(Some("p-test-outer")),
            share(Some("p-test-inner")),
            share(None),
        );
        ensure(
            (outer - 0.5).abs() < 0.15 && (inner - 0.25).abs() < 0.15 && (none - 0.25).abs() < 0.15,
            || format!("outer {outer} inner {inner} none {none}"),
        )
    });
}

#[test]
fn a_reused_address_names_the_new_text() {
    let first = entity_id("p-test:first");
    let mut text = String::from("p-test:first");
    assert_eq!(entity_id(&text), first);
    text.replace_range(.., "p-test:other");
    let other = entity_id(&text);
    assert!(other != first && other != 0);
    assert_eq!(name(Space::Entity, other), Some("p-test:other"));
}
