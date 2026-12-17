//! The async bridge: the ABI's blocking calls and its event queue as Rust futures.
//!
//! * [`pool`]: the SDK's own pool of plain worker threads for calls that block.
//! * [`reactor`]: one poller thread per runtime, routing the events of operation-based calls to
//!   the futures that started them.
//! * [`rt`]: the runtime handle the safe types share, tying the two to one library runtime.
//!
//! `CONTRACTS.md` ("Panics and threads") states the guarantees; the interleavings of close and
//! drop are traced in the checkpoint 2 report and tested in `tests/bridge.rs`.

pub(crate) mod pool;
pub(crate) mod reactor;
pub(crate) mod rt;

pub use pool::{blocking_pool_stats, configure_blocking_pool, PoolConfig, PoolStats};

/// A one-way "it is done" signal that any number of tasks can wait on, and that a waiter can
/// stop waiting on (drop its future) without affecting the others or the work. `set` is
/// idempotent; a wait that starts after `set` returns at once.
#[derive(Default)]
pub(crate) struct Latch {
    done: std::sync::atomic::AtomicBool,
    notify: tokio::sync::Notify,
}

impl Latch {
    pub(crate) fn set(&self) {
        self.done.store(true, std::sync::atomic::Ordering::Release);
        self.notify.notify_waiters();
    }

    pub(crate) fn is_set(&self) -> bool {
        self.done.load(std::sync::atomic::Ordering::Acquire)
    }

    pub(crate) async fn wait(&self) {
        // Registered before the flag is read, so a `set` in between is not missed.
        let notified = self.notify.notified();
        let mut notified = std::pin::pin!(notified);
        notified.as_mut().enable();
        if self.is_set() {
            return;
        }
        notified.await;
    }
}

/// Resolves when either future does (the other is dropped). Both are polled on every wake.
pub(crate) async fn either<A: std::future::Future, B: std::future::Future>(a: A, b: B) {
    let mut a = std::pin::pin!(a);
    let mut b = std::pin::pin!(b);
    std::future::poll_fn(|cx| {
        if a.as_mut().poll(cx).is_ready() || b.as_mut().poll(cx).is_ready() {
            std::task::Poll::Ready(())
        } else {
            std::task::Poll::Pending
        }
    })
    .await;
}
