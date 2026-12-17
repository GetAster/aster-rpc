//! The SDK's blocking pool: plain worker threads for the ABI calls that wait.
//!
//! Some ABI calls block the calling thread (CONTRACTS.md, section 2: a unary call, a bounded
//! wait for the next payload, a server destroy). They must not run on a consumer's async
//! thread, and not on `spawn_blocking` either: a parked call holds its thread for as long as
//! the peer takes, and the consumer's blocking pool must not run dry. They run here, on threads
//! this crate owns, under a budget that is modest, bounded and measured.
//!
//! # Design
//!
//! Four lanes, each with its own queue and its own workers, so work of one kind cannot starve
//! another:
//!
//! * [`Lane::Read`]: waits that may last as long as the peer stays quiet: a server's read of
//!   its next request, a peer-event poll. Admission is per runtime (`read_slots`, default 16),
//!   so one runtime's idle reads cannot take another's slots, and the lane has a process-wide
//!   ceiling (`max_wait`). A request over the per-runtime limit waits in a bounded queue. The
//!   client's response reads are not here: they wait on the runtime's event poll
//!   (`bridge::reactor`) and hold no thread.
//! * [`Lane::Call`]: calls that wait for a peer's answer for the length of one call (a unary
//!   call, a drain, a session close, a selection). The same admission shape with its own
//!   budget (`call_slots`, `max_calls`), so idle reads, however many, never delay a unary call or
//!   a drain of the same runtime.
//! * [`Lane::Io`]: calls that block only for the library's own work (a send, opening a call,
//!   starting a server). Their capacity is independent of the parked calls: a send on a call
//!   whose receive is parked still goes out.
//! * [`Lane::Reserve`]: cancel, close and drop. Always has threads of its own, so a close makes
//!   progress with every `Wait` and `Io` worker occupied. Never a thread per drop: drops queue
//!   here. Its queue is not bounded by a count (a dropped handle must be released), but each
//!   entry is one live handle, so it is bounded by what the process holds.
//!
//! Workers start lazily, one per queued job while below the lane's ceiling, and exit after
//! [`IDLE_EXIT`] without work, so a process that never blocks holds no thread. A full queue
//! refuses the request with an error that says so; a dropped future removes its queued request
//! (a running call cannot be taken back, so its `abandon` action runs on the reserve lane).
//!
//! # Close and drop
//!
//! A queued job holds no library resource until it runs, so removing it is always safe. A
//! running job finishes by itself: the library ends a call of a closed runtime with `CANCELLED`
//! ("runtime closed"), a destroyed server ends a parked receive with `CANCELLED` ("server
//! closed"), and a cancelled call ends at once. See `CONTRACTS.md`, "The SDK's blocking pool",
//! for the interleavings.

use std::collections::{HashMap, VecDeque};
use std::future::Future;
use std::pin::Pin;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, OnceLock};
use std::task::{Context, Poll};
use std::time::{Duration, Instant};

use tokio::sync::oneshot;

use crate::error::{sdk_failure, Error, Result};
use crate::rpc::StatusCode;

/// How long an idle worker waits for work before it exits.
pub(crate) const IDLE_EXIT: Duration = Duration::from_secs(10);

/// The kind of capacity a job needs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Lane {
    Read = 0,
    Call = 1,
    Io = 2,
    Reserve = 3,
}

const LANES: usize = 4;

impl Lane {
    /// The lanes with a per-runtime slot budget and a process-wide ceiling.
    fn gated(self) -> bool {
        matches!(self, Lane::Read | Lane::Call)
    }
}

/// The pool's budget.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PoolConfig {
    /// Idle reads one runtime may have parked at once: a server's wait for its next request, a
    /// peer-event poll (the bring-up default is 16).
    pub read_slots: usize,
    /// Idle reads parked at once in the whole process, across runtimes.
    pub max_wait: usize,
    /// Calls one runtime may have waiting for a peer's answer at once: unary calls, drains,
    /// session closes (default 16). Independent of `read_slots`.
    pub call_slots: usize,
    /// Calls waiting at once in the whole process, across runtimes.
    pub max_calls: usize,
    /// Requests one runtime may have waiting for a slot, per lane; a full queue refuses the
    /// request.
    pub queue_per_runtime: usize,
    /// Threads for short blocking calls (sends, opens, starts).
    pub io_workers: usize,
    /// Requests that may wait for an `Io` worker.
    pub io_queue: usize,
    /// Threads for cancel, close and drop (started on demand, idle ones exit). Close and
    /// destroy block, so the bound is generous: many runtimes closing at once do not queue behind
    /// four. Each live runtime and server keeps one thread of this lane for its own release,
    /// and the lane grows past this bound when they outnumber it.
    pub reserve_workers: usize,
}

impl Default for PoolConfig {
    fn default() -> Self {
        PoolConfig {
            read_slots: 16,
            max_wait: 64,
            call_slots: 16,
            max_calls: 64,
            queue_per_runtime: 256,
            io_workers: 8,
            io_queue: 1024,
            reserve_workers: 32,
        }
    }
}

impl PoolConfig {
    /// The defaults, overridden by `ASTER_SDK_BLOCKING_READ_SLOTS` (idle reads per runtime) and
    /// `ASTER_SDK_BLOCKING_CALL_SLOTS` (calls per runtime).
    fn from_env() -> Self {
        let mut config = Self::default();
        let number = |name: &str| {
            std::env::var(name)
                .ok()
                .and_then(|v| v.trim().parse::<usize>().ok())
                .filter(|n| *n > 0)
        };
        if let Some(n) = number("ASTER_SDK_BLOCKING_READ_SLOTS") {
            config.read_slots = n;
            config.max_wait = config.max_wait.max(n);
        }
        if let Some(n) = number("ASTER_SDK_BLOCKING_CALL_SLOTS") {
            config.call_slots = n;
            config.max_calls = config.max_calls.max(n);
        }
        config
    }

    /// `Err` naming the first field that is 0, and what it would stop.
    fn validate(&self) -> Result<()> {
        let d = Self::default();
        let (read, call, io, reserve) = (
            "a server's wait for its next request or a peer-event poll",
            "a unary call, a drain or a session close",
            "a send, opening a call or starting a server",
            "a cancel, a close or a drop",
        );
        let fields = [
            ("read_slots", self.read_slots, d.read_slots, read),
            ("max_wait", self.max_wait, d.max_wait, read),
            ("call_slots", self.call_slots, d.call_slots, call),
            ("max_calls", self.max_calls, d.max_calls, call),
            (
                "queue_per_runtime",
                self.queue_per_runtime,
                d.queue_per_runtime,
                "a read or a call over its runtime's slots",
            ),
            ("io_workers", self.io_workers, d.io_workers, io),
            ("io_queue", self.io_queue, d.io_queue, io),
            (
                "reserve_workers",
                self.reserve_workers,
                d.reserve_workers,
                reserve,
            ),
        ];
        match fields.iter().find(|field| field.1 == 0) {
            Some((name, _, default, stops)) => Err(Error::InvalidArgument(format!(
                "PoolConfig::{name} is 0; it must be at least 1 (the default is {default}), \
                 or {stops} could never run"
            ))),
            None => Ok(()),
        }
    }

    /// The per-runtime slots and the process-wide ceiling of a gated lane.
    fn budget(&self, lane: Lane) -> (usize, usize) {
        match lane {
            Lane::Read => (self.read_slots, self.max_wait),
            Lane::Call => (self.call_slots, self.max_calls),
            _ => (usize::MAX, usize::MAX),
        }
    }
}

type Task = Box<dyn FnOnce() + Send + 'static>;

struct Job {
    id: u64,
    runtime: u64,
    task: Task,
    queued_at: Instant,
}

#[derive(Default)]
struct LaneState {
    queue: VecDeque<Job>,
    workers: usize,
    idle: usize,
    /// Gated lanes: jobs running now, in total and per runtime.
    running: usize,
    running_by_runtime: HashMap<u64, usize>,
    /// Gated lanes: jobs queued, per runtime.
    queued_by_runtime: HashMap<u64, usize>,
    /// Gated lanes: the most jobs that ran at once, for the measurement the release default is
    /// set from.
    peak_running: usize,
}

#[derive(Default)]
struct State {
    lanes: [LaneState; LANES],
    /// Highest values seen, for the measurement the release default is set from.
    peak_queue: usize,
    /// The longest a job of a gated lane waited between its submission and its start.
    max_queue_delay: Duration,
    /// Live owners of something whose release must run (a runtime, a server): the reserve lane
    /// keeps at least this many threads, so a release never has to start one.
    reserved: usize,
}

struct Shared {
    config: Mutex<PoolConfig>,
    state: Mutex<State>,
    wake: [Condvar; LANES],
    next: AtomicU64,
}

/// The process-wide pool.
pub(crate) struct Pool {
    shared: Arc<Shared>,
}

static POOL: OnceLock<Pool> = OnceLock::new();

/// The process-wide pool, created on first use.
pub(crate) fn pool() -> &'static Pool {
    POOL.get_or_init(|| Pool::with_config(PoolConfig::from_env()))
}

/// One fewer queued request of `runtime`; the entry goes at zero, so the map (read under the
/// global lock by every submit) holds only runtimes that have something queued.
fn dec_queued(map: &mut HashMap<u64, usize>, runtime: u64) {
    if let Some(n) = map.get_mut(&runtime) {
        *n = n.saturating_sub(1);
        if *n == 0 {
            map.remove(&runtime);
        }
    }
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    // A panic inside a job never holds the lock (jobs run outside it), so poisoning is not
    // expected; if it happens the state is still consistent counters, so keep going.
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// Set the pool's budget. Takes effect for work admitted afterwards; running work is not
/// interrupted. Call it before the first runtime starts for a predictable result.
///
/// Every field must be at least 1: a lane with no worker, slot or queue place could never run
/// the calls that need it. A budget with a zero is refused with [`Error::InvalidArgument`]
/// naming the field, and the budget in force is kept.
pub fn configure_blocking_pool(config: PoolConfig) -> Result<()> {
    config.validate()?;
    *lock(&pool().shared.config) = config;
    for cv in &pool().shared.wake {
        cv.notify_all();
    }
    Ok(())
}

/// What the pool has seen: peaks of parked calls and of the queue, for sizing the release
/// default from a real workload.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct PoolStats {
    /// Most idle reads parked at once, in the process.
    pub peak_reads: usize,
    /// Most calls waiting for a peer at once, in the process.
    pub peak_calls: usize,
    /// Most requests queued at once in one lane.
    pub peak_queue: usize,
    /// The longest a read or a call waited in the queue before it started.
    pub max_queue_delay: Duration,
    /// Requests queued now, in every lane.
    pub queued: usize,
    /// Idle reads parked now.
    pub running_reads: usize,
    /// Calls waiting for a peer now.
    pub running_calls: usize,
    /// Worker threads now, per lane.
    pub read_workers: usize,
    pub call_workers: usize,
    pub io_workers: usize,
    pub reserve_workers: usize,
}

/// The pool's counters now.
pub fn blocking_pool_stats() -> PoolStats {
    let state = lock(&pool().shared.state);
    PoolStats {
        peak_reads: state.lanes[Lane::Read as usize].peak_running,
        peak_calls: state.lanes[Lane::Call as usize].peak_running,
        peak_queue: state.peak_queue,
        max_queue_delay: state.max_queue_delay,
        queued: state.lanes.iter().map(|l| l.queue.len()).sum(),
        running_reads: state.lanes[Lane::Read as usize].running,
        running_calls: state.lanes[Lane::Call as usize].running,
        read_workers: state.lanes[Lane::Read as usize].workers,
        call_workers: state.lanes[Lane::Call as usize].workers,
        io_workers: state.lanes[Lane::Io as usize].workers,
        reserve_workers: state.lanes[Lane::Reserve as usize].workers,
    }
}

/// The Read-lane jobs of one runtime now: `(parked, queued)`. For tests that need to see what a
/// single runtime holds, which [`blocking_pool_stats`] cannot say while other runtimes of the
/// process (other tests) use the pool too.
pub(crate) fn runtime_read_counts(runtime: u64) -> (usize, usize) {
    let lane = &lock(&pool().shared.state).lanes[Lane::Read as usize];
    (
        lane.running_by_runtime.get(&runtime).copied().unwrap_or(0),
        lane.queued_by_runtime.get(&runtime).copied().unwrap_or(0),
    )
}

impl Shared {
    fn config(&self) -> PoolConfig {
        *lock(&self.config)
    }

    /// The next job of `lane` that may run now, taken off its queue.
    fn take(&self, state: &mut State, lane: Lane, config: &PoolConfig) -> Option<Job> {
        let ls = &mut state.lanes[lane as usize];
        let position = if lane.gated() {
            let (slots, ceiling) = config.budget(lane);
            if ls.running >= ceiling {
                return None;
            }
            let running = &ls.running_by_runtime;
            ls.queue
                .iter()
                .position(|j| running.get(&j.runtime).copied().unwrap_or(0) < slots)?
        } else {
            if ls.queue.is_empty() {
                return None;
            }
            0
        };
        let job = ls.queue.remove(position)?;
        if lane.gated() {
            ls.running += 1;
            ls.peak_running = ls.peak_running.max(ls.running);
            *ls.running_by_runtime.entry(job.runtime).or_default() += 1;
            dec_queued(&mut ls.queued_by_runtime, job.runtime);
            let delay = job.queued_at.elapsed();
            state.max_queue_delay = state.max_queue_delay.max(delay);
        }
        Some(job)
    }

    fn finish(&self, lane: Lane, runtime: u64) {
        let mut state = lock(&self.state);
        if lane.gated() {
            let ls = &mut state.lanes[lane as usize];
            ls.running = ls.running.saturating_sub(1);
            if let Some(n) = ls.running_by_runtime.get_mut(&runtime) {
                *n = n.saturating_sub(1);
                if *n == 0 {
                    ls.running_by_runtime.remove(&runtime);
                }
            }
        }
        drop(state);
        // A freed slot may let a queued job of another runtime run.
        self.wake[lane as usize].notify_all();
    }
}

#[cfg(test)]
thread_local! {
    /// Test hook: the operating system refuses to start a worker for this thread's submissions
    /// (thread-local, so tests in one process do not see each other's refusals).
    static FAIL_SPAWN: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Start a worker thread for `lane`; `false` when the operating system refused one.
fn spawn_worker(shared: &Arc<Shared>, lane: Lane) -> bool {
    #[cfg(test)]
    if FAIL_SPAWN.with(|f| f.get()) {
        return false;
    }
    let shared = shared.clone();
    let name = match lane {
        Lane::Read => "aster-blocking-read",
        Lane::Call => "aster-blocking-call",
        Lane::Io => "aster-blocking-io",
        Lane::Reserve => "aster-blocking-reserve",
    };
    std::thread::Builder::new()
        .name(name.into())
        .spawn(move || worker(shared, lane))
        .is_ok()
}

fn worker(shared: Arc<Shared>, lane: Lane) {
    loop {
        let job = {
            let mut state = lock(&shared.state);
            loop {
                let config = shared.config();
                if let Some(job) = shared.take(&mut state, lane, &config) {
                    break Some(job);
                }
                state.lanes[lane as usize].idle += 1;
                let (guard, timeout) = shared.wake[lane as usize]
                    .wait_timeout(state, IDLE_EXIT)
                    .unwrap_or_else(|e| e.into_inner());
                state = guard;
                state.lanes[lane as usize].idle -= 1;
                // The reserve lane's threads that live owners rely on never exit.
                let kept = if lane == Lane::Reserve {
                    state.reserved
                } else {
                    0
                };
                if timeout.timed_out()
                    && state.lanes[lane as usize].queue.is_empty()
                    && state.lanes[lane as usize].workers > kept
                {
                    state.lanes[lane as usize].workers -= 1;
                    break None;
                }
            }
        };
        let Some(Job { runtime, task, .. }) = job else {
            return;
        };
        // A job's own closure catches its panic (see `Run`); a reserve task (a release) is
        // caught here, so a panic never takes the worker down with its counters unbalanced.
        let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(task));
        shared.finish(lane, runtime);
    }
}

/// What a submitted closure needs from the pool.
pub(crate) struct Spec {
    pub(crate) lane: Lane,
    /// The library runtime the work belongs to (0 for none), for per-runtime admission.
    pub(crate) runtime: u64,
    /// Run on the reserve lane if the future is dropped after the work started (for example to
    /// cancel the call it is blocked in).
    pub(crate) abandon: Option<Task>,
    /// The call's absolute budget, when it has one (see [`Deadline`]).
    pub(crate) deadline: Option<Deadline>,
    /// Runs on the worker after it took the job and before the deadline recheck (tests only:
    /// the interval in which a deadline can pass between dequeue and the call).
    #[cfg(test)]
    pub(crate) before_recheck: Option<Task>,
}

/// A call's whole budget as one absolute instant, fixed when the call is made, so the time
/// spent queued for a slot is part of it (CONTRACTS.md, "Blocking pool").
#[derive(Clone, Copy, Debug)]
pub(crate) struct Deadline {
    /// When the budget ends.
    pub(crate) at: Instant,
    /// The budget as it was set, for the message (native: `deadline exceeded after {d:?}`).
    pub(crate) budget: Duration,
}

impl Deadline {
    /// A budget of `budget` starting now.
    pub(crate) fn within(budget: Duration) -> Deadline {
        let now = Instant::now();
        Deadline {
            at: now
                .checked_add(budget)
                .unwrap_or(now + Duration::from_secs(86_400 * 365)),
            budget,
        }
    }

    /// What is left at `now`; `None` when nothing is.
    fn remaining(&self, now: Instant) -> Option<Duration> {
        self.at.checked_duration_since(now).filter(|d| !d.is_zero())
    }

    /// The error of a budget that ended before the native call started: the status and message
    /// native gives a deadline that passes (`aster/src/rpc/client.rs:1640`).
    fn exceeded(&self) -> Error {
        Error::rpc(
            StatusCode::DeadlineExceeded,
            format!("deadline exceeded after {:?}", self.budget),
        )
    }
}

impl Spec {
    /// An idle read: a wait that lasts as long as the peer stays quiet.
    pub(crate) fn read(runtime: u64) -> Self {
        Spec {
            lane: Lane::Read,
            runtime,
            abandon: None,
            deadline: None,
            #[cfg(test)]
            before_recheck: None,
        }
    }
    /// A call that waits for a peer's answer for the length of one call.
    pub(crate) fn call(runtime: u64) -> Self {
        Spec {
            lane: Lane::Call,
            runtime,
            abandon: None,
            deadline: None,
            #[cfg(test)]
            before_recheck: None,
        }
    }
    pub(crate) fn io(runtime: u64) -> Self {
        Spec {
            lane: Lane::Io,
            runtime,
            abandon: None,
            deadline: None,
            #[cfg(test)]
            before_recheck: None,
        }
    }
    /// Bound the job by `deadline`: expiry while queued, or before the worker starts the call,
    /// completes it with `DEADLINE_EXCEEDED` and never runs it.
    pub(crate) fn with_deadline(mut self, deadline: Deadline) -> Self {
        self.deadline = Some(deadline);
        self
    }
    pub(crate) fn abandon_with(mut self, f: impl FnOnce() + Send + 'static) -> Self {
        self.abandon = Some(Box::new(f));
        self
    }
}

impl Pool {
    fn with_config(config: PoolConfig) -> Pool {
        Pool {
            shared: Arc::new(Shared {
                config: Mutex::new(config),
                state: Mutex::new(State::default()),
                wake: [
                    Condvar::new(),
                    Condvar::new(),
                    Condvar::new(),
                    Condvar::new(),
                ],
                next: AtomicU64::new(1),
            }),
        }
    }

    /// Admit a job. `Err` when the lane's queue is full, or no worker thread could be started.
    fn submit(&self, id: u64, spec: Spec, task: Task) -> Result<()> {
        let shared = &self.shared;
        let config = shared.config();
        let mut state = lock(&shared.state);
        let lane = spec.lane;
        let queued = state.lanes[lane as usize].queue.len();
        match lane {
            Lane::Read | Lane::Call => {
                let (slots, _) = config.budget(lane);
                let ls = &mut state.lanes[lane as usize];
                let by_runtime = ls
                    .queued_by_runtime
                    .get(&spec.runtime)
                    .copied()
                    .unwrap_or(0);
                if by_runtime >= config.queue_per_runtime {
                    return Err(sdk_failure(format!(
                        "the SDK's blocking pool is full for this runtime ({by_runtime} {} \
                         requests waiting for one of its {slots} slots); no request was started",
                        if lane == Lane::Read { "read" } else { "call" },
                    )));
                }
                *ls.queued_by_runtime.entry(spec.runtime).or_default() += 1;
            }
            Lane::Io if queued >= config.io_queue => {
                return Err(sdk_failure(format!(
                    "the SDK's blocking pool is full ({queued} requests waiting for an I/O \
                     worker); no request was started"
                )));
            }
            _ => {}
        }
        state.lanes[lane as usize].queue.push_back(Job {
            id,
            runtime: spec.runtime,
            task,
            queued_at: Instant::now(),
        });
        state.peak_queue = state.peak_queue.max(state.lanes[lane as usize].queue.len());
        // One worker per job that could run now and has no idle worker to take it, while the
        // lane is below its ceiling. A gated job over its runtime's slots is not counted: it
        // runs on the worker that frees a slot.
        let (demand, ceiling) = match lane {
            Lane::Read | Lane::Call => {
                let (slots, ceiling) = config.budget(lane);
                let ls = &state.lanes[lane as usize];
                let mut demand = 0usize;
                for (runtime, queued) in &ls.queued_by_runtime {
                    let running = ls.running_by_runtime.get(runtime).copied().unwrap_or(0);
                    demand += (*queued).min(slots.saturating_sub(running));
                }
                (demand.min(ceiling.saturating_sub(ls.running)), ceiling)
            }
            Lane::Io => (state.lanes[lane as usize].queue.len(), config.io_workers),
            Lane::Reserve => (
                state.lanes[lane as usize].queue.len(),
                config.reserve_workers.max(state.reserved),
            ),
        };
        let ls = &mut state.lanes[lane as usize];
        let need_worker = demand > ls.idle && ls.workers < ceiling;
        if need_worker {
            ls.workers += 1;
        }
        drop(state);
        if need_worker && !spawn_worker(shared, lane) {
            let mut state = lock(&shared.state);
            state.lanes[lane as usize].workers -= 1;
            // With no other worker the job would wait for ever: take it back and say so.
            if state.lanes[lane as usize].workers == 0 {
                drop(state);
                self.remove_queued(id, lane, spec.runtime);
                return Err(sdk_failure(
                    "the SDK's blocking pool could not start a worker thread",
                ));
            }
        }
        shared.wake[lane as usize].notify_one();
        Ok(())
    }

    /// Take a queued job back. `true` when it had not started and is gone.
    fn remove_queued(&self, id: u64, lane: Lane, runtime: u64) -> bool {
        let mut state = lock(&self.shared.state);
        let queue = &mut state.lanes[lane as usize].queue;
        let Some(position) = queue.iter().position(|j| j.id == id) else {
            return false;
        };
        queue.remove(position);
        if lane.gated() {
            dec_queued(&mut state.lanes[lane as usize].queued_by_runtime, runtime);
        }
        true
    }

    /// Establish the cleanup path of one live owner (a runtime, a server) before the owner
    /// exists: the reserve lane gets a thread for it now, and keeps it while the reservation
    /// lives, so the owner's release never depends on starting a thread when it is needed, and
    /// never runs on the thread that dropped the owner. Fails, starting nothing, when the
    /// operating system cannot give the thread.
    pub(crate) fn reserve_owner(&'static self) -> Result<Reservation> {
        let shared = &self.shared;
        let missing = {
            let mut state = lock(&shared.state);
            state.reserved += 1;
            let reserved = state.reserved;
            let ls = &mut state.lanes[Lane::Reserve as usize];
            let missing = reserved.saturating_sub(ls.workers);
            ls.workers += missing;
            missing
        };
        let mut started = 0;
        while started < missing && spawn_worker(shared, Lane::Reserve) {
            started += 1;
        }
        if started < missing {
            let mut state = lock(&shared.state);
            state.reserved -= 1;
            state.lanes[Lane::Reserve as usize].workers -= missing - started;
            return Err(sdk_failure(
                "the SDK's blocking pool could not start a worker thread for the cleanup path",
            ));
        }
        Ok(Reservation { pool: self })
    }

    /// Run `task` on the reserve lane, for cancel, close and drop: always on a pool thread,
    /// never on the caller's. With a [`Reservation`] held by the owner of what the task
    /// releases, a thread exists for it. Without one (a unit test) the lane starts a thread on
    /// demand; if the operating system refuses, the task is dropped unrun and the refusal is
    /// logged, because blocking the caller (an async thread, a `Drop`) is the worse failure.
    pub(crate) fn reserve(&self, task: impl FnOnce() + Send + 'static) -> bool {
        let id = self.shared.next.fetch_add(1, Ordering::Relaxed);
        let spec = Spec {
            lane: Lane::Reserve,
            runtime: 0,
            abandon: None,
            deadline: None,
            #[cfg(test)]
            before_recheck: None,
        };
        match self.submit(id, spec, Box::new(task)) {
            Ok(()) => true,
            Err(e) => {
                tracing::error!(error = %e, "the reserve lane has no thread; a release was dropped unrun");
                false
            }
        }
    }

    /// Run `f` on a worker of `spec`'s lane and await its result (the pool's own tests; the
    /// runtime goes through [`run_within`](Self::run_within)).
    #[cfg(test)]
    pub(crate) fn run<T, F>(&'static self, spec: Spec, f: F) -> Run<T>
    where
        T: Send + 'static,
        F: FnOnce() -> T + Send + 'static,
    {
        self.run_within(spec, move |_| f())
    }

    /// [`run`](Self::run) for a job that may carry a [`Deadline`] (`Spec::with_deadline`): `f`
    /// gets what is left of the budget when the worker starts it (`None` without a deadline),
    /// and is never run once the budget is spent.
    pub(crate) fn run_within<T, F>(&'static self, spec: Spec, f: F) -> Run<T>
    where
        T: Send + 'static,
        F: FnOnce(Option<Duration>) -> T + Send + 'static,
    {
        Run {
            pool: self,
            state: RunState::Init(Some((spec, Box::new(f)))),
        }
    }
}

/// The cleanup path of one live owner: the reserve lane keeps a thread for it (see
/// [`Pool::reserve_owner`]). Released when the owner is gone.
pub(crate) struct Reservation {
    pool: &'static Pool,
}

impl Drop for Reservation {
    fn drop(&mut self) {
        lock(&self.pool.shared.state).reserved -= 1;
    }
}

type Work<T> = Box<dyn FnOnce(Option<Duration>) -> T + Send + 'static>;

/// What a worker reports: the job's value, or that the budget ended before the call started.
enum Ended<T> {
    Value(T),
    Expired,
}

enum RunState<T> {
    Init(Option<(Spec, Work<T>)>),
    Waiting {
        rx: oneshot::Receiver<std::thread::Result<Ended<T>>>,
        guard: Guard,
        /// The budget's end while the job may still be queued; dropped once the job has left
        /// the queue (from then on the worker's recheck and the library's own deadline apply).
        expiry: Option<(Deadline, Option<Pin<Box<tokio::time::Sleep>>>)>,
    },
    Done,
}

/// The future of one pooled job. Submitting happens at the first poll, so a future that is
/// never polled costs nothing. Dropping it while the job is queued removes the job; dropping
/// it while the job runs runs the job's `abandon` action on the reserve lane.
#[must_use = "a pooled job does nothing until awaited"]
pub(crate) struct Run<T> {
    pool: &'static Pool,
    state: RunState<T>,
}

struct Guard {
    pool: &'static Pool,
    id: u64,
    lane: Lane,
    runtime: u64,
    abandon: Option<Task>,
    finished: bool,
}

impl Drop for Guard {
    fn drop(&mut self) {
        if self.finished {
            return;
        }
        if self.pool.remove_queued(self.id, self.lane, self.runtime) {
            return;
        }
        // Running: it cannot be taken back. Ask for it to end, on the reserve lane.
        if let Some(abandon) = self.abandon.take() {
            self.pool.reserve(abandon);
        }
    }
}

impl<T: Send + 'static> Future for Run<T> {
    type Output = Result<T>;

    fn poll(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
        let this = &mut *self;
        loop {
            match &mut this.state {
                RunState::Init(slot) => {
                    let (mut spec, work) = slot.take().expect("polled after completion");
                    let deadline = spec.deadline;
                    // A budget that is already spent starts nothing (and is not a full queue).
                    if let Some(d) = deadline.filter(|d| d.remaining(Instant::now()).is_none()) {
                        this.state = RunState::Done;
                        return Poll::Ready(Err(d.exceeded()));
                    }
                    let id = this.pool.shared.next.fetch_add(1, Ordering::Relaxed);
                    let (tx, rx) = oneshot::channel();
                    #[cfg(test)]
                    let before_recheck = spec.before_recheck.take();
                    let task: Task = Box::new(move || {
                        let outcome =
                            std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                                #[cfg(test)]
                                if let Some(hook) = before_recheck {
                                    hook();
                                }
                                // The recheck, on the worker, immediately before the call: only
                                // what is left of the budget goes on to the library.
                                match deadline {
                                    None => Ended::Value(work(None)),
                                    Some(d) => match d.remaining(Instant::now()) {
                                        None => Ended::Expired,
                                        Some(left) => Ended::Value(work(Some(left))),
                                    },
                                }
                            }));
                        let _ = tx.send(outcome);
                    });
                    let guard = Guard {
                        pool: this.pool,
                        id,
                        lane: spec.lane,
                        runtime: spec.runtime,
                        abandon: spec.abandon.take(),
                        finished: false,
                    };
                    if let Err(e) = this.pool.submit(id, spec, task) {
                        let mut guard = guard;
                        guard.finished = true;
                        this.state = RunState::Done;
                        return Poll::Ready(Err(e));
                    }
                    let expiry = deadline.map(|d| {
                        let left = d.remaining(Instant::now()).unwrap_or_default();
                        let at = tokio::time::Instant::now() + left;
                        (d, Some(Box::pin(tokio::time::sleep_until(at))))
                    });
                    this.state = RunState::Waiting { rx, guard, expiry };
                }
                RunState::Waiting { rx, guard, expiry } => {
                    // The job's own outcome first: a result that is ready wins over a timer
                    // that is also ready.
                    if let Poll::Ready(result) = Pin::new(&mut *rx).poll(cx) {
                        guard.finished = true;
                        let deadline = expiry.as_ref().map(|(d, _)| *d);
                        this.state = RunState::Done;
                        return Poll::Ready(match result {
                            Ok(Ok(Ended::Value(value))) => Ok(value),
                            Ok(Ok(Ended::Expired)) => Err(deadline
                                .expect("only a job with a deadline reports one expired")
                                .exceeded()),
                            Ok(Err(panic)) => Err(sdk_failure(format!(
                                "a blocking call panicked: {}",
                                panic_text(&panic)
                            ))),
                            // The job was dropped unrun (the pool never does that to a live
                            // future), so report it rather than hang.
                            Err(_) => Err(Error::Transport(anyhow::anyhow!(
                                "the blocking pool dropped the request"
                            ))),
                        });
                    }
                    let fired = match expiry {
                        Some((deadline, Some(sleep))) => {
                            sleep.as_mut().poll(cx).is_ready().then_some(*deadline)
                        }
                        _ => None,
                    };
                    if let Some(deadline) = fired {
                        if this.pool.remove_queued(guard.id, guard.lane, guard.runtime) {
                            // Still queued at its deadline: it leaves the queue (its capacity
                            // is back) and never runs.
                            guard.finished = true;
                            this.state = RunState::Done;
                            return Poll::Ready(Err(deadline.exceeded()));
                        }
                        // A worker took it: its recheck ends it unrun if the budget is spent,
                        // and the library enforces what remains if the call started. Stop
                        // the timer and wait for that outcome.
                        if let Some((_, timer)) = expiry {
                            *timer = None;
                        }
                    }
                    return Poll::Pending;
                }
                RunState::Done => panic!("polled after completion"),
            }
        }
    }
}

fn panic_text(panic: &Box<dyn std::any::Any + Send>) -> String {
    panic
        .downcast_ref::<&str>()
        .map(|s| s.to_string())
        .or_else(|| panic.downcast_ref::<String>().cloned())
        .unwrap_or_else(|| "(no message)".into())
}

/// Tests that reconfigure the process pool take this lock first.
#[cfg(test)]
pub(crate) static TEST_SERIAL: Mutex<()> = Mutex::new(());

#[cfg(test)]
mod tests {
    //! The pool on closures that block on channels: no library needed. They share the process
    //! pool, so they take a lock and set its budget themselves.

    use std::sync::atomic::AtomicBool;
    use std::sync::mpsc;

    use super::*;

    use super::TEST_SERIAL as SERIAL;

    fn rt() -> tokio::runtime::Runtime {
        tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_time()
            .build()
            .expect("runtime")
    }

    /// Runs `body` with a hang guard: a test that stops making progress fails and says so,
    /// instead of blocking the run.
    fn guarded(rt: &tokio::runtime::Runtime, body: impl Future<Output = ()>) {
        rt.block_on(async {
            if tokio::time::timeout(Duration::from_secs(30), body)
                .await
                .is_err()
            {
                panic!("hang guard: the test made no progress for 30 s");
            }
        });
    }

    fn budget(read_slots: usize, queue_per_runtime: usize) {
        configure_blocking_pool(PoolConfig {
            read_slots,
            max_wait: 8,
            queue_per_runtime,
            ..PoolConfig::default()
        })
        .unwrap();
    }

    #[test]
    fn a_budget_with_a_zero_is_refused_and_the_budget_in_force_is_kept() {
        let _serial = lock(&SERIAL);
        let kept = PoolConfig {
            io_workers: 3,
            ..PoolConfig::default()
        };
        configure_blocking_pool(kept).unwrap();
        type Zero = (&'static str, fn(&mut PoolConfig));
        let zeroes: [Zero; 8] = [
            ("read_slots", |c| c.read_slots = 0),
            ("max_wait", |c| c.max_wait = 0),
            ("call_slots", |c| c.call_slots = 0),
            ("max_calls", |c| c.max_calls = 0),
            ("queue_per_runtime", |c| c.queue_per_runtime = 0),
            ("io_workers", |c| c.io_workers = 0),
            ("io_queue", |c| c.io_queue = 0),
            ("reserve_workers", |c| c.reserve_workers = 0),
        ];
        for (name, zero) in zeroes {
            let mut config = PoolConfig::default();
            zero(&mut config);
            match configure_blocking_pool(config) {
                Err(Error::InvalidArgument(message)) => assert!(
                    message.starts_with(&format!("PoolConfig::{name} is 0; it must be at least 1")),
                    "{message}"
                ),
                other => panic!("{name} = 0 was not refused: {other:?}"),
            }
            assert_eq!(pool().shared.config(), kept, "{name}");
        }
        configure_blocking_pool(PoolConfig::default()).unwrap();
    }

    /// A job that says it started, then waits to be released.
    fn gated(spec: Spec, started: &mpsc::Sender<u32>, id: u32) -> (Run<u32>, mpsc::Sender<()>) {
        let (release_tx, release_rx) = mpsc::channel::<()>();
        let started = started.clone();
        let run = pool().run(spec, move || {
            started.send(id).unwrap();
            let _ = release_rx.recv();
            id
        });
        (run, release_tx)
    }

    #[test]
    fn a_runtime_cannot_take_another_runtimes_slots() {
        let _serial = lock(&SERIAL);
        budget(2, 16);
        let rt = rt();
        guarded(&rt, async {
            let (started, seen) = mpsc::channel();
            let mut gates = std::collections::HashMap::new();
            let mut tasks = Vec::new();
            for id in 1..=3u32 {
                let (run, release) = gated(Spec::read(9001), &started, id);
                gates.insert(id, release);
                tasks.push(tokio::spawn(run));
            }
            // Two of runtime 9001's three are running (which two depends on how the tasks were
            // scheduled), the third waits.
            let first = [seen.recv().unwrap(), seen.recv().unwrap()];
            assert_ne!(first[0], first[1]);
            // Another runtime still gets its own slots while 9001 is full and has a third queued.
            let (b1, rb) = gated(Spec::read(9002), &started, 10);
            let tb = tokio::spawn(b1);
            assert_eq!(
                seen.recv().unwrap(),
                10,
                "the other runtime was not blocked"
            );
            rb.send(()).unwrap();
            assert_eq!(tb.await.unwrap().unwrap(), 10);
            // The third starts when one of the first two frees a slot, not before.
            assert!(
                seen.try_recv().is_err(),
                "the third job started over the limit"
            );
            gates[&first[0]].send(()).unwrap();
            let third = seen.recv().unwrap();
            assert!(!first.contains(&third), "{first:?} then {third}");
            for gate in gates.values() {
                let _ = gate.send(());
            }
            for t in tasks {
                t.await.unwrap().unwrap();
            }
        });
        assert!(blocking_pool_stats().peak_reads >= 3);
    }

    #[test]
    fn io_and_reserved_work_runs_while_the_read_lane_is_full() {
        let _serial = lock(&SERIAL);
        budget(2, 16);
        let rt = rt();
        guarded(&rt, async {
            let (started, seen) = mpsc::channel();
            let (w1, r1) = gated(Spec::read(9011), &started, 1);
            let (w2, r2) = gated(Spec::read(9011), &started, 2);
            let (t1, t2) = (tokio::spawn(w1), tokio::spawn(w2));
            seen.recv().unwrap();
            seen.recv().unwrap();
            // The send and the cancel/close/drop lanes do not wait behind the parked calls.
            assert_eq!(pool().run(Spec::io(9011), || 7u32).await.unwrap(), 7);
            let (tx, rx) = tokio::sync::oneshot::channel();
            pool().reserve(move || {
                let _ = tx.send("closed");
            });
            assert_eq!(rx.await.unwrap(), "closed");
            r1.send(()).unwrap();
            r2.send(()).unwrap();
            t1.await.unwrap().unwrap();
            t2.await.unwrap().unwrap();
        });
    }

    /// Decision 20: a runtime whose read slots are all parked still starts a call at once, and
    /// the call lane's own slots bound the calls of that runtime without touching the reads.
    #[test]
    fn calls_have_their_own_slots_while_every_read_slot_is_parked() {
        let _serial = lock(&SERIAL);
        configure_blocking_pool(PoolConfig {
            read_slots: 2,
            max_wait: 8,
            call_slots: 1,
            max_calls: 8,
            ..PoolConfig::default()
        })
        .unwrap();
        let rt = rt();
        guarded(&rt, async {
            let (started, seen) = mpsc::channel();
            let (r1, rel1) = gated(Spec::read(9101), &started, 1);
            let (r2, rel2) = gated(Spec::read(9101), &started, 2);
            let (t1, t2) = (tokio::spawn(r1), tokio::spawn(r2));
            seen.recv().unwrap();
            seen.recv().unwrap();
            // A third read waits (the read slots are full); a call of the same runtime does not.
            let mut third = pool().run(Spec::read(9101), || ());
            assert!(futures_poll_once(&mut third).is_pending());
            let (c1, relc) = gated(Spec::call(9101), &started, 10);
            let tc = tokio::spawn(c1);
            assert_eq!(
                seen.recv().unwrap(),
                10,
                "the call ran with every read slot parked"
            );
            // One call slot: a second call of the runtime waits for it, a call of another
            // runtime does not.
            let mut second = pool().run(Spec::call(9101), || ());
            assert!(futures_poll_once(&mut second).is_pending());
            assert_eq!(pool().run(Spec::call(9102), || 5u32).await.unwrap(), 5);
            relc.send(()).unwrap();
            assert_eq!(tc.await.unwrap().unwrap(), 10);
            second.await.unwrap();
            drop(third);
            rel1.send(()).unwrap();
            rel2.send(()).unwrap();
            t1.await.unwrap().unwrap();
            t2.await.unwrap().unwrap();
        });
        let stats = blocking_pool_stats();
        assert!(stats.peak_reads >= 2 && stats.peak_calls >= 1, "{stats:?}");
    }

    #[test]
    fn the_per_runtime_queue_map_holds_only_runtimes_with_something_queued() {
        let _serial = lock(&SERIAL);
        budget(1, 16);
        let rt = rt();
        guarded(&rt, async {
            let (started, seen) = mpsc::channel();
            let (running, release) = gated(Spec::read(9081), &started, 1);
            let running = tokio::spawn(running);
            seen.recv().unwrap();
            let mut queued = pool().run(Spec::read(9081), || ());
            assert!(futures_poll_once(&mut queued).is_pending());
            assert_eq!(
                lock(&pool().shared.state).lanes[Lane::Read as usize]
                    .queued_by_runtime
                    .get(&9081),
                Some(&1)
            );
            // Taken back by the drop: the entry goes at zero.
            drop(queued);
            assert!(!lock(&pool().shared.state).lanes[Lane::Read as usize]
                .queued_by_runtime
                .contains_key(&9081));
            // Run to the end: the same.
            let ran = tokio::spawn(pool().run(Spec::read(9081), || ()));
            probe_pool(|| {
                lock(&pool().shared.state).lanes[Lane::Read as usize]
                    .queued_by_runtime
                    .contains_key(&9081)
            })
            .await;
            release.send(()).unwrap();
            running.await.unwrap().unwrap();
            ran.await.unwrap().unwrap();
            assert!(!lock(&pool().shared.state).lanes[Lane::Read as usize]
                .queued_by_runtime
                .contains_key(&9081));
        });
    }

    /// Yield until `look` is true (the state has no signal of its own).
    async fn probe_pool(look: impl Fn() -> bool) {
        while !look() {
            tokio::task::yield_now().await;
        }
    }

    #[test]
    fn a_full_queue_refuses_the_request_and_starts_nothing() {
        let _serial = lock(&SERIAL);
        budget(1, 1);
        let rt = rt();
        guarded(&rt, async {
            let (started, seen) = mpsc::channel();
            let (running, release) = gated(Spec::read(9021), &started, 1);
            let running = tokio::spawn(running);
            seen.recv().unwrap();
            let ran = Arc::new(AtomicBool::new(false));
            let marker = ran.clone();
            let mut queued = pool().run(Spec::read(9021), move || {
                marker.store(true, Ordering::SeqCst);
            });
            // Polled once, it is queued (the slot is taken, so it cannot run): the queue of one
            // is full.
            assert!(futures_poll_once(&mut queued).is_pending());
            let refused = pool()
                .run(Spec::read(9021), || ())
                .await
                .expect_err("a second request is refused");
            assert!(refused.to_string().contains("full"), "{refused}");
            release.send(()).unwrap();
            running.await.unwrap().unwrap();
            queued.await.unwrap();
            assert!(ran.load(Ordering::SeqCst));
        });
    }

    #[test]
    fn a_dropped_queued_future_never_runs_its_job() {
        let _serial = lock(&SERIAL);
        budget(1, 16);
        let rt = rt();
        guarded(&rt, async {
            let (started, seen) = mpsc::channel();
            let (running, release) = gated(Spec::read(9031), &started, 1);
            let running = tokio::spawn(running);
            seen.recv().unwrap();
            let ran = Arc::new(AtomicBool::new(false));
            let marker = ran.clone();
            let mut queued = pool().run(Spec::read(9031), move || {
                marker.store(true, Ordering::SeqCst);
            });
            // Poll it once so it is queued (it cannot finish: the slot is taken), then drop it.
            let polled = futures_poll_once(&mut queued);
            assert!(polled.is_pending());
            drop(queued);
            release.send(()).unwrap();
            running.await.unwrap().unwrap();
            // A job queued after it runs; the dropped one never did.
            pool().run(Spec::read(9031), || ()).await.unwrap();
            assert!(!ran.load(Ordering::SeqCst), "a dropped queued job ran");
        });
    }

    /// Poll a future once with a waker that does nothing.
    fn futures_poll_once<F: Future + Unpin>(f: &mut F) -> Poll<F::Output> {
        use std::task::{RawWaker, RawWakerVTable, Waker};
        fn noop(_: *const ()) {}
        fn clone(_: *const ()) -> RawWaker {
            RawWaker::new(std::ptr::null(), &VTABLE)
        }
        static VTABLE: RawWakerVTable = RawWakerVTable::new(clone, noop, noop, noop);
        // SAFETY: every function of the vtable ignores its (null) data pointer.
        let waker = unsafe { Waker::from_raw(RawWaker::new(std::ptr::null(), &VTABLE)) };
        Pin::new(f).poll(&mut Context::from_waker(&waker))
    }

    #[test]
    fn a_future_dropped_while_its_job_runs_cancels_it_on_the_reserve_lane() {
        let _serial = lock(&SERIAL);
        budget(2, 16);
        let rt = rt();
        guarded(&rt, async {
            let (started, seen) = mpsc::channel();
            let (abandoned_tx, abandoned_rx) = tokio::sync::oneshot::channel();
            let (release_tx, release_rx) = mpsc::channel::<()>();
            let spec = Spec::read(9041).abandon_with(move || {
                // What the unary call's abandon does: end the blocked call.
                let _ = abandoned_tx.send(());
                let _ = release_tx.send(());
            });
            let started_in_job = started.clone();
            let run = pool().run(spec, move || {
                started_in_job.send(1).unwrap();
                let _ = release_rx.recv();
            });
            let task = tokio::spawn(run);
            seen.recv().unwrap();
            task.abort();
            let _ = task.await;
            // The abandon ran although the Wait worker is parked: the reserve lane made progress.
            abandoned_rx.await.expect("the abandon action ran");
        });
    }

    #[test]
    fn a_panicking_job_is_an_error_and_the_pool_keeps_working() {
        let _serial = lock(&SERIAL);
        budget(2, 16);
        let rt = rt();
        guarded(&rt, async {
            let failed = pool()
                .run(Spec::io(9051), || -> u32 { panic!("boom") })
                .await
                .expect_err("a panic is an error");
            assert!(failed.to_string().contains("boom"), "{failed}");
            assert_eq!(pool().run(Spec::io(9051), || 5u32).await.unwrap(), 5);
            // A panicking release does not take its worker down either.
            pool().reserve(|| panic!("release failed"));
            let (tx, rx) = tokio::sync::oneshot::channel();
            pool().reserve(move || {
                let _ = tx.send(());
            });
            rx.await.unwrap();
        });
    }

    /// The cleanup path of an owner is established before the owner: the reserve lane has its
    /// thread when `reserve_owner` returns, and an operating system that refuses the thread
    /// fails the reservation, starting nothing and leaving the lane's books as they were.
    #[test]
    fn a_reservation_has_its_thread_and_a_refused_thread_fails_it_cleanly() {
        // A pool of its own: the process-wide pool's books also move with every runtime the
        // other tests of this binary start and close in parallel, so they cannot be compared
        // before and after.
        let pool: &'static Pool = Box::leak(Box::new(Pool::with_config(PoolConfig::default())));
        let books = |pool: &Pool| {
            let state = lock(&pool.shared.state);
            (state.reserved, state.lanes[Lane::Reserve as usize].workers)
        };
        assert_eq!(books(pool), (0, 0));
        FAIL_SPAWN.with(|f| f.set(true));
        let refused = pool.reserve_owner();
        FAIL_SPAWN.with(|f| f.set(false));
        assert!(refused.is_err(), "no thread could be started");
        drop(refused);
        assert_eq!(books(pool), (0, 0), "the books are unchanged");

        let held = pool.reserve_owner().expect("a thread is available");
        let (reserved, workers) = books(pool);
        assert_eq!(reserved, 1);
        assert!(
            workers >= reserved,
            "a worker per live owner exists when the reservation is granted"
        );
        drop(held);
        assert_eq!(books(pool).0, 0, "the reservation is returned");
    }

    /// With a reservation held, a release is queued to a pool thread even when the operating
    /// system will start no more: it never runs on the thread that asked (an async thread, a
    /// `Drop`), which was the old last resort.
    #[test]
    fn a_release_with_a_reservation_never_runs_on_the_calling_thread() {
        let _serial = lock(&SERIAL);
        budget(2, 16);
        let held = pool().reserve_owner().expect("a thread is available");
        FAIL_SPAWN.with(|f| f.set(true));
        let (tx, rx) = mpsc::channel();
        let caller = std::thread::current().id();
        assert!(pool().reserve(move || {
            tx.send(std::thread::current().id()).unwrap();
        }));
        let ran_on = rx
            .recv_timeout(Duration::from_secs(30))
            .expect("the release ran on a pool thread");
        FAIL_SPAWN.with(|f| f.set(false));
        assert_ne!(ran_on, caller);
        drop(held);
    }

    /// A queued request polled once with a waker that does nothing, whose slot then frees, and
    /// which is then awaited with a real waker: the pool wakes the waker of the latest poll (it
    /// parks the future on a oneshot, which replaces its waker on every poll). Covers both orders
    /// of the race: the slot freeing before the second poll, and after it.
    #[test]
    fn a_queued_future_wakes_the_waker_of_its_latest_poll() {
        let _serial = lock(&SERIAL);
        budget(1, 4);
        let rt = rt();
        guarded(&rt, async {
            for freed_before_second_poll in [true, false] {
                let (started, seen) = mpsc::channel();
                let (running, release) = gated(Spec::read(9061), &started, 1);
                let running = tokio::spawn(running);
                seen.recv().unwrap();
                let mut queued = pool().run(Spec::read(9061), || 7u32);
                assert!(futures_poll_once(&mut queued).is_pending());
                if freed_before_second_poll {
                    release.send(()).unwrap();
                    running.await.unwrap().unwrap();
                    // The job may already have run: its result waits in the channel.
                    assert_eq!(queued.await.unwrap(), 7);
                } else {
                    // Awaited first (a real waker, parked), freed afterwards.
                    let waiting = tokio::spawn(queued);
                    tokio::task::yield_now().await;
                    release.send(()).unwrap();
                    running.await.unwrap().unwrap();
                    assert_eq!(waiting.await.unwrap().unwrap(), 7);
                }
            }
        });
    }

    /// The same future polled by different tasks in turn (it moves between tasks).
    #[test]
    fn a_future_moved_between_tasks_is_woken_in_the_last_one() {
        let _serial = lock(&SERIAL);
        budget(1, 4);
        let rt = rt();
        guarded(&rt, async {
            let (started, seen) = mpsc::channel();
            let (running, release) = gated(Spec::read(9071), &started, 1);
            let running = tokio::spawn(running);
            seen.recv().unwrap();
            let mut queued = Box::pin(pool().run(Spec::read(9071), || 9u32));
            // First task polls it once, then hands it on.
            let queued = tokio::spawn(async move {
                assert!(futures_poll_once(&mut queued).is_pending());
                (queued,)
            })
            .await
            .unwrap()
            .0;
            let last = tokio::spawn(queued);
            tokio::task::yield_now().await;
            release.send(()).unwrap();
            running.await.unwrap().unwrap();
            assert_eq!(last.await.unwrap().unwrap(), 9);
        });
    }

    // The deadline covers the time queued for a call slot (N4). Native source of the status and
    // message: `aster/src/rpc/client.rs:1640` (`deadline_exceeded`).

    /// The call-lane requests of `runtime` that wait for a slot now.
    fn queued_calls(runtime: u64) -> usize {
        lock(&pool().shared.state).lanes[Lane::Call as usize]
            .queued_by_runtime
            .get(&runtime)
            .copied()
            .unwrap_or(0)
    }

    fn call_budget(queue_per_runtime: usize) {
        configure_blocking_pool(PoolConfig {
            call_slots: 1,
            max_calls: 8,
            queue_per_runtime,
            ..PoolConfig::default()
        })
        .unwrap();
    }

    fn assert_deadline_exceeded(error: &Error, budget: Duration) {
        assert_eq!(
            error.rpc_code(),
            Some(StatusCode::DeadlineExceeded),
            "{error}"
        );
        assert!(
            error
                .to_string()
                .contains(&format!("deadline exceeded after {budget:?}")),
            "{error}"
        );
    }

    #[test]
    fn a_queued_job_ends_at_its_deadline_leaves_the_queue_and_never_runs() {
        let _serial = lock(&SERIAL);
        // A queue of one: the queued job fills it, so a refusal afterwards would show a leak.
        call_budget(1);
        let rt = rt();
        guarded(&rt, async {
            let (started, seen) = mpsc::channel();
            let (running, release) = gated(Spec::call(9301), &started, 1);
            let running = tokio::spawn(running);
            seen.recv().unwrap();

            let ran = Arc::new(AtomicBool::new(false));
            let marker = ran.clone();
            let budget = Duration::from_millis(150);
            let began = Instant::now();
            let error = pool()
                .run_within(
                    Spec::call(9301).with_deadline(Deadline::within(budget)),
                    move |_| marker.store(true, Ordering::SeqCst),
                )
                .await
                .expect_err("the budget ends while the job is queued");
            let waited = began.elapsed();
            // At the deadline (not before, and not when a slot frees: the slot is still held).
            assert!(waited >= budget, "returned early: {waited:?}");
            assert!(waited < budget + Duration::from_secs(1), "{waited:?}");
            assert_deadline_exceeded(&error, budget);
            assert_eq!(queued_calls(9301), 0, "the expired job left the queue");

            // The slot frees afterwards: the expired job does not run, and the queue of one has
            // its capacity back (a refusal here would be a leaked waiter).
            release.send(()).unwrap();
            running.await.unwrap().unwrap();
            assert_eq!(pool().run(Spec::call(9301), || 3u32).await.unwrap(), 3);
            assert!(!ran.load(Ordering::SeqCst), "an expired job ran");
        });
    }

    #[test]
    fn a_budget_spent_before_the_worker_starts_the_call_runs_nothing() {
        let _serial = lock(&SERIAL);
        call_budget(4);
        let rt = rt();
        guarded(&rt, async {
            let ran = Arc::new(AtomicBool::new(false));
            let marker = ran.clone();
            let budget = Duration::from_millis(50);
            let deadline = Deadline::within(budget);
            let mut spec = Spec::call(9311).with_deadline(deadline);
            // The worker has taken the job; the budget passes before it rechecks.
            spec.before_recheck = Some(Box::new(move || {
                while Instant::now() < deadline.at {
                    std::thread::yield_now();
                }
            }));
            let error = pool()
                .run_within(spec, move |_| marker.store(true, Ordering::SeqCst))
                .await
                .expect_err("the worker's recheck ends it");
            assert_deadline_exceeded(&error, budget);
            assert!(!ran.load(Ordering::SeqCst), "the call ran past its budget");
            // The slot is free again.
            assert_eq!(pool().run(Spec::call(9311), || 1u32).await.unwrap(), 1);
        });
    }

    #[test]
    fn the_call_gets_only_what_is_left_of_the_budget_and_no_deadline_gets_none() {
        let _serial = lock(&SERIAL);
        call_budget(4);
        let rt = rt();
        guarded(&rt, async {
            let (started, seen) = mpsc::channel();
            let (running, release) = gated(Spec::call(9321), &started, 1);
            let running = tokio::spawn(running);
            seen.recv().unwrap();
            let budget = Duration::from_secs(30);
            let queued = tokio::spawn(pool().run_within(
                Spec::call(9321).with_deadline(Deadline::within(budget)),
                |left| left,
            ));
            let plain = tokio::spawn(pool().run_within(Spec::call(9321), |left| left));
            // Both are queued behind the occupied slot; the queue time is spent from the budget.
            while queued_calls(9321) < 2 {
                tokio::task::yield_now().await;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
            release.send(()).unwrap();
            running.await.unwrap().unwrap();
            let left = queued.await.unwrap().unwrap().expect("a remaining budget");
            assert!(left < budget - Duration::from_millis(100), "{left:?}");
            assert!(left > Duration::ZERO);
            assert_eq!(
                plain.await.unwrap().unwrap(),
                None,
                "no deadline, no budget"
            );
        });
    }

    #[test]
    fn a_full_queue_is_still_its_own_refusal_and_a_spent_budget_starts_nothing() {
        let _serial = lock(&SERIAL);
        call_budget(1);
        let rt = rt();
        guarded(&rt, async {
            let (started, seen) = mpsc::channel();
            let (running, release) = gated(Spec::call(9331), &started, 1);
            let running = tokio::spawn(running);
            seen.recv().unwrap();
            let mut queued = pool().run(Spec::call(9331), || ());
            assert!(futures_poll_once(&mut queued).is_pending());
            // A live deadline does not turn the immediate refusal into a deadline.
            let refused = pool()
                .run_within(
                    Spec::call(9331).with_deadline(Deadline::within(Duration::from_secs(30))),
                    |_| (),
                )
                .await
                .expect_err("the queue is full");
            assert_eq!(refused.rpc_code(), None, "{refused}");
            assert!(refused.to_string().contains("full"), "{refused}");
            // A budget that is already spent is the deadline's outcome, and takes no queue place.
            let spent = Deadline::within(Duration::from_millis(1));
            while spent.remaining(Instant::now()).is_some() {
                std::thread::yield_now();
            }
            let error = pool()
                .run_within(Spec::call(9331).with_deadline(spent), |_| ())
                .await
                .expect_err("spent");
            assert_deadline_exceeded(&error, Duration::from_millis(1));
            assert_eq!(queued_calls(9331), 1);
            release.send(()).unwrap();
            running.await.unwrap().unwrap();
            queued.await.unwrap();
        });
    }
}
