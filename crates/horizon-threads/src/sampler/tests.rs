use std::hint::black_box;
use std::sync::mpsc;
use std::thread;
use std::time::Duration;

use super::test_support::{cpu_count, cpu_hz, ensure, first_passing_run, spin_share_permille};
use super::*;

const fn at_1khz(unwind: Unwind, ring_samples: usize) -> Config {
    Config {
        hz: 1000,
        ring_samples,
        unwind,
        stack_copy_kib: 16,
        wall: false,
    }
}

const HZ_1K: Config = at_1khz(Unwind::Auto, 256);
const COPY_1K: Config = at_1khz(Unwind::StackCopy, 256);

fn cpu_ns() -> u64 {
    os::thread_cpu_ns()
}

#[inline(never)]
fn spin_known(cpu_ms: u64) {
    let (until, mut x) = (cpu_ns() + cpu_ms * 1_000_000, 1u64);
    while cpu_ns() < until {
        for _ in 0..1 << 20 {
            x = black_box(
                x.wrapping_mul(6364136223846793005)
                    .wrapping_add(1442695040888963407),
            );
        }
    }
    black_box(x);
}

fn in_spin_known(record: &Record) -> bool {
    let f = spin_known as *const () as usize;
    record.stack().iter().any(|a| (f..f + 512).contains(a))
}

/// Frames of `recurse` in a record's stack.
fn recurse_frames(record: &Record) -> usize {
    let f = recurse as *const () as usize;
    record
        .stack()
        .iter()
        .filter(|a| (f..f + 512).contains(a))
        .count()
}

#[inline(never)]
fn recurse(depth: u32, cpu_ms: u64) -> u64 {
    if black_box(depth) == 0 {
        spin_known(cpu_ms);
        return 0;
    }
    black_box(recurse(depth - 1, cpu_ms)) + u64::from(depth)
}

/// Runs `body` on a thread sampled under `name`, draining its ring as it goes.
fn sampled<T: Send + 'static>(
    name: &'static str,
    config: Config,
    body: fn() -> T,
) -> (Vec<Record>, Stats, T) {
    let (ready, wait) = mpsc::channel();
    let (go, start) = mpsc::channel::<()>();
    let worker = thread::spawn(move || {
        assert!(sampled_thread(name));
        ready.send(()).unwrap();
        start.recv().unwrap();
        body()
    });
    wait.recv().unwrap();
    let mut session = start_session(config, name);
    go.send(()).unwrap();
    let mut records = Vec::new();
    while !worker.is_finished() {
        thread::sleep(Duration::from_millis(20));
        session.drain(|_, r| records.push(*r));
    }
    let value = worker.join().unwrap();
    let stats = session.stop(|_, r| records.push(*r));
    (records, stats, value)
}

fn start_session(config: Config, name: &'static str) -> Session {
    cpu_hz();
    start(config, |n| n == name).expect("start sampling")
}

fn cpu(records: &[Record]) -> Vec<&Record> {
    records.iter().filter(|r| r.kind == Kind::Cpu).collect()
}

fn busy_function_is_in_its_threads_samples(name: &'static str, config: Config) {
    first_passing_run(|| {
        let (records, stats, ()) = sampled(name, config, || spin_known(200));
        let samples = cpu(&records);
        let found = samples.iter().filter(|r| in_spin_known(r)).count();
        ensure(
            (cpu_count(140)..=cpu_count(260)).contains(&(samples.len() as u64)),
            || format!("{} samples for 200 ms of CPU at 1 kHz", samples.len()),
        )?;
        ensure(found * 10 >= samples.len() * 8, || {
            format!("{found} of {} samples hold spin_known", samples.len())
        })?;
        ensure(
            (stats.samples, stats.dropped) == (samples.len() as u64, 0),
            || format!("{stats:?} for {} drained samples", samples.len()),
        )
    });
}

#[test]
fn a_busy_function_is_in_its_threads_samples() {
    busy_function_is_in_its_threads_samples("t-busy", HZ_1K);
}

#[test]
fn a_busy_function_is_found_by_unwinding_a_stack_copy() {
    busy_function_is_in_its_threads_samples("t-busy-copy", COPY_1K);
}

fn deep_recursion_unwinds(name: &'static str, config: Config) {
    first_passing_run(|| {
        let (records, ..) = sampled(name, config, || {
            recurse(40, 150);
        });
        let samples = cpu(&records);
        let deep = samples.iter().filter(|r| recurse_frames(r) >= 35).count();
        ensure(samples.len() as u64 > cpu_count(80), || {
            format!("{} samples", samples.len())
        })?;
        ensure(deep * 10 >= samples.len() * 8, || {
            format!(
                "{deep} of {} samples hold at least 35 of the 41 recurse frames",
                samples.len()
            )
        })
    });
}

#[test]
fn a_forty_deep_recursion_unwinds_from_a_stack_copy() {
    deep_recursion_unwinds("t-deep-copy", COPY_1K);
}

#[test]
fn a_forty_deep_recursion_unwinds_in_this_builds_default_mode() {
    deep_recursion_unwinds("t-deep", HZ_1K);
}

#[test]
fn context_shares_follow_the_work() {
    first_passing_run(|| {
        let (records, ..) = sampled("t-context", HZ_1K, || {
            for _ in 0..8 {
                set_entity_type(1);
                spin_known(30);
                set_entity_type(2);
                spin_known(10);
            }
        });
        let samples = cpu(&records);
        ensure(samples.len() as u64 > cpu_count(200), || {
            format!("{} samples", samples.len())
        })?;
        let share = |t| {
            samples.iter().filter(|r| r.ctx.entity_type == t).count() as f64 / samples.len() as f64
        };
        ensure(
            (share(1) - 0.75).abs() < 0.1 && (share(2) - 0.25).abs() < 0.1,
            || format!("A {} B {}", share(1), share(2)),
        )
    });
}

#[test]
fn only_the_slow_ticks_samples_are_kept() {
    first_passing_run(|| {
        let (records, ..) = sampled("t-ticks", HZ_1K, || {
            for tick in 1..=6u64 {
                set_tick(tick);
                let started = cpu_ns();
                spin_known(if tick == 4 { 100 } else { 5 });
                tick_end(cpu_ns() - started);
            }
        });
        let kept: Vec<_> = slow_tick_samples(&records, 50_000_000).collect();
        ensure(
            cpu(&records).len() > kept.len() + cpu_count(5) as usize,
            || "the fast ticks sampled too".into(),
        )?;
        ensure(
            kept.len() as u64 > cpu_count(50) && kept.iter().all(|r| r.ctx.tick == 4),
            || format!("kept {} samples", kept.len()),
        )?;
        let markers: Vec<_> = records
            .iter()
            .filter(|r| r.kind == Kind::Tick)
            .map(|r| r.ctx.tick)
            .collect();
        ensure(markers == [1, 2, 3, 4, 5, 6], || {
            format!("markers {markers:?}")
        })?;
        let found = kept.iter().filter(|r| in_spin_known(r)).count();
        ensure(found * 10 >= kept.len() * 8, || {
            format!("{found} of {} kept samples hold spin_known", kept.len())
        })
    });
}

#[test]
fn a_spinning_thread_has_wall_samples_that_are_running() {
    let config = Config {
        wall: true,
        ..COPY_1K
    };
    first_passing_run(|| {
        let (records, stats, share) = sampled("t-wall-spin", config, || {
            spin_share_permille(200, spin_known)
        });
        let wall = records.iter().filter(|r| r.kind == Kind::Wall).count();
        let running = records
            .iter()
            .filter(|r| r.kind == Kind::Wall && r.value == 1)
            .count();
        ensure((60..=600).contains(&wall), || {
            format!("{wall} wall samples in 200 ms at 1 kHz")
        })?;
        // Below a third of a CPU the runner is too busy to tell running from waiting.
        ensure(share >= 333, || {
            format!("the spinning thread ran only {share}/1000 of the time")
        })?;
        // Running samples follow the CPU the thread received, give or take a fifth: a sampler
        // that calls a spinning thread waiting (or labels by anything but its CPU time) falls
        // far below.
        ensure(running * 1000 >= wall * (share as usize - 200), || {
            format!(
                "{running} of {wall} marked running while spinning, with {share}/1000 of the CPU"
            )
        })?;
        ensure(stats.samples as usize > wall, || {
            format!("the CPU timer sampled too: {stats:?}")
        })
    });
}
