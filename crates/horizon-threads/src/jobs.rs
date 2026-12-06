//! One pool of worker threads for the whole process, shared by every source of
//! background work: chunk generation, light and meshing (the client's and each
//! of the server thread's levels), chunk encoding, far terrain.
//!
//! Before it, each of those started its own threads, about one per core each:
//! a single player world ran four or five such pools at once, ~100 threads on a
//! 32-thread CPU, and they fought each other and the render and server threads
//! for cores. Here the threads are counted once, for the machine
//! ([`configure`]), and the work goes to them in the order it matters.
//!
//! A [`Source`] keeps its own queue (it can rank its jobs again when the player
//! moves, or drop the ones that left the view); a worker that is free asks every
//! source for the [`Rank`] of its next job and runs the most urgent one: the
//! [`Class`] first, then the source's key (a chunk's distance from the player).
//! Every free worker takes the next job as soon as it is free, so no core waits
//! while work is queued, whichever source queued it. Jobs are coarse (a chunk, a
//! section, a tile: a millisecond or more), so one lock for the choice costs
//! nothing next to them.
//!
//! A worker asks the sources for their next rank under the pool's read lock
//! of its sources and nothing else, so a source may call [`Pool::notify`]
//! anywhere, its queue's lock held or not; a notify never waits for a worker.
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, OnceLock, RwLock};
use std::time::{Duration, Instant};

/// How urgent a job is, before its source's key: every queued job of a lower
/// class runs before any of a higher one.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Class {
    /// Work something waits for now: saves, a tick's chunk encoding.
    Urgent,
    /// The chunks around the player: generation, light, meshing.
    Near,
    /// Far terrain and the meshing of levels the player only views: runs on
    /// what the near work leaves, and never on every worker at once, so near
    /// work that arrives finds a worker free.
    Far,
}

/// A job's place in the pool's order: lower runs first.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Rank {
    pub class: Class,
    /// The source's own order within the class (a column's distance).
    pub key: i64,
}

impl Rank {
    pub const fn new(class: Class, key: i64) -> Self {
        Self { class, key }
    }
}

/// Work queued for the pool.
pub trait Source: Send + Sync {
    /// The rank of the job [`Source::run`] would take next, or None while
    /// nothing is queued. Called under the pool's lock: cheap, no blocking.
    fn next(&self) -> Option<Rank>;
    /// Take the next job and run it on worker `worker` (0..[`Pool::threads`]).
    /// False if there was none after all.
    fn run(&self, worker: usize) -> bool;
    /// Worker `worker` has waited [`IDLE_RELEASE`] with no work: free what it
    /// keeps between jobs.
    fn idle(&self, _worker: usize) {}
    /// Every worker is idle: free what the workers share.
    fn all_idle(&self) {}
    /// What a heap-census build tags its jobs' allocations (`crate::heap_tag`).
    fn label(&self) -> &'static str {
        std::any::type_name::<Self>()
    }
}

/// How long a worker waits with no job before it frees its buffers.
pub const IDLE_RELEASE: Duration = Duration::from_secs(5);

/// Per-worker state for a source: worker `i` only ever touches slot `i`, so
/// the locks are never contended. The source owns it, so it goes with the source.
pub struct PerWorker<T> {
    slots: Box<[Mutex<Option<T>>]>,
}

impl<T> PerWorker<T> {
    pub fn new(workers: usize) -> Self {
        Self {
            slots: (0..workers.max(1)).map(|_| Mutex::new(None)).collect(),
        }
    }
    /// `f` with worker `worker`'s state, made by `init` the first time.
    pub fn with<R>(
        &self,
        worker: usize,
        init: impl FnOnce() -> T,
        f: impl FnOnce(&mut T) -> R,
    ) -> R {
        let mut slot = lock(&self.slots[worker % self.slots.len()]);
        f(slot.get_or_insert_with(init))
    }
    /// `f` with worker `worker`'s state if it has one.
    pub fn with_existing<R>(&self, worker: usize, f: impl FnOnce(&mut T) -> R) -> Option<R> {
        lock(&self.slots[worker % self.slots.len()]).as_mut().map(f)
    }
    /// Drop worker `worker`'s state.
    pub fn clear(&self, worker: usize) -> Option<T> {
        lock(&self.slots[worker % self.slots.len()]).take()
    }
}

/// One counter on a cache line of its own (as [`crate::alloc_count`]'s slots are):
/// these are written by every worker on every job, and two of them within one
/// 64-byte line make the cores that own the others re-read it for nothing
/// (false sharing). Padding is per field, never by position: rustc's field
/// order is not a contract.
#[repr(align(64))]
struct Padded<T>(T);

impl<T> Padded<T> {
    const fn new(value: T) -> Self {
        Self(value)
    }
}

impl<T> std::ops::Deref for Padded<T> {
    type Target = T;
    fn deref(&self) -> &T {
        &self.0
    }
}

struct Entry {
    id: u64,
    source: Arc<dyn Source>,
    /// Workers running one of its jobs.
    running: Padded<AtomicUsize>,
    /// Taken out of the pool: the worker that ends its last job tells
    /// [`Registration`]'s drop, which waits for it.
    retired: AtomicBool,
    /// When one of its jobs last ended (or it was registered).
    last_job: Mutex<Instant>,
    /// It was told it is idle ([`release_quiet_sources`]) since that job.
    quiet: Padded<AtomicBool>,
}

struct Inner {
    /// Read by every choice, written only to add or take out a source.
    sources: RwLock<Vec<Arc<Entry>>>,
    next_id: AtomicU64,
    /// Bumped by every [`Pool::notify`]: a worker that found nothing sleeps
    /// until it changes, so a job queued while it looked is not missed. A
    /// notify is two atomic operations while every worker is busy, and takes
    /// `sleep` (held by no source code) only to wake one: the thread queuing
    /// work (a frame, a tick) never waits behind a worker's choice.
    epoch: Padded<AtomicU64>,
    sleepers: Padded<AtomicUsize>,
    sleep: Mutex<()>,
    wake: Condvar,
    /// Signalled when a retired source's job ends.
    finished: Condvar,
    /// Workers running a [`Class::Far`] job.
    far: Padded<AtomicUsize>,
    /// Workers that freed their buffers and took no job since.
    released: Padded<AtomicUsize>,
    threads: Padded<AtomicUsize>,
    idle_release: Duration,
}

/// The pool: [`pool`] for the process's own, [`Pool::new`] for a test's.
pub struct Pool {
    inner: Arc<Inner>,
    threads: usize,
}

/// A source's place in the pool; dropping it takes the source out and waits
/// for the jobs of it that are running (so never drop it in one of its own jobs).
pub struct Registration {
    inner: Arc<Inner>,
    id: u64,
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    // A panic in a job is caught; the pool's own state is never left half
    // changed, so a poisoned lock is still consistent.
    m.lock().unwrap_or_else(|e| e.into_inner())
}

static CONFIGURED: AtomicUsize = AtomicUsize::new(0);
static POOL: OnceLock<Pool> = OnceLock::new();

/// The number of workers the machine gets by default: one thread per core
/// but one ([`crate::default_workers`]: per performance core on Apple silicon), which the
/// render and server threads share with them (they run ahead of the workers:
/// [`crate::favour_current`], [`crate::behind_server`]).
pub fn default_threads() -> usize {
    crate::default_workers()
}

/// Size the process's pool before its first use (later calls change
/// nothing): `threads` workers, or `HORIZON_JOB_THREADS` when it is set.
pub fn configure(threads: usize) {
    CONFIGURED.store(threads.max(1), Ordering::Relaxed);
}

/// The process's pool, started on first use.
pub fn pool() -> &'static Pool {
    POOL.get_or_init(|| {
        let threads = std::env::var("HORIZON_JOB_THREADS")
            .ok()
            .and_then(|v| v.trim().parse::<usize>().ok())
            .filter(|&n| n > 0)
            .unwrap_or_else(|| match CONFIGURED.load(Ordering::Relaxed) {
                0 => default_threads(),
                n => n,
            });
        // The name the crash reports know a worker by (vanilla's `Util` workers).
        Pool::new(threads, "horizon-worker")
    })
}

impl Pool {
    /// A pool of `threads` workers named `name-<i>`. Workers that the system
    /// refuses to start leave it smaller ([`Pool::threads`] counts those that started).
    pub fn new(threads: usize, name: &str) -> Self {
        Self::with_idle_release(threads, name, IDLE_RELEASE)
    }

    /// [`Pool::new`] whose workers free their buffers after `idle_release`.
    pub fn with_idle_release(threads: usize, name: &str, idle_release: Duration) -> Self {
        Self::with_spawner(threads, idle_release, |worker, i| {
            horizon_guest_stack::builder()
                .name(format!("{name}-{i}"))
                .spawn(move || {
                    crate::behind_server();
                    work(&worker, i);
                })
                .map(|_| ())
        })
    }

    fn with_spawner(
        threads: usize,
        idle_release: Duration,
        mut spawn: impl FnMut(Arc<Inner>, usize) -> std::io::Result<()>,
    ) -> Self {
        let inner = Arc::new(Inner {
            sources: RwLock::new(Vec::new()),
            next_id: AtomicU64::new(0),
            epoch: Padded::new(AtomicU64::new(0)),
            sleepers: Padded::new(AtomicUsize::new(0)),
            sleep: Mutex::new(()),
            wake: Condvar::new(),
            finished: Condvar::new(),
            far: Padded::new(AtomicUsize::new(0)),
            released: Padded::new(AtomicUsize::new(0)),
            threads: Padded::new(AtomicUsize::new(threads.max(1))),
            idle_release,
        });
        let mut started = 0;
        let mut last_error = None;
        for i in 0..threads.max(1) {
            match spawn(inner.clone(), i) {
                Ok(()) => started += 1,
                Err(error) => last_error = Some(error),
            }
        }
        assert!(
            started > 0,
            "GuestWorkerUnavailable: no job worker could start: {last_error:?}"
        );
        inner.threads.store(started, Ordering::Relaxed);
        Self {
            inner,
            threads: started,
        }
    }

    /// The workers: the size of a source's [`PerWorker`] and of the work it
    /// keeps queued.
    pub fn threads(&self) -> usize {
        self.threads
    }

    /// Add a source; its jobs run until the registration is dropped.
    pub fn register(&self, source: Arc<dyn Source>) -> Registration {
        let id = self.inner.next_id.fetch_add(1, Ordering::Relaxed);
        self.inner
            .sources
            .write()
            .unwrap_or_else(|e| e.into_inner())
            .push(Arc::new(Entry {
                id,
                source,
                running: Padded::new(AtomicUsize::new(0)),
                retired: AtomicBool::new(false),
                last_job: Mutex::new(Instant::now()),
                quiet: Padded::new(AtomicBool::new(false)),
            }));
        self.inner.notify(true);
        Registration {
            inner: self.inner.clone(),
            id,
        }
    }

    /// Wake a worker for a job just queued (after the queue's lock is released).
    pub fn notify(&self) {
        self.inner.notify(false);
    }

    /// Wake every worker: many jobs were queued at once.
    pub fn notify_all(&self) {
        self.inner.notify(true);
    }
}

impl Inner {
    fn notify(&self, all: bool) {
        self.epoch.fetch_add(1, Ordering::SeqCst);
        if self.sleepers.load(Ordering::SeqCst) > 0 {
            // A worker between counting itself asleep and waiting holds
            // `sleep`: taking it here means it is waiting when told.
            drop(lock(&self.sleep));
            if all {
                self.wake.notify_all();
            } else {
                self.wake.notify_one();
            }
        }
    }
}

impl Registration {
    /// Wake a worker for a job just queued: [`Pool::notify`].
    pub fn notify(&self) {
        self.inner.notify(false);
    }
    pub fn notify_all(&self) {
        self.inner.notify(true);
    }
}

impl Drop for Registration {
    fn drop(&mut self) {
        let entry = {
            let mut sources = self
                .inner
                .sources
                .write()
                .unwrap_or_else(|e| e.into_inner());
            let Some(at) = sources.iter().position(|e| e.id == self.id) else {
                return;
            };
            sources.swap_remove(at)
        };
        // No worker takes a job of it now (a worker counts itself running
        // while it holds the sources' read lock); wait for those that did.
        entry.retired.store(true, Ordering::SeqCst);
        let mut sleep = lock(&self.inner.sleep);
        while entry.running.load(Ordering::SeqCst) > 0 {
            sleep = self
                .inner
                .finished
                .wait(sleep)
                .unwrap_or_else(|e| e.into_inner());
        }
        drop(sleep);
        // The source's last reference may go here, outside every lock.
        drop(entry);
    }
}

/// The most urgent queued job's source, counted as running, if any may run now.
fn choose(inner: &Inner) -> Option<(Arc<Entry>, bool)> {
    let threads = inner.threads.load(Ordering::Relaxed);
    // Far work keeps one worker free for near work (when there are two or more).
    let far_cap = threads.saturating_sub(1).max(1);
    let sources = inner.sources.read().unwrap_or_else(|e| e.into_inner());
    let mut skip_far = false;
    loop {
        let far_open = !skip_far && inner.far.load(Ordering::SeqCst) < far_cap;
        let mut best: Option<(&Arc<Entry>, Rank)> = None;
        for entry in sources.iter() {
            let Some(rank) = entry.source.next() else {
                continue;
            };
            if rank.class == Class::Far && !far_open {
                continue;
            }
            if best.is_none_or(|(_, b)| rank < b) {
                best = Some((entry, rank));
            }
        }
        let (entry, rank) = best?;
        let far = rank.class == Class::Far;
        if far && !take_far_place(inner, far_cap) {
            // Another worker took the last far place meanwhile.
            skip_far = true;
            continue;
        }
        entry.running.fetch_add(1, Ordering::SeqCst);
        return Some((entry.clone(), far));
    }
}

/// Tell each source that has had no job for the idle delay, while others keep
/// the workers busy, that it is idle: its state in every worker
/// ([`Source::idle`]) and what its workers share ([`Source::all_idle`]). The
/// pool's own release needs every worker idle at once, which a client that
/// keeps meshing after its world loaded never is, while its server's
/// generator holds buffers and caches nothing reads until the player moves on.
fn release_quiet_sources(inner: &Inner) {
    let quiet: Vec<Arc<Entry>> = inner
        .sources
        .read()
        .unwrap_or_else(|e| e.into_inner())
        .iter()
        .filter(|e| {
            !e.quiet.load(Ordering::SeqCst)
                && e.running.load(Ordering::SeqCst) == 0
                && lock(&e.last_job).elapsed() >= inner.idle_release
                && e.source.next().is_none()
        })
        .cloned()
        .collect();
    let mut freed = false;
    for entry in quiet {
        if entry.quiet.swap(true, Ordering::SeqCst) {
            continue;
        }
        for worker in 0..inner.threads.load(Ordering::Relaxed) {
            let _ = catch_unwind(AssertUnwindSafe(|| entry.source.idle(worker)));
        }
        let _ = catch_unwind(AssertUnwindSafe(|| entry.source.all_idle()));
        freed = true;
    }
    if freed {
        crate::release_free_memory();
    }
}

/// One more far job running, if fewer than `cap` are.
fn take_far_place(inner: &Inner, cap: usize) -> bool {
    let mut n = inner.far.load(Ordering::SeqCst);
    while n < cap {
        match inner
            .far
            .compare_exchange_weak(n, n + 1, Ordering::SeqCst, Ordering::SeqCst)
        {
            Ok(_) => return true,
            Err(now) => n = now,
        }
    }
    false
}

fn work(inner: &Inner, worker: usize) {
    let mut released = false;
    // When this worker last ran a job. A wake that finds no job for it (another
    // worker took it, or a source woke the pool for nothing) doesn't restart its
    // wait: with jobs queued every few seconds on some worker, a pool of idle
    // workers would otherwise never free anything.
    let mut idle_since = Instant::now();
    let mut release_seen = crate::release_seen();
    loop {
        let epoch = inner.epoch.load(Ordering::SeqCst);
        if let Some((entry, far)) = choose(inner) {
            crate::server_core::leave_reserved();
            if released {
                inner.released.fetch_sub(1, Ordering::Relaxed);
                released = false;
            }
            // A panicking job loses its own work, not the worker: the panic
            // hook has already reported it.
            let _ = catch_unwind(AssertUnwindSafe(|| {
                let _tag =
                    crate::HEAP_CENSUS.then(|| crate::heap_census::tag(entry.source.label()));
                entry.source.run(worker)
            }));
            if far {
                inner.far.fetch_sub(1, Ordering::SeqCst);
            }
            *lock(&entry.last_job) = Instant::now();
            entry.quiet.store(false, Ordering::SeqCst);
            entry.running.fetch_sub(1, Ordering::SeqCst);
            if entry.retired.load(Ordering::SeqCst) {
                drop(lock(&inner.sleep));
                inner.finished.notify_all();
            }
            idle_since = Instant::now();
            release_quiet_sources(inner);
            // Asked to give memory back while jobs keep this worker busy (no
            // gap for the timed checks below): do it between two jobs.
            if crate::release_asked(&mut release_seen) {
                crate::release_free_memory();
            }
            continue;
        }
        let sleep = lock(&inner.sleep);
        inner.sleepers.fetch_add(1, Ordering::SeqCst);
        let still = |_: &mut ()| inner.epoch.load(Ordering::SeqCst) == epoch;
        let timed_out = if released {
            // Already released: wake only for a job, or to give back what
            // other threads freed into this worker's heap since
            // (`release_everywhere`).
            let (sleep, wait) = inner
                .wake
                .wait_timeout_while(sleep, crate::RELEASE_POLL, still)
                .unwrap_or_else(|e| e.into_inner());
            drop(sleep);
            if wait.timed_out() && crate::release_asked(&mut release_seen) {
                inner.sleepers.fetch_sub(1, Ordering::SeqCst);
                crate::release_free_memory();
                continue;
            }
            false
        } else {
            let left = inner.idle_release.saturating_sub(idle_since.elapsed());
            let (sleep, wait) = inner
                .wake
                .wait_timeout_while(sleep, left, still)
                .unwrap_or_else(|e| e.into_inner());
            drop(sleep);
            wait.timed_out()
        };
        inner.sleepers.fetch_sub(1, Ordering::SeqCst);
        if !timed_out {
            continue;
        }
        // Nothing to do for a while (a server nobody is on, a player standing
        // still): free this worker's buffers until the next job needs them.
        released = true;
        let last = inner.released.fetch_add(1, Ordering::Relaxed) + 1
            == inner.threads.load(Ordering::Relaxed);
        let sources: Vec<_> = inner
            .sources
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .iter()
            .map(|e| e.source.clone())
            .collect();
        for source in &sources {
            let _ = catch_unwind(AssertUnwindSafe(|| source.idle(worker)));
        }
        if last {
            for source in &sources {
                let _ = catch_unwind(AssertUnwindSafe(|| source.all_idle()));
            }
        }
        // The allocator keeps freed pages until memory runs short: hand back
        // what this worker just freed (its own heap), and the shared arenas'
        // once every worker has.
        crate::release_asked(&mut release_seen);
        crate::release_free_memory();
    }
}

#[cfg(test)]
mod tests {}
