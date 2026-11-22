use super::{SpecError, validate_fps};
use smallvec::SmallVec;
use std::fmt;
use std::time::Duration;

const NS_PER_SECOND: u128 = 1_000_000_000;
const SPEED_SCALE: u128 = 1_000_000;

#[derive(Debug)]
pub struct FrameStep {
    pub index: u64,
    pub real: Duration,
    pub sim: Duration,
    pub ticks: u32,
    pub partial: f32,
    /// Elapsed real nanoseconds from the frame's start, rounded up to the first
    /// nanosecond at which each simulation tick is due.
    pub tick_offsets_ns: SmallVec<[i64; 4]>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ClockError {
    ZeroTickDuration,
    TooManyTicks,
    FrameIndexOverflow,
}

impl fmt::Display for ClockError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::ZeroTickDuration => "export tick duration must be positive",
            Self::TooManyTicks => "too many simulation ticks in an export frame",
            Self::FrameIndexOverflow => "export frame index overflow",
        })
    }
}

impl std::error::Error for ClockError {}

pub struct ExportClock {
    numerator: u128,
    ns_times_denominator: u128,
    index: u64,
    // The phase and fractional duration use millionths of a nanosecond so a speed
    // change can use exactly the time left by the last frame.
    acc: u128,
    sim_fraction: u128,
}

impl ExportClock {
    pub fn new(fps: (u32, u32)) -> Result<Self, SpecError> {
        validate_fps(fps)?;
        Ok(Self {
            numerator: u128::from(fps.0),
            ns_times_denominator: u128::from(fps.1) * NS_PER_SECOND,
            index: 0,
            acc: 0,
            sim_fraction: 0,
        })
    }

    /// Advance one frame. A shorter tick duration can make ticks due at offset zero.
    /// A speed of zero advances only real time and retains the simulation phase.
    pub fn step(&mut self, speed_micro: u32, tick_ns: u64) -> Result<FrameStep, ClockError> {
        if tick_ns == 0 {
            return Err(ClockError::ZeroTickDuration);
        }
        let index = self.index;
        let next = index.checked_add(1).ok_or(ClockError::FrameIndexOverflow)?;
        let timestamp = |frame| u128::from(frame) * self.ns_times_denominator / self.numerator;
        let real_ns = timestamp(next) - timestamp(index);
        let speed = u128::from(speed_micro);
        let sim = real_ns * speed;
        let tick = u128::from(tick_ns) * SPEED_SCALE;
        let elapsed = self.acc + sim;
        let ticks = u32::try_from(elapsed / tick).map_err(|_| ClockError::TooManyTicks)?;
        let mut tick_offsets_ns = SmallVec::new();
        tick_offsets_ns
            .try_reserve_exact(ticks as usize)
            .map_err(|_| ClockError::TooManyTicks)?;
        for n in 1..=ticks {
            let until_tick = (tick * u128::from(n)).saturating_sub(self.acc);
            let offset = if until_tick == 0 {
                0
            } else {
                until_tick.div_ceil(speed)
            };
            tick_offsets_ns.push(offset as i64);
        }

        self.index = next;
        self.acc = elapsed % tick;
        let sim_output = self.sim_fraction + sim;
        self.sim_fraction = sim_output % SPEED_SCALE;
        // Rounding a phase just below one to f32 can otherwise produce 1.0.
        let partial = (self.acc as f64 / tick as f64) as f32;
        Ok(FrameStep {
            index,
            real: Duration::from_nanos(real_ns as u64),
            sim: Duration::from_nanos((sim_output / SPEED_SCALE) as u64),
            ticks,
            partial: partial.min(1.0 - f32::EPSILON / 2.0),
            tick_offsets_ns,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rational_frame_rates_and_speeds_do_not_drift() {
        for (num, den) in [(24, 1), (30, 1), (60, 1), (30_000, 1001)] {
            for speed in [500_000, 1_000_000, 2_000_000] {
                let mut clock = ExportClock::new((num, den)).unwrap();
                let mut real = Duration::ZERO;
                let mut sim = Duration::ZERO;
                let mut ticks = 0;
                for index in 0..num {
                    let step = clock.step(speed, 50_000_000).unwrap();
                    assert_eq!(step.index, u64::from(index));
                    assert!((0.0..1.0).contains(&step.partial));
                    assert_eq!(step.tick_offsets_ns.len(), step.ticks as usize);
                    assert!(step.tick_offsets_ns.is_sorted());
                    assert!(
                        step.tick_offsets_ns
                            .iter()
                            .all(|&ns| (0..=step.real.as_nanos() as i64).contains(&ns))
                    );
                    if (num, speed) == (60, 1_000_000) {
                        if index % 3 == 2 {
                            assert_eq!(
                                step.tick_offsets_ns.as_slice(),
                                [step.real.as_nanos() as i64]
                            );
                            assert_eq!(step.partial, 0.0);
                        } else {
                            assert_eq!(step.ticks, 0);
                        }
                    }
                    real += step.real;
                    sim += step.sim;
                    ticks += step.ticks;
                }
                let expected_sim = Duration::from_micros(u64::from(den) * u64::from(speed));
                assert_eq!(real, Duration::from_secs(u64::from(den)));
                assert_eq!(sim, expected_sim);
                assert_eq!(ticks as u128, expected_sim.as_nanos() / 50_000_000);
            }
        }
    }

    #[test]
    fn speed_and_tick_duration_changes_keep_simulation_time() {
        let mut clock = ExportClock::new((3, 1)).unwrap();
        // 333333333 real ns at half speed leaves 166666666.5 sim ns.
        let first = clock.step(500_000, 200_000_000).unwrap();
        assert_eq!(first.sim.as_nanos(), 166_666_666);
        assert_eq!(first.ticks, 0);

        // The shorter tick is due even with playback paused.
        let paused = clock.step(0, 125_000_000).unwrap();
        assert_eq!(paused.sim, Duration::ZERO);
        assert_eq!(paused.tick_offsets_ns.as_slice(), [0]);

        // This 333333334-ns frame consumes the carried half nanosecond and
        // produces three ticks, including one at a fractional real nanosecond.
        let resumed = clock.step(1_500_000, 175_000_000).unwrap();
        assert_eq!(resumed.sim.as_nanos(), 500_000_001);
        assert_eq!(
            resumed.tick_offsets_ns.as_slice(),
            [88_888_889, 205_555_556, 322_222_223]
        );
        assert!((resumed.partial - 16_666_667.5 / 175_000_000.0).abs() < 1e-7);

        // Another half-speed frame produces a whole nanosecond from two
        // fractional parts, even though the speed changed between them.
        let next = clock.step(500_000, 175_000_000).unwrap();
        assert_eq!(next.sim.as_nanos(), 166_666_667);
    }
}
