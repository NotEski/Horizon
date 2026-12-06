//! One [`LegacyRandom`] stream shared by several threads that each run their part of a list in list
//! order (the server's parallel mob tick, `game/mob_islands.rs`): every draw comes out exactly as if
//! the whole list had run on one thread.
//!
//! Each thread (a lane) runs a subset of the list's items, in ascending item order, and says which
//! item it is on ([`LegacyRandom::begin_item`]). The first draw or reseed waits until every other
//! lane has passed that item, then takes the stream's state; the item's end gives it back
//! ([`LegacyRandom::end_item`]). So the items before it have made all their draws and the items after
//! it none. The lane on the smallest item never waits, so the lanes can't deadlock, as long as every
//! lane has its own thread. An item that never draws or reseeds never waits.
use super::LegacyRandom;
use std::sync::{
    Arc, Condvar, Mutex, PoisonError,
    atomic::{AtomicUsize, Ordering},
};

/// The shared stream and where each lane is.
#[derive(Debug)]
pub struct OrderedDraws {
    /// The stream's state between holders: the generator state and the gaussian cache.
    state: Mutex<(u64, Option<f64>)>,
    /// The item each lane is on; `usize::MAX` once it has finished.
    lanes: Box<[AtomicUsize]>,
    /// Lanes asleep in `wait_until`.
    sleepers: AtomicUsize,
    parked: Mutex<()>,
    wake_up: Condvar,
}

/// Spins a wait makes before it yields its core.
const SPINS: u32 = 200;
/// How long a wait yields its core before it sleeps.
const YIELD_FOR: std::time::Duration = std::time::Duration::from_micros(20);

/// A lane's hold on the shared stream, inside its [`LegacyRandom`].
#[derive(Debug)]
pub(super) struct Gate {
    draws: Arc<OrderedDraws>,
    lane: usize,
    item: usize,
    held: bool,
}

impl OrderedDraws {
    /// `random`'s stream shared by `lanes` lanes, none of them started.
    pub fn new(random: &LegacyRandom, lanes: usize) -> Arc<Self> {
        Arc::new(Self {
            state: Mutex::new((random.state, random.gaussian)),
            lanes: (0..lanes).map(|_| AtomicUsize::new(0)).collect(),
            sleepers: AtomicUsize::new(0),
            parked: Mutex::new(()),
            wake_up: Condvar::new(),
        })
    }
    /// The random lane `lane` draws from: its draws wait for their turn.
    pub fn lane(self: &Arc<Self>, lane: usize) -> LegacyRandom {
        let mut random = LegacyRandom::from_state(0);
        random.gate = Some(Box::new(Gate {
            draws: Arc::clone(self),
            lane,
            item: 0,
            held: false,
        }));
        random
    }
    /// The stream as the lanes left it, once they have all finished.
    pub fn finish(&self) -> LegacyRandom {
        let (state, gaussian) = *self.state.lock().unwrap_or_else(PoisonError::into_inner);
        let mut random = LegacyRandom::from_state(state);
        random.gaussian = gaussian;
        random
    }
    /// Wait until lane `lane` has finished item `item` (it is on a later one, or done).
    pub fn wait_past(&self, lane: usize, item: usize) {
        self.wait_until(|| self.lanes[lane].load(Ordering::Acquire) > item);
    }
    fn wait_for_turn(&self, lane: usize, item: usize) {
        self.wait_until(|| {
            self.lanes
                .iter()
                .enumerate()
                .all(|(k, at)| k == lane || at.load(Ordering::Acquire) > item)
        });
    }
    /// Returns once `ready` holds. A wait is mostly short, so it spins first. The lane waited on
    /// may be a thread the machine has not given a core (the helpers compete with the server's
    /// other threads), and a waiter that keeps its core then holds that lane up: after a moment
    /// the waiter sleeps until a lane moves on ([`Self::wake`]).
    fn wait_until(&self, ready: impl Fn() -> bool) {
        if ready() {
            return;
        }
        for _ in 0..SPINS {
            std::hint::spin_loop();
            if ready() {
                return;
            }
        }
        let until = std::time::Instant::now() + YIELD_FOR;
        while std::time::Instant::now() < until {
            std::thread::yield_now();
            if ready() {
                return;
            }
        }
        self.sleepers.fetch_add(1, Ordering::SeqCst);
        // The `ready` loads are Acquire: this fence pairs with the waker's SeqCst store and
        // `sleepers` load, so a weakly ordered CPU cannot see a stale lane and no sleeper.
        std::sync::atomic::fence(Ordering::SeqCst);
        let mut guard = self.parked.lock().unwrap_or_else(PoisonError::into_inner);
        while !ready() {
            // The timeout only guards against a wake that was missed; `wake` takes this lock.
            guard = self
                .wake_up
                .wait_timeout(guard, std::time::Duration::from_millis(1))
                .unwrap_or_else(PoisonError::into_inner)
                .0;
        }
        drop(guard);
        self.sleepers.fetch_sub(1, Ordering::SeqCst);
    }
    /// A lane has moved on (or finished): wakes the lanes that sleep. Cheap while none does.
    fn wake(&self) {
        if self.sleepers.load(Ordering::SeqCst) > 0 {
            drop(self.parked.lock().unwrap_or_else(PoisonError::into_inner));
            self.wake_up.notify_all();
        }
    }
}

impl Gate {
    /// The shared state for this item's first draw, after the items before it.
    pub(super) fn take(&mut self) -> (u64, Option<f64>) {
        self.draws.wait_for_turn(self.lane, self.item);
        self.held = true;
        *self
            .draws
            .state
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }
    pub(super) fn held(&self) -> bool {
        self.held
    }
}

impl LegacyRandom {
    /// A gated random's lane starts item `item` (ascending within the lane). Nothing for an
    /// ungated one.
    pub fn begin_item(&mut self, item: usize) {
        if let Some(gate) = self.gate.as_deref_mut() {
            gate.item = item;
            gate.draws.lanes[gate.lane].store(item, Ordering::SeqCst);
            gate.draws.wake();
        }
    }
    /// The item's draws are done: the shared stream goes on from where it left it.
    pub fn end_item(&mut self) {
        if let Some(gate) = self.gate.as_deref_mut()
            && gate.held
        {
            *gate
                .draws
                .state
                .lock()
                .unwrap_or_else(PoisonError::into_inner) = (self.state, self.gaussian);
            gate.held = false;
        }
    }
    /// The lane has run all its items: no other lane waits for it any more.
    pub fn finish_lane(&mut self) {
        self.end_item();
        if let Some(gate) = self.gate.as_deref_mut() {
            gate.draws.lanes[gate.lane].store(usize::MAX, Ordering::SeqCst);
            gate.draws.wake();
        }
    }
    /// A gated random's [`LaneDone`], for its lane's thread to hold while it runs; None for an
    /// ungated one.
    pub fn lane_done(&self) -> Option<LaneDone> {
        self.gate.as_deref().map(|gate| LaneDone {
            draws: Arc::clone(&gate.draws),
            lane: gate.lane,
        })
    }
}

/// Marks a lane finished when dropped, also while a panic unwinds its thread: the other lanes
/// then run to their end instead of waiting for a lane that stopped, and the panic reaches the
/// caller when it joins the threads.
#[must_use = "the lane is marked finished when this is dropped"]
pub struct LaneDone {
    draws: Arc<OrderedDraws>,
    lane: usize,
}

impl Drop for LaneDone {
    fn drop(&mut self) {
        self.draws.lanes[self.lane].store(usize::MAX, Ordering::SeqCst);
        self.draws.wake();
    }
}

#[cfg(test)]
mod tests {}
