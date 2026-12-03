//! The load figures behind `/tps` and `/mspt`: the tick rate over the last 1, 5 and 15 minutes, the
//! tick times over the last 5 s, 10 s and 1 min, and (on Linux, from `/proc`) the CPU use of the
//! server process, of the whole machine and of each core, plus the process's memory.
//!
//! The dedicated server feeds every tick's duration to [`record`]; once every 20 ticks it closes a
//! sample: the rate those 20 ticks ran at in real time, and the CPU counters' change since the last
//! sample. Nothing here runs per command but the formatting.

use std::collections::VecDeque;
use std::sync::Mutex;
use std::time::{Duration, Instant};

/// Ticks per sample (one second at 20 TPS).
const SAMPLE_TICKS: u32 = 20;
/// The rate windows, in seconds of real time: 1, 5 and 15 minutes.
const RATE_WINDOWS: [f64; 3] = [60.0, 300.0, 900.0];
/// The tick-time windows, in ticks: 5 s, 10 s and 1 min.
const TIME_WINDOWS: [usize; 3] = [100, 200, 1200];

#[derive(Default)]
struct Load {
    /// The last ticks' durations, newest last (at most the largest time window).
    ticks: VecDeque<Duration>,
    /// Each closed sample (its end, its ticks, its seconds), newest last, as far back as the largest window.
    rates: VecDeque<(Instant, u32, f64)>,
    in_sample: u32,
    sample_start: Option<Instant>,
    cpu: Option<Cpu>,
    last: Option<CpuTimes>,
}

/// CPU use over the last sample, in percent of one core (`process`) or of the whole machine.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Cpu {
    pub(super) process: f64,
    pub(super) system: f64,
    pub(super) cores: Vec<f64>,
}

/// Raw counters: the process's CPU ticks, then (busy, total) for the machine and each core.
#[derive(Clone, Debug)]
struct CpuTimes {
    process: u64,
    all: (u64, u64),
    cores: Vec<(u64, u64)>,
}

static LOAD: Mutex<Option<Load>> = Mutex::new(None);

fn with<T>(f: impl FnOnce(&mut Load) -> T) -> T {
    let mut guard = LOAD.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    f(guard.get_or_insert_with(Load::default))
}

/// One server tick took `took` (`MinecraftServer.tickServer`'s bookkeeping).
pub(in crate::game) fn record(took: Duration) {
    with(|load| {
        load.ticks.push_back(took);
        if load.ticks.len() > TIME_WINDOWS[2] {
            load.ticks.pop_front();
        }
        let now = Instant::now();
        let start = *load.sample_start.get_or_insert(now);
        load.in_sample += 1;
        if load.in_sample < SAMPLE_TICKS {
            return;
        }
        let secs = now.duration_since(start).as_secs_f64();
        if secs > 0.0 {
            load.rates.push_back((now, load.in_sample, secs));
            while load.rates.front().is_some_and(|(end, _, _)| now.duration_since(*end).as_secs_f64() > RATE_WINDOWS[2]) {
                load.rates.pop_front();
            }
        }
        load.in_sample = 0;
        load.sample_start = Some(now);
        if let Some(times) = read_cpu_times() {
            if let Some(last) = &load.last {
                load.cpu = Some(cpu_between(last, &times, secs));
            }
            load.last = Some(times);
        }
    });
}

/// The rate over each window of [`RATE_WINDOWS`]: the ticks of the samples that ended in it over their
/// real time, so a tick that stalled for seconds weighs its seconds (an average of per-sample rates
/// counted it as one sample and showed about 20). 20 before the first sample.
pub(super) fn rates() -> [f64; 3] {
    with(|load| window_rates(&load.rates, Instant::now()))
}

fn window_rates(samples: &VecDeque<(Instant, u32, f64)>, now: Instant) -> [f64; 3] {
    RATE_WINDOWS.map(|window| {
        let (ticks, secs) = samples
            .iter()
            .filter(|(end, _, _)| now.duration_since(*end).as_secs_f64() <= window)
            .fold((0u64, 0.0f64), |(t, s), (_, n, secs)| (t + u64::from(*n), s + secs));
        if secs > 0.0 { ticks as f64 / secs } else { 20.0 }
    })
}

/// (average, min, max) tick time in milliseconds over each window of [`TIME_WINDOWS`].
pub(super) fn tick_times() -> [(f64, f64, f64); 3] {
    with(|load| {
        TIME_WINDOWS.map(|n| {
            let ms: Vec<f64> = load
                .ticks
                .iter()
                .rev()
                .take(n)
                .map(|d| d.as_secs_f64() * 1000.0)
                .collect();
            let avg = average(ms.iter().copied()).unwrap_or(0.0);
            let min = ms.iter().copied().fold(f64::INFINITY, f64::min);
            let max = ms.iter().copied().fold(0.0, f64::max);
            (avg, if min.is_finite() { min } else { 0.0 }, max)
        })
    })
}

/// The CPU use over the last sample, when the system tells it.
pub(super) fn cpu() -> Option<Cpu> {
    with(|load| load.cpu.clone())
}

fn average(values: impl Iterator<Item = f64>) -> Option<f64> {
    let (sum, n) = values.fold((0.0, 0usize), |(s, n), v| (s + v, n + 1));
    (n > 0).then(|| sum / n as f64)
}

fn percent(before: (u64, u64), after: (u64, u64)) -> f64 {
    let busy = after.0.saturating_sub(before.0) as f64;
    let total = after.1.saturating_sub(before.1) as f64;
    if total > 0.0 { (busy / total * 100.0).clamp(0.0, 100.0) } else { 0.0 }
}

fn cpu_between(before: &CpuTimes, after: &CpuTimes, secs: f64) -> Cpu {
    let ticks_per_sec = 100.0; // USER_HZ, 100 on every Linux the server runs on
    let process = if secs > 0.0 {
        after.process.saturating_sub(before.process) as f64 / ticks_per_sec / secs * 100.0
    } else {
        0.0
    };
    Cpu {
        process,
        system: percent(before.all, after.all),
        cores: before
            .cores
            .iter()
            .zip(&after.cores)
            .map(|(b, a)| percent(*b, *a))
            .collect(),
    }
}

/// `(busy, total)` of a `/proc/stat` `cpu` line's counters: idle and iowait are not busy.
fn busy_total(fields: &[u64]) -> (u64, u64) {
    let total: u64 = fields.iter().take(8).sum();
    let idle = fields.get(3).copied().unwrap_or(0) + fields.get(4).copied().unwrap_or(0);
    (total.saturating_sub(idle), total)
}

/// Parses `/proc/stat`: the machine's line, then one per core.
fn parse_stat(text: &str) -> Option<((u64, u64), Vec<(u64, u64)>)> {
    let mut all = None;
    let mut cores = Vec::new();
    for line in text.lines() {
        let mut words = line.split_whitespace();
        let Some(name) = words.next() else { continue };
        if !name.starts_with("cpu") {
            continue;
        }
        let fields: Vec<u64> = words.filter_map(|w| w.parse().ok()).collect();
        if name == "cpu" {
            all = Some(busy_total(&fields));
        } else {
            cores.push(busy_total(&fields));
        }
    }
    Some((all?, cores))
}

/// Parses `/proc/self/stat`: utime plus stime (fields 14 and 15, after the command's parentheses).
fn parse_self_stat(text: &str) -> Option<u64> {
    let rest = &text[text.rfind(')')? + 1..];
    let fields: Vec<&str> = rest.split_whitespace().collect();
    // `rest` starts at field 3 (state), so utime (14) and stime (15) are at 11 and 12.
    Some(fields.get(11)?.parse::<u64>().ok()? + fields.get(12)?.parse::<u64>().ok()?)
}

fn read_cpu_times() -> Option<CpuTimes> {
    if !cfg!(target_os = "linux") {
        return None;
    }
    let (all, cores) = parse_stat(&std::fs::read_to_string("/proc/stat").ok()?)?;
    let process = parse_self_stat(&std::fs::read_to_string("/proc/self/stat").ok()?)?;
    Some(CpuTimes { process, all, cores })
}

/// The process's resident memory and the machine's total, in bytes, when the system tells them.
pub(super) fn memory() -> Option<(u64, u64)> {
    if !cfg!(target_os = "linux") {
        return None;
    }
    let kb = |text: &str, key: &str| -> Option<u64> {
        let line = text.lines().find(|l| l.starts_with(key))?;
        line.split_whitespace().nth(1)?.parse::<u64>().ok().map(|k| k * 1024)
    };
    let rss = kb(&std::fs::read_to_string("/proc/self/status").ok()?, "VmRSS:")?;
    let total = kb(&std::fs::read_to_string("/proc/meminfo").ok()?, "MemTotal:")?;
    Some((rss, total))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_stalled_sample_weighs_its_seconds() {
        let now = Instant::now();
        let mut samples = VecDeque::new();
        // 40 normal seconds, then 20 ticks that took 20 s (one tick stalled for about 19 s).
        for i in 0..40u64 {
            samples.push_back((now - Duration::from_secs(60 - i), 20, 1.0));
        }
        samples.push_back((now, 20, 20.0));
        let [one, _, _] = window_rates(&samples, now);
        assert!((one - 820.0 / 60.0).abs() < 0.01, "{one}");
    }

    #[test]
    fn proc_stat_gives_the_machine_and_each_core_with_idle_and_iowait_not_busy() {
        let text = "cpu  100 0 100 700 100 0 0 0 0 0\ncpu0 50 0 50 350 50 0 0 0 0 0\ncpu1 50 0 50 350 50 0 0 0 0 0\nintr 1\n";
        let (all, cores) = parse_stat(text).unwrap();
        assert_eq!(all, (200, 1000));
        assert_eq!(cores, vec![(100, 500), (100, 500)]);
    }

    #[test]
    fn self_stat_reads_utime_and_stime_after_a_name_with_spaces() {
        let text = "4242 (horizon client) S 1 2 3 4 5 6 7 8 9 10 300 200 0 0 20 0";
        assert_eq!(parse_self_stat(text), Some(500));
    }

    #[test]
    fn cpu_is_the_change_between_two_samples() {
        let before = CpuTimes { process: 0, all: (0, 0), cores: vec![(0, 0), (0, 0)] };
        let after = CpuTimes { process: 150, all: (300, 1200), cores: vec![(150, 600), (0, 600)] };
        let cpu = cpu_between(&before, &after, 1.0);
        assert_eq!(cpu.process, 150.0);
        assert_eq!(cpu.system, 25.0);
        assert_eq!(cpu.cores, vec![25.0, 0.0]);
    }
}
