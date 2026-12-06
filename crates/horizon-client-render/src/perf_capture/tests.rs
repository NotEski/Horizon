use std::time::{Duration, SystemTime};

use horizon_perf_format::v1::{SampleProfile, Side, StringEntry, Unit};
use horizon_threads::profile::{Aggregate, Config, Profile};
use horizon_threads::sampler::{Context, Kind, Record, Stats};
use horizon_threads::unwind::MAX_FRAMES;

use super::*;

fn record(kind: Kind, ctx: Context, value: u64, stack: &[usize]) -> Record {
    let mut frames = [0; MAX_FRAMES];
    frames[..stack.len()].copy_from_slice(stack);
    Record {
        kind,
        depth: stack.len() as u8,
        ctx,
        value,
        frames,
    }
}

fn profile_of(agg: Aggregate, config: Config) -> Profile {
    Profile {
        agg,
        config,
        stats: Stats::default(),
        elapsed: Duration::from_secs(10),
        started: SystemTime::now(),
        writer_cpu_ns: 0,
    }
}

struct Converted {
    samples: SampleProfile,
    strings: Vec<StringEntry>,
}

impl Converted {
    fn text(&self, id: u32) -> &str {
        match id {
            0 => "",
            id => &self.strings.iter().find(|s| s.id == id).unwrap().text,
        }
    }

    fn function(&self, row: u32) -> &str {
        self.text(self.samples.functions.as_ref().unwrap().name[row as usize])
    }

    /// Function names from the root down to `node`.
    fn path(&self, node: u32) -> Vec<&str> {
        let nodes = self.samples.nodes.as_ref().unwrap();
        let mut path = vec![self.function(nodes.function[node as usize])];
        let mut at = node as usize;
        while nodes.thread_root[at] == 0 {
            at = nodes.parent[at] as usize;
            path.push(self.function(nodes.function[at]));
        }
        path.reverse();
        path
    }
}

fn convert(profile: &Profile) -> Converted {
    let mut interner = Interner::default();
    let samples = sample_profile(
        profile,
        None,
        Side::Server,
        Unit::Tick,
        &|id| (id == 7).then(|| "minecraft:hopper".to_owned()),
        &mut interner,
    );
    Converted {
        samples,
        strings: interner.take_new(Side::Server),
    }
}

#[test]
fn a_sample_with_no_stack_hangs_off_an_unknown_root() {
    let mut agg = Aggregate::new(50_000_000);
    agg.add("tick", &record(Kind::Cpu, Context::default(), 0, &[]));
    agg.finish();
    let c = convert(&profile_of(agg, Config::default()));
    let w = c.samples.weights.as_ref().unwrap();
    assert_eq!(c.path(w.node[0]), ["[unknown]"]);
}

#[test]
fn overhead_counts_lost_samples_and_the_writers_share_of_a_core() {
    let mut agg = Aggregate::new(1);
    agg.lost = 4;
    let mut profile = profile_of(agg, Config::default());
    profile.stats.dropped = 3;
    profile.stats.samples = 1000;
    profile.stats.handler_ns = Some(2_000.0);
    profile.writer_cpu_ns = 50_000_000;
    let o = overhead(&profile, None);
    assert_eq!(o.dropped_samples, 7);
    assert!((o.sampler_share_of_thread - 0.0002).abs() < 1e-7);
    assert!((o.writer_core_share - 0.005).abs() < 1e-6);
}

#[test]
fn crates_come_from_the_first_path_segment() {
    for (name, krate) in [
        (
            "horizon_world::level::tick::random_tick_at",
            "horizon_world",
        ),
        (
            "<horizon_world::X as core::ops::Drop>::drop",
            "horizon_world",
        ),
        ("core::ptr::drop_in_place<alloc::vec::Vec<u8>>", "core"),
        ("clone3", ""),
        ("[horizon-server 0x4f2a]", "horizon-server"),
        ("[unmapped 0x7ffd]", ""),
    ] {
        assert_eq!(crate_of(name), krate, "{name}");
    }
}
