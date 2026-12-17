//! The narrow same-runtime builder bridge: how a same-process library that
//! attaches to an Aster server builder **by handle** (in the same
//! artifact) shares one library runtime with the SDK, and when it may attach.
//!
//! The pieces, in the order a composed application uses them:
//!
//! 1. A [`SharedRuntime`] is a library runtime the SDK owns and any number of servers start
//!    their node on ([`AsterServerBuilder::on_runtime`](crate::rpc::AsterServerBuilder::on_runtime)).
//!    The adapter reads its [`id`](SharedRuntime::id) to create its own resources against the
//!    same runtime; the library refuses a resource of another runtime, as it does for
//!    `aster-cabi`'s.
//! 2. [`AsterServerBuilder::attach_to_builder`](crate::rpc::AsterServerBuilder::attach_to_builder)
//!    registers an attachment. When the server starts, the SDK creates the library's server
//!    builder on its node, adds the registered services, runs every attachment in order with a
//!    [`BuilderTarget`], and only then starts the server. A deferred builder
//!    ([`deferred_surface`](crate::rpc::AsterServerBuilder::deferred_surface)) therefore has the
//!    attachment's services staged but unreachable until `activate`, and withdrawn by
//!    `deactivate`, exactly as the SDK's own.
//! 3. The audit outbox uses the same mechanism: [`AuditOutbox::runtime`](crate::audit_outbox::AuditOutbox::runtime)
//!    is the outbox's [`SharedRuntime`], and `AsterServerBuilder::audit_outbox` is
//!    `on_runtime` plus an attachment that sets the outbox on the builder.
//! 4. At run time the library may work over a transport the application already has:
//!    [`with_caller_channel`] lends a handler's incoming call as a [`ChannelTarget`] (the
//!    caller's exact connection, as a pinned channel), and [`with_connection`] lends an
//!    [`RpcConnection`](crate::rpc::RpcConnection) as a [`ConnectionTarget`]. Each is valid for
//!    one callback.
//!
//! [`BuilderTarget`], [`ChannelTarget`] and [`ConnectionTarget`] carry the raw numbers the
//! library's functions take, because that is what a library composed into the same artifact
//! needs. They are valid only for the call they are lent to (the borrow ends with it), name the
//! library's own objects, and are not otherwise exposed anywhere in this crate. An attachment
//! must not free, start or otherwise consume the builder; the run-time targets must not be
//! stored, freed or closed.
//!
//! A composed library also links the native library itself: see `aster-sys`'s `external-link`
//! feature (this crate's `external-link` feature enables it).
//!
//! # Who closes what
//!
//! The owner of a [`SharedRuntime`] closes it; a server or node attached to it closes only
//! itself. A server that attaches through `on_runtime` or `audit_outbox`
//! (or to the runtime of an [`AuditOutbox::open_on_runtime`](crate::audit_outbox::AuditOutbox::open_on_runtime)
//! outbox) stops its own server and flushes and closes its own node when it shuts down, and
//! leaves the runtime and its siblings (the outbox, the other library's context) usable. A node
//! that created a private runtime (`Node::start`, an `AsterClient`, a server without
//! `on_runtime` or an outbox) still closes that runtime. The ownership is recorded when the
//! node starts, and applied the same way when the node is shut down through the server, a clone
//! of the [`Node`](crate::Node), or the cleanup of a failed start. Several servers on one
//! runtime are not a supported shape.
//!
//! A close needs no free operation slot: the library admits a node's and an outbox's close
//! beyond a spent budget, so teardown makes progress when parked operations hold the
//! whole `max_inflight_operations`. A flush is an ordinary operation and may be refused
//! (`QueueOverloaded`).
//!
//! ## Shutdown order for an outbox and a server on one runtime
//!
//! The recommended order. Keep the runtime alive through
//! every step, keep each step's error and carry on with the next:
//!
//! 1. stop independent audit producers;
//! 2. deactivate the surface (running handlers finish);
//! 3. settle the handlers that could still submit (if the server's shutdown is what settles
//!    them, await it before flushing);
//! 4. attempt a [`flush`](crate::audit_outbox::AuditOutbox::flush) with a timeout;
//! 5. await the outbox's [`close`](crate::audit_outbox::AuditOutbox::close) **even if the flush
//!    failed**: records still pending are kept for the next open;
//! 6. shut the server down and release the same-process library's context;
//! 7. close the shared runtime, last.
//!
//! ```no_run
//! use std::time::Duration;
//! use aster::audit_outbox::{AuditOutbox, Destination, OutboxConfig};
//! use aster::composition::SharedRuntime;
//! use aster::rpc::AsterServer;
//!
//! # async fn run() -> aster::Result<()> {
//! let runtime = SharedRuntime::start()?;
//! let outbox = AuditOutbox::open_on_runtime(
//!     &runtime,
//!     OutboxConfig::new(
//!         "./state/audit",
//!         Destination {
//!             endpoint: "https://audit.example/ingest".into(),
//!             receiver_identity: None,
//!             authorization: None,
//!         },
//!     ),
//! )
//! .await
//! .map_err(|e| aster::Error::InvalidArgument(e.to_string()))?;
//! let server = AsterServer::builder()
//!     .on_runtime(&runtime)
//!     .audit_outbox(outbox.clone())
//!     .deferred_surface() // services arrive with `server.activate(surface)`
//!     .start()
//!     .await?;
//! // ... serve; stop your own audit producers when the application stops ...
//!
//! let mut errors: Vec<String> = Vec::new();
//! if let Err(e) = server.deactivate().await { errors.push(format!("deactivate: {e}")); }
//! // (settle the handlers that could still submit here)
//! if let Err(e) = outbox.flush(Duration::from_millis(5000)).await { errors.push(format!("flush: {e}")); }
//! if let Err(e) = outbox.close().await { errors.push(format!("close outbox: {e}")); }
//! server.shutdown().await; // closes the server and its node, not the runtime
//! runtime.close().await;   // the owner closes the runtime, last
//! # let _ = errors;
//! # Ok(())
//! # }
//! ```
//!

use std::marker::PhantomData;
use std::sync::Arc;

use crate::bridge::rt::Rt;
use crate::error::Result;

/// What a library runtime is created with. One typed option today: the
/// operation budget. The same options configure the runtime a [`Node`](crate::Node),
/// [`AsterClient`](crate::rpc::AsterClient) or [`AsterServer`](crate::rpc::AsterServer) creates
/// for itself (from [`AsterConfig::runtime_options`](crate::AsterConfig::runtime_options): TOML
/// `[runtime] max_inflight_operations`, env `ASTER_RUNTIME_MAX_INFLIGHT_OPERATIONS`, the builder's
/// `runtime_max_inflight_operations`) and the one a [`SharedRuntime`] starts.
///
/// In the library's runtime every asynchronous
/// operation (a connect, a node start, a docs call, and every response read parked waiting on a
/// stream, `aster_call_recv_ready`) holds one slot of this budget from the call that starts it
/// until its terminal event is polled. A start past the budget is refused at once with
/// `ASTER_STATUS_OPERATION_LIMIT` (`Error::abi_failure()`), nothing started; a unary call, a
/// send and a blocking read run on the pool, not on this budget. The event queue's capacity is a
/// separate limit and not configurable here.
///
/// The value is set once, by whoever creates the runtime. Whatever attaches to a runtime that
/// already exists (`AsterServerBuilder::on_runtime`, `audit_outbox`) inherits it: an omitted
/// value is accepted, an explicit one must equal it, and a different one fails the start before
/// a node starts ([`SharedRuntime::max_inflight_operations`] is the effective value).
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
#[non_exhaustive]
pub struct RuntimeOptions {
    /// The runtime's operation budget: a positive count up to [`MAX_INFLIGHT_OPERATIONS`];
    /// `None` = [`DEFAULT_MAX_INFLIGHT_OPERATIONS`]. Zero and a larger value are refused when
    /// the runtime is created, never clamped.
    pub max_inflight_operations: Option<u32>,
}

/// The operation budget of a runtime that sets none (the library's default).
pub const DEFAULT_MAX_INFLIGHT_OPERATIONS: u32 = 4096;

/// The largest operation budget: it must fit the C ABI's `u32` and the semaphore that enforces it
/// (`Semaphore::MAX_PERMITS`), whichever is smaller. The same bound applies when
/// the TOML or environment value is parsed.
pub const MAX_INFLIGHT_OPERATIONS: u32 = {
    let permits = tokio::sync::Semaphore::MAX_PERMITS;
    if permits < u32::MAX as usize {
        permits as u32
    } else {
        u32::MAX
    }
};

impl RuntimeOptions {
    /// The defaults: a budget of [`DEFAULT_MAX_INFLIGHT_OPERATIONS`].
    pub fn new() -> Self {
        Self::default()
    }

    /// Set the operation budget (see [`max_inflight_operations`](Self::max_inflight_operations)).
    pub fn max_inflight_operations(mut self, budget: u32) -> Self {
        self.max_inflight_operations = Some(budget);
        self
    }

    /// The effective budget: the default when unset, an error (`InvalidArgument`) for zero or a
    /// value above [`MAX_INFLIGHT_OPERATIONS`]. Checked before any runtime exists.
    pub(crate) fn effective_budget(&self) -> Result<u32> {
        match self.max_inflight_operations {
            None => Ok(DEFAULT_MAX_INFLIGHT_OPERATIONS),
            Some(0) => Err(crate::error::Error::InvalidArgument(
                "runtime max_inflight_operations must be a positive integer, got 0".into(),
            )),
            // Compared as u64: the bound is `u32::MAX` where `usize` is 64 bits.
            Some(n) if u64::from(n) > u64::from(MAX_INFLIGHT_OPERATIONS) => {
                Err(crate::error::Error::InvalidArgument(format!(
                    "runtime max_inflight_operations must be at most {MAX_INFLIGHT_OPERATIONS}, got {n}"
                )))
            }
            Some(n) => Ok(n),
        }
    }
}

/// A library runtime that servers and a same-process library share. Cheap to clone; its
/// **owner** (whoever started it) closes it with [`close`](Self::close), last, after the servers
/// and outboxes on it have shut down. A server or node attached to it closes only itself, never
/// the runtime (see the [module docs](self#who-closes-what)). Dropped without a `close`, the
/// runtime closes when the last clone, and every node, server and outbox started on it, is
/// gone, without waiting.
#[derive(Clone)]
pub struct SharedRuntime {
    pub(crate) rt: Arc<Rt>,
}

impl SharedRuntime {
    /// Start a library runtime with the defaults ([`RuntimeOptions::default`]: the library's
    /// worker count and operation budget). The caller owns it and closes it with
    /// [`close`](Self::close) after the servers and outboxes started on it have shut down.
    pub fn start() -> Result<Self> {
        Self::start_with(RuntimeOptions::default())
    }

    /// Start a library runtime with `options`. An invalid option fails here, before the runtime
    /// is created. This is the runtime's owner setting its budget once; whatever attaches
    /// inherits it ([`RuntimeOptions`]). The caller owns the runtime and closes it with
    /// [`close`](Self::close); a server's or node's shutdown never does.
    pub fn start_with(options: RuntimeOptions) -> Result<Self> {
        let budget = options.effective_budget()?;
        Ok(Self {
            rt: Rt::with_budget(0, budget)?,
        })
    }

    /// The runtime's effective operation budget (`max_inflight_operations`): what its owner set,
    /// or [`DEFAULT_MAX_INFLIGHT_OPERATIONS`].
    pub fn max_inflight_operations(&self) -> u32 {
        self.rt.max_inflight_operations()
    }

    pub(crate) fn from_rt(rt: Arc<Rt>) -> Self {
        Self { rt }
    }

    /// The library's number for this runtime (`aster_runtime_t`), for an adapter that creates
    /// its own resources against it.
    pub fn id(&self) -> u64 {
        self.rt.id()
    }

    /// How many operations the runtime routes now, and whether its close has begun (tests only).
    #[doc(hidden)]
    pub fn pending_operations(&self) -> usize {
        self.rt.routes()
    }

    /// Whether the runtime's close has begun (tests only).
    #[doc(hidden)]
    pub fn is_closed(&self) -> bool {
        self.rt.is_closing()
    }

    /// How many node or outbox closes of this runtime the library refused because its close
    /// reserve was spent, and the SDK repeated (tests only).
    #[doc(hidden)]
    pub fn close_refusals(&self) -> u64 {
        self.rt.close_refusals()
    }

    /// Park the runtime's event poller until the returned guard drops, and return once it is
    /// parked (tests only): an operation that completes meanwhile keeps its slot of the budget
    /// or of the close reserve until the poller reads its terminal event.
    #[doc(hidden)]
    pub fn hold_events(&self) -> EventsHold {
        EventsHold(self.rt.hold_events())
    }

    /// Close the runtime now, as its owner: every call, operation and server of it ends with
    /// `CANCELLED` "runtime closed". Idempotent. Shut the servers down and close the audit
    /// outbox first (see the [module docs](self#shutdown-order-for-an-outbox-and-a-server-on-one-runtime)):
    /// a node's shutdown does not close a shared runtime, so this is the only close of it.
    pub async fn close(&self) {
        self.rt.close().await;
    }
}

/// The library's server builder, as an attachment sees it for the duration of one call.
#[derive(Clone, Copy, Debug)]
pub struct BuilderTarget<'a> {
    runtime: u64,
    builder: u64,
    _call: PhantomData<&'a ()>,
}

impl BuilderTarget<'_> {
    pub(crate) fn new(runtime: u64, builder: u64) -> BuilderTarget<'static> {
        BuilderTarget {
            runtime,
            builder,
            _call: PhantomData,
        }
    }

    /// The runtime the builder's node runs on (`aster_runtime_t`).
    pub fn runtime_id(&self) -> u64 {
        self.runtime
    }

    /// The builder (`aster_server_builder_t`). The SDK starts it after the attachments return.
    pub fn builder_handle(&self) -> u64 {
        self.builder
    }
}

/// The exact transport an incoming call arrived on, as a pinned channel, lent to a library
/// composed into the same artifact for the duration of one
/// [`with_caller_channel`] callback.
///
/// The library's function takes the raw numbers. They name the library's own objects and are
/// valid only inside the callback: the SDK frees the channel when the callback returns. The
/// borrow cannot stop the numbers being copied, so the obligation is the adapter's: use them
/// synchronously, within the callback, as an argument the library consumes before its call
/// returns (it clones what it keeps); never store, free or close them; never infer
/// authorization from them or redial from them.
#[derive(Debug)]
pub struct ChannelTarget<'a> {
    runtime: u64,
    channel: u64,
    _call: PhantomData<&'a ()>,
}

impl ChannelTarget<'_> {
    /// The runtime the call's server runs on (`aster_runtime_t`). Refuse a target whose runtime
    /// is not the one your library's resources were created on before using it.
    pub fn runtime_id(&self) -> u64 {
        self.runtime
    }

    /// The pinned channel over the call's exact connection (`aster_channel_t`, from
    /// `aster_dispatch_caller`). It never dials and carries none of the call's authority.
    pub fn channel_handle(&self) -> u64 {
        self.channel
    }
}

/// An existing client connection, lent to a library composed into the same artifact for the
/// duration of one [`with_connection`] callback. The same obligations as [`ChannelTarget`]
/// apply: use the numbers synchronously inside the callback, never store, free or close them,
/// and never redial or infer authorization from them.
#[derive(Debug)]
pub struct ConnectionTarget<'a> {
    runtime: u64,
    connection: u64,
    _call: PhantomData<&'a ()>,
}

impl ConnectionTarget<'_> {
    /// The runtime the connection belongs to (`aster_runtime_t`). Refuse a target whose runtime
    /// is not the one your library's resources were created on before using it.
    pub fn runtime_id(&self) -> u64 {
        self.runtime
    }

    /// The connection (`aster_connection_t`). Its transport is the one this
    /// [`RpcConnection`](crate::rpc::RpcConnection) carries.
    pub fn connection_handle(&self) -> u64 {
        self.connection
    }
}

/// Lend the exact transport of a live incoming call to `f`, as a [`ChannelTarget`]: for a
/// same-artifact library that receives over the caller's own connection (Portal transfer's
/// reverse receive). Call it from the handler, while the call is live.
///
/// The SDK takes a pinned channel over the call's connection (`aster_dispatch_caller`), holds it
/// while `f` runs and frees it when `f` returns, whatever `f` returns. The transport itself is
/// not closed: it is the caller's connection.
///
/// `Ok(None)`, without running `f`, when the call has no RPC connection (a call that came in
/// over HTTP). An error when the call is over (`NOT_FOUND` from the library) or its server has
/// shut down. `f` must not block on the call it was lent from.
pub fn with_caller_channel<R>(
    call: &crate::rpc::CallContext,
    f: impl FnOnce(&ChannelTarget<'_>) -> R,
) -> Result<Option<R>> {
    let (server, call_id) = call.server_call();
    let Some(server) = server else {
        return Err(crate::Error::Transport(anyhow::anyhow!(
            "the server of call {call_id} has shut down"
        )));
    };
    let channel = server
        .server
        .get()
        .dispatch_caller(call_id)
        .map_err(|e| crate::error::translate(e, crate::error::Context::Serve))?;
    if channel.raw() == 0 {
        return Ok(None);
    }
    let target = ChannelTarget {
        runtime: channel.rt.id(),
        channel: channel.raw(),
        _call: PhantomData,
    };
    let out = f(&target);
    // Freed here, after `f`: the library cloned what it keeps before its own call returned.
    drop(channel);
    Ok(Some(out))
}

/// Lend an existing client connection to `f`, as a [`ConnectionTarget`]: for a same-artifact
/// library that works over a connection the application already holds (Portal transfer's
/// forward pull). Nothing is dialed; a connection that has closed is lent as it is, and the
/// library's own call reports it (after [`close`](crate::rpc::RpcConnection::close) the handle
/// is released, so the library answers `NOT_FOUND`; handle numbers are never reused).
pub fn with_connection<R>(
    connection: &crate::rpc::RpcConnection,
    f: impl FnOnce(&ConnectionTarget<'_>) -> R,
) -> R {
    let target = ConnectionTarget {
        runtime: connection.inner.rt.id(),
        connection: connection.inner.conn.raw(),
        _call: PhantomData,
    };
    f(&target)
}

/// What [`attach_to_builder`](crate::rpc::AsterServerBuilder::attach_to_builder) runs. It runs
/// on one of the SDK's pool threads (it may block), exactly
/// once, before the server starts; an error ends the start and releases the builder.
pub type BuilderAttachment =
    Box<dyn for<'a> FnOnce(&BuilderTarget<'a>) -> Result<()> + Send + 'static>;

/// Keeps a runtime's event poller parked until dropped ([`SharedRuntime::hold_events`], tests
/// only).
#[doc(hidden)]
#[must_use = "the poller resumes when this is dropped"]
pub struct EventsHold(#[allow(dead_code)] crate::bridge::reactor::EventsHold);
