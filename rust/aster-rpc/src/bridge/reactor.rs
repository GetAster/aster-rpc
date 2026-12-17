//! One operation poller per runtime.
//!
//! Every operation-based ABI call (`user_data` plus `out_operation`) completes as an event on
//! its runtime's queue. `aster_poll_events` holds its receiver's lock while it waits, so a
//! second poller on the same runtime queues behind the first's timeout (CONTRACTS.md, section 2):
//! there is exactly one, a thread of this crate that reads the queue, copies each event, releases
//! its buffer and hands it to the future that started the operation, by `user_data`.
//!
//! The poller never owns the runtime: it holds only the runtime's id and a stop flag, so the
//! last owner's drop still closes the runtime. A closed runtime polls as empty.
//!
//! # Close and drop interleavings
//!
//! * *Event before the future is polled.* The route is removed and the completion sent in one
//!   critical section, so the receiver holds it until polled.
//! * *Future dropped before the event.* Under the same lock the future's drop turns its route
//!   into an orphan route: the completion, when it comes, goes to the orphan's cleanup, which
//!   releases whatever handle the event carries. The operation itself is cancelled on the
//!   reserve lane (`aster_operation_cancel`); its terminal event still arrives and is routed
//!   the same way.
//! * *Future dropped after the event was sent.* The route is gone; the drop takes the
//!   completion back out of the channel (`try_recv`) and runs the cleanup on it. Because the
//!   poller sends under the lock the drop takes, the completion is either still a route or
//!   already in the channel, never in between.
//! * *Runtime closed with operations pending.* `close` removes every route and fails each
//!   waiter with `CANCELLED` ("runtime closed"); orphan routes are dropped (their handles went
//!   with the runtime).

use std::collections::hash_map::Entry;
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex, Once};
use std::time::{Duration, Instant};

use aster_sys as sys;
use tokio::sync::oneshot;

use crate::abi::core::{Error as AbiError, Operation, Status};
use crate::abi::manual::{poll_events, release_event_buffer};
use crate::error::{translate, Context, Result};

/// How long one poll waits. It bounds how long a stopped poller lives on.
const POLL_SLICE_MS: u32 = 100;
const POLL_BATCH: usize = 64;
/// How long [`Reactor::hold`] waits for the poller to park (tests only).
const HOLD_BOUND: Duration = Duration::from_secs(30);

/// An operation's terminal event, copied out of the library's buffer.
#[derive(Debug)]
pub(crate) struct Completion {
    pub(crate) kind: u32,
    pub(crate) status: u32,
    pub(crate) handle: u64,
    /// The event's `related` handle (for a node start with enrollment, its `aster_enrollment_t`).
    pub(crate) related: u64,
    /// The event's `flags` (an enrollment decision's `aster_enrollment_error_t`).
    pub(crate) flags: u32,
    /// The event's `error_code` (an audit outbox failure's `aster_audit_outbox_error_t`).
    pub(crate) error_code: i32,
    pub(crate) data: Vec<u8>,
}

impl Completion {
    /// The completion that stands for a runtime that closed under the operation.
    fn runtime_closed() -> Self {
        Completion {
            kind: sys::ASTER_EVENT_ERROR,
            status: 9,
            handle: 0,
            related: 0,
            flags: 0,
            error_code: 0,
            data: b"runtime closed".to_vec(),
        }
    }

    /// `Ok` when this is the `ok` kind with status 0; otherwise the failure it reports, in
    /// `context`.
    pub(crate) fn into_result(self, ok: u32, context: Context) -> Result<Completion> {
        if self.kind == ok && self.status == 0 {
            return Ok(self);
        }
        let raw = if self.status != 0 {
            self.status as i32
        } else {
            7
        };
        Err(translate(
            AbiError {
                raw,
                status: Status::from_raw(raw),
                message: String::from_utf8_lossy(&self.data).into_owned(),
                required_len: None,
            },
            context,
        ))
    }
}

type Cleanup = Box<dyn FnOnce(Completion) + Send>;

enum Route {
    Waiter(oneshot::Sender<Completion>),
    /// The future was dropped: release what the completion carries.
    Orphan(Option<Cleanup>),
}

pub(crate) struct Inner {
    runtime: u64,
    routes: Mutex<HashMap<u64, Route>>,
    next: AtomicU64,
    stop: AtomicBool,
    started: Once,
    /// A gate the poller passes between polls. Open unless a test holds it ([`Reactor::hold`]):
    /// a held gate parks the poller, so terminal events stay in the library's queue.
    gate: Mutex<Gate>,
    gate_changed: Condvar,
}

#[derive(Default)]
struct Gate {
    held: bool,
    /// The poller is parked at the gate.
    parked: bool,
}

impl Inner {
    /// The poller's side of the gate: wait while it is held and the reactor is not stopped.
    fn pass(&self) {
        let mut g = lock(&self.gate);
        while g.held && !self.stop.load(Ordering::Acquire) {
            g.parked = true;
            self.gate_changed.notify_all();
            g = self.gate_changed.wait(g).unwrap_or_else(|e| e.into_inner());
        }
        g.parked = false;
    }

    fn open_gate(&self) {
        lock(&self.gate).held = false;
        self.gate_changed.notify_all();
    }
}

/// Holds a runtime's poller parked until dropped (tests only; see [`Reactor::hold`]).
pub(crate) struct EventsHold(Arc<Inner>);

impl Drop for EventsHold {
    fn drop(&mut self) {
        self.0.open_gate();
    }
}

/// A runtime's reactor.
pub(crate) struct Reactor {
    inner: Arc<Inner>,
}

impl Reactor {
    pub(crate) fn new(runtime: u64) -> Self {
        Reactor {
            inner: Arc::new(Inner {
                runtime,
                routes: Mutex::new(HashMap::new()),
                next: AtomicU64::new(1),
                stop: AtomicBool::new(false),
                started: Once::new(),
                gate: Mutex::new(Gate::default()),
                gate_changed: Condvar::new(),
            }),
        }
    }

    /// Start an operation with `start(user_data)` and return the future of its completion.
    ///
    /// The route is registered before the call, so an event that arrives at once is not lost.
    /// `cleanup` releases what the completion carries (a handle) if the future is dropped
    /// first. `abort` cancels the operation then (`aster_operation_cancel`, on the reserve lane).
    pub(crate) fn start(
        &self,
        start: impl FnOnce(u64) -> std::result::Result<Operation, AbiError>,
        cleanup: Option<Cleanup>,
        abort: impl FnOnce(Operation) + Send + 'static,
        context: Context,
    ) -> Result<Pending> {
        if self.inner.stop.load(Ordering::Acquire) {
            return Err(crate::error::runtime_closed());
        }
        self.ensure_poller();
        let user_data = self.inner.next.fetch_add(1, Ordering::Relaxed);
        let (tx, rx) = oneshot::channel();
        lock(&self.inner.routes).insert(user_data, Route::Waiter(tx));
        let operation = match start(user_data) {
            Ok(op) => op,
            Err(e) => {
                lock(&self.inner.routes).remove(&user_data);
                return Err(translate(e, context));
            }
        };
        Ok(Pending {
            rx: Some(rx),
            inner: self.inner.clone(),
            user_data,
            operation,
            cleanup,
            abort: Some(Box::new(abort)),
        })
    }

    /// How many operations this reactor routes now: started and not yet completed, plus the
    /// orphaned ones whose terminal event has not arrived (tests: a count that does not return to
    /// zero is a leaked route).
    pub(crate) fn routes(&self) -> usize {
        lock(&self.inner.routes).len()
    }

    /// Park the poller between polls until the returned guard drops, and return once it is
    /// parked (tests only): an operation that completes meanwhile keeps its terminal event, and
    /// so its slot of the library's budget or close reserve, in the library's queue. Bounded by
    /// [`HOLD_BOUND`] if the poller never parks (it is not running, or is stopped).
    pub(crate) fn hold(&self) -> EventsHold {
        self.ensure_poller();
        let mut g = lock(&self.inner.gate);
        g.held = true;
        let deadline = Instant::now() + HOLD_BOUND;
        while !g.parked && !self.inner.stop.load(Ordering::Acquire) {
            let Some(left) = deadline.checked_duration_since(Instant::now()) else {
                break;
            };
            g = self
                .inner
                .gate_changed
                .wait_timeout(g, left)
                .unwrap_or_else(|e| e.into_inner())
                .0;
        }
        drop(g);
        EventsHold(self.inner.clone())
    }

    fn ensure_poller(&self) {
        let inner = self.inner.clone();
        self.inner.started.call_once(|| {
            let spawned = std::thread::Builder::new()
                .name("aster-poller".into())
                .spawn(move || poll_loop(inner));
            if spawned.is_err() {
                // No poller means no operation completes: refuse new work rather than hang.
                self.inner.stop.store(true, Ordering::Release);
            }
        });
    }

    /// Stop the poller and fail every pending operation: the runtime is closing or closed.
    pub(crate) fn close(&self) {
        self.inner.stop.store(true, Ordering::Release);
        // A poller parked at a test's gate must see the stop.
        self.inner.gate_changed.notify_all();
        let routes: Vec<Route> = lock(&self.inner.routes).drain().map(|(_, r)| r).collect();
        for route in routes {
            if let Route::Waiter(tx) = route {
                let _ = tx.send(Completion::runtime_closed());
            }
        }
    }
}

impl Drop for Reactor {
    fn drop(&mut self) {
        // The owner is gone, so nothing started here can be polled for much longer: stop the
        // poller (it exits within one poll slice) and fail what is pending.
        self.close();
    }
}

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

fn poll_loop(inner: Arc<Inner>) {
    while !inner.stop.load(Ordering::Acquire) {
        inner.pass();
        if inner.stop.load(Ordering::Acquire) {
            break;
        }
        let started = std::time::Instant::now();
        let events = poll_events(inner.runtime, POLL_BATCH, POLL_SLICE_MS);
        if events.is_empty()
            && started.elapsed() < Duration::from_millis(u64::from(POLL_SLICE_MS) / 2)
        {
            // A runtime the library no longer knows polls as empty without waiting. Its owner
            // stops this poller when it closes it; until then do not spin.
            std::thread::sleep(Duration::from_millis(u64::from(POLL_SLICE_MS) / 4));
        }
        for ev in events {
            let data = if ev.data_ptr.is_null() || ev.data_len == 0 {
                Vec::new()
            } else {
                // SAFETY: the library keeps `data_len` bytes at `data_ptr` until the event's
                // buffer is released, which happens after this copy.
                unsafe { std::slice::from_raw_parts(ev.data_ptr, ev.data_len) }.to_vec()
            };
            if ev.buffer != 0 {
                release_event_buffer(inner.runtime, ev.buffer);
            }
            let completion = Completion {
                kind: ev.kind,
                status: ev.status,
                handle: ev.handle,
                related: ev.related,
                flags: ev.flags,
                error_code: ev.error_code,
                data,
            };
            // Remove the route and send in one critical section (see the module docs).
            let mut routes = lock(&inner.routes);
            match routes.remove(&ev.user_data) {
                Some(Route::Waiter(tx)) => {
                    let _ = tx.send(completion);
                }
                Some(Route::Orphan(cleanup)) => {
                    drop(routes);
                    if let Some(cleanup) = cleanup {
                        // A panicking cleanup must not end the poller: every other operation of
                        // the runtime would then never complete.
                        let ran = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                            cleanup(completion)
                        }));
                        if ran.is_err() {
                            tracing::error!("an orphaned operation's cleanup panicked");
                        }
                    }
                }
                // An event nobody waits for: not ours (a route already closed).
                None => {}
            }
        }
    }
}

/// The future of one operation's completion.
#[must_use = "an operation's completion is lost if this is dropped"]
pub(crate) struct Pending {
    rx: Option<oneshot::Receiver<Completion>>,
    inner: Arc<Inner>,
    user_data: u64,
    operation: Operation,
    cleanup: Option<Cleanup>,
    abort: Option<Box<dyn FnOnce(Operation) + Send>>,
}

impl std::future::Future for Pending {
    type Output = Completion;

    fn poll(
        mut self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
    ) -> std::task::Poll<Completion> {
        let Some(rx) = self.rx.as_mut() else {
            panic!("polled after completion");
        };
        match std::pin::Pin::new(rx).poll(cx) {
            std::task::Poll::Pending => std::task::Poll::Pending,
            std::task::Poll::Ready(result) => {
                self.rx = None;
                self.cleanup = None;
                self.abort = None;
                // The sender is dropped only by `close`, which sends first, or if the route
                // table was torn down: both are a closed runtime.
                std::task::Poll::Ready(result.unwrap_or_else(|_| Completion::runtime_closed()))
            }
        }
    }
}

impl Drop for Pending {
    fn drop(&mut self) {
        let Some(mut rx) = self.rx.take() else {
            return;
        };
        let cleanup = self.cleanup.take();
        let mut routes = lock(&self.inner.routes);
        if let Entry::Occupied(mut route) = routes.entry(self.user_data) {
            // Not delivered yet: the poller hands the completion to the cleanup.
            route.insert(Route::Orphan(cleanup));
            drop(routes);
            if let Some(abort) = self.abort.take() {
                let op = self.operation;
                super::pool::pool().reserve(move || abort(op));
            }
            return;
        }
        drop(routes);
        // Delivered already (or the runtime closed): the completion is in the channel.
        if let (Ok(completion), Some(cleanup)) = (rx.try_recv(), cleanup) {
            // Running in a destructor: a panic here would abort an unwinding thread.
            let ran =
                std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| cleanup(completion)));
            if ran.is_err() {
                tracing::error!("a dropped operation's cleanup panicked");
            }
        }
    }
}
