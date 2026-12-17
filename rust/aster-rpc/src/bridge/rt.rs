//! The runtime handle the safe types share: one library runtime, its reactor, and the pool.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use crate::abi::core::{Error as AbiError, Operation, Runtime, RuntimeRef, Status};
use crate::error::{runtime_closed, translate, Context, Result};

use super::pool::{pool, Spec};
use super::reactor::{Completion, Reactor};

/// A library runtime with its operation poller. Shared by `Arc`: every node, connection and
/// server of one start holds the same one.
pub(crate) struct Rt {
    runtime: Runtime,
    reactor: Reactor,
    closing: AtomicBool,
    /// The effective operation budget the runtime was created with (never 0).
    max_inflight_operations: u32,
    /// How many node or outbox closes the library refused for capacity and the SDK repeated
    /// (tests only: the close reserve was spent).
    close_refusals: std::sync::atomic::AtomicU64,
}

impl Rt {
    /// A runtime with `worker_threads` tokio workers (0 = the library's default).
    pub(crate) fn new(worker_threads: u32) -> Result<Arc<Rt>> {
        Self::with_budget(
            worker_threads,
            crate::composition::DEFAULT_MAX_INFLIGHT_OPERATIONS,
        )
    }

    /// [`new`](Rt::new) with the runtime's effective operation budget: positive and already
    /// validated (`RuntimeOptions::effective_budget`), passed to the library as is.
    pub(crate) fn with_budget(
        worker_threads: u32,
        max_inflight_operations: u32,
    ) -> Result<Arc<Rt>> {
        // A blocking release (a runtime's last owner, a server destroy) never runs on the
        // dropping thread, which may be a consumer's async thread.
        crate::abi::core::set_hooks(crate::abi::core::Hooks {
            offload: |release| {
                pool().reserve(release);
            },
            enroll: || {
                pool()
                    .reserve_owner()
                    .map(|r| Box::new(r) as crate::abi::core::Owner)
                    .map_err(|e| e.to_string())
            },
        });
        debug_assert!(max_inflight_operations > 0);
        let runtime = Runtime::with_budget(worker_threads, max_inflight_operations)
            .map_err(|e| translate(e, Context::Start))?;
        let reactor = Reactor::new(runtime.core.id());
        Ok(Arc::new(Rt {
            runtime,
            reactor,
            closing: AtomicBool::new(false),
            max_inflight_operations,
            close_refusals: std::sync::atomic::AtomicU64::new(0),
        }))
    }

    /// The effective operation budget of this runtime.
    pub(crate) fn max_inflight_operations(&self) -> u32 {
        self.max_inflight_operations
    }

    pub(crate) fn id(&self) -> u64 {
        self.runtime.core.id()
    }

    /// The handle layer's runtime, for the generated functions that hang off it.
    pub(crate) fn abi(&self) -> &Runtime {
        &self.runtime
    }

    pub(crate) fn core(&self) -> &RuntimeRef {
        &self.runtime.core
    }

    /// Start an operation and await its completion, which must be of kind `ok`.
    ///
    /// Dropping the returned future cancels the operation and, through `cleanup`, releases any
    /// handle its completion carries (see `reactor.rs`).
    pub(crate) async fn operation(
        &self,
        start: impl FnOnce(&Runtime, u64) -> std::result::Result<Operation, AbiError>,
        ok: u32,
        cleanup: Option<Box<dyn FnOnce(Completion) + Send>>,
        context: Context,
    ) -> Result<Completion> {
        self.operation_raw(start, cleanup, context)
            .await?
            .into_result(ok, context)
            .map_err(|e| self.closed_outcome(e))
    }

    /// [`operation`](Rt::operation) that hands back the terminal event whatever it is, for a
    /// caller that reads more of it than the status (an enrollment decision's `flags`). A
    /// runtime that is closing when it starts is an `Err`, as for `operation`.
    pub(crate) async fn operation_raw(
        &self,
        start: impl FnOnce(&Runtime, u64) -> std::result::Result<Operation, AbiError>,
        cleanup: Option<Box<dyn FnOnce(Completion) + Send>>,
        context: Context,
    ) -> Result<Completion> {
        if self.is_closing() {
            return Err(runtime_closed());
        }
        let abort_core = self.runtime.core.clone();
        let pending = self.reactor.start(
            |user_data| start(&self.runtime, user_data),
            cleanup,
            move |op| {
                let _ = Runtime { core: abort_core }.operation_cancel(op);
            },
            context,
        );
        // As for a blocking call: once the close has begun, a runtime the library no longer
        // knows (`NOT_FOUND`, `ALREADY_CLOSED`) is the close's outcome, not a missing handle.
        let pending = pending.map_err(|e| self.closed_outcome(e))?;
        Ok(pending.await)
    }

    /// `e`, or the close's outcome when the runtime is closing and `e` is the library saying it
    /// no longer knows the runtime.
    fn closed_outcome(&self, e: crate::error::Error) -> crate::error::Error {
        let unknown = e.abi_failure().is_some_and(|f| {
            matches!(
                Status::from_raw(f.raw),
                Status::NotFound | Status::AlreadyClosed
            )
        });
        if unknown && self.is_closing() {
            runtime_closed()
        } else {
            e
        }
    }

    /// Run a blocking ABI call on the SDK's pool, in the lane and runtime `spec` names.
    ///
    /// A call of a runtime that is closing or closed ends with `CANCELLED` "runtime closed",
    /// whatever the library reported for it: a call that was queued when the close began finds
    /// its runtime unregistered (`NOT_FOUND`), which the contract (CONTRACTS.md, "Runtime
    /// close") says is the close's outcome, not a missing handle.
    pub(crate) async fn blocking<T, F>(&self, spec: Spec, context: Context, f: F) -> Result<T>
    where
        T: Send + 'static,
        F: FnOnce() -> std::result::Result<T, AbiError> + Send + 'static,
    {
        self.blocking_within(spec, context, move |_| f()).await
    }

    /// [`blocking`](Self::blocking) for a call bounded by `spec`'s deadline: `f` is given what
    /// is left of the budget when the worker starts it, and a budget that ends in the queue (or
    /// before the worker starts the call) is `DEADLINE_EXCEEDED` without `f` ever running.
    pub(crate) async fn blocking_within<T, F>(
        &self,
        mut spec: Spec,
        context: Context,
        f: F,
    ) -> Result<T>
    where
        T: Send + 'static,
        F: FnOnce(Option<std::time::Duration>) -> std::result::Result<T, AbiError> + Send + 'static,
    {
        if self.is_closing() {
            return Err(runtime_closed());
        }
        spec.runtime = self.id();
        let outcome = pool().run_within(spec, f).await?;
        outcome.map_err(|e| {
            if self.is_closing() && matches!(e.status, Status::NotFound | Status::AlreadyClosed) {
                runtime_closed()
            } else {
                translate(e, context)
            }
        })
    }

    /// The operations the reactor routes now (see `Reactor::routes`).
    pub(crate) fn routes(&self) -> usize {
        self.reactor.routes()
    }

    /// Record a close the library refused for capacity, which the caller repeats.
    pub(crate) fn note_close_refused(&self) {
        self.close_refusals.fetch_add(1, Ordering::Relaxed);
    }

    /// How many closes were refused for capacity and repeated (tests only).
    pub(crate) fn close_refusals(&self) -> u64 {
        self.close_refusals.load(Ordering::Relaxed)
    }

    /// Park the runtime's event poller until the guard drops (tests only; [`Reactor::hold`]).
    pub(crate) fn hold_events(&self) -> super::reactor::EventsHold {
        self.reactor.hold()
    }

    pub(crate) fn is_closing(&self) -> bool {
        self.closing.load(Ordering::Acquire)
    }

    /// Close the library runtime on the reserve lane and fail every pending operation. Calls of
    /// the runtime end with `CANCELLED` "runtime closed" (CONTRACTS.md, section 1). Idempotent.
    pub(crate) async fn close(&self) {
        if self.closing.swap(true, Ordering::AcqRel) {
            return;
        }
        let core = self.runtime.core.clone();
        let (tx, rx) = tokio::sync::oneshot::channel();
        pool().reserve(move || {
            let _ = core.close();
            let _ = tx.send(());
        });
        let _ = rx.await;
        self.reactor.close();
    }
}

#[cfg(all(test, aster_sdk_linked))]
mod tests {
    use super::*;

    /// The window of a close: the library's runtime is gone and the SDK knows it is closing,
    /// but the reactor has not been stopped yet. An operation started then reports the close's
    /// outcome, as a blocking call does.
    #[tokio::test]
    async fn an_operation_started_in_the_close_window_ends_with_the_runtime_closed_status() {
        let rt = Rt::new(1).expect("runtime");
        rt.core().close().expect("the library closes its runtime");
        rt.closing.store(true, Ordering::Release);
        let e = rt
            .operation(
                |runtime, user_data| runtime.node_start(None, None, user_data),
                sys_node_created(),
                None,
                Context::Start,
            )
            .await
            .expect_err("the runtime is gone");
        assert_eq!(
            e.rpc_code(),
            Some(crate::rpc::StatusCode::Cancelled),
            "{e:?}"
        );
        assert!(e.to_string().contains("runtime closed"), "{e}");
    }

    /// A cleanup that panics (it runs on the poller for a dropped operation) must not end the
    /// poller: the runtime's other operations still complete.
    #[tokio::test]
    async fn a_panicking_cleanup_does_not_end_the_poller() {
        let rt = Rt::new(1).expect("runtime");
        {
            let mut dropped = Box::pin(rt.operation(
                |runtime, user_data| runtime.node_start(None, None, user_data),
                sys_node_created(),
                Some(Box::new(|_| panic!("a cleanup that panics"))),
                Context::Start,
            ));
            let mut cx = std::task::Context::from_waker(std::task::Waker::noop());
            let _ = std::future::Future::poll(dropped.as_mut(), &mut cx);
        }
        // The first node's event arrives, its cleanup panics, and the poller goes on: a second
        // node starts and completes.
        let started = tokio::time::timeout(
            std::time::Duration::from_secs(60),
            rt.operation(
                |runtime, user_data| runtime.node_start(None, None, user_data),
                sys_node_created(),
                None,
                Context::Start,
            ),
        )
        .await
        .expect("the poller still delivers events")
        .expect("the second node starts");
        assert_ne!(started.handle, 0);
        rt.close().await;
    }

    fn sys_node_created() -> u32 {
        aster_sys::ASTER_EVENT_NODE_CREATED
    }
}
