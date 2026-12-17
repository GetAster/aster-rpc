//! [`AsterServer`]: a node serving registered services over `aster/1`.
//!
//! The library routes, enforces deadlines, session limits, `requires` and frame limits, and
//! keeps the call table. This module is the dispatch side the Go binding's `rpc_server.go`
//! shows: a poller thread reads the server's events (`aster_server_poll`), hands each routed
//! call to the registered service on the consumer's tokio runtime, and routes capacity and
//! cancel events to the calls waiting for them.
//!
//! # Shutdown, drain, drop
//!
//! * [`AsterServer::shutdown`] does not drain: it stops the poller, destroys the library server
//!   (`aster_server_destroy`, which answers every held call `CANCELLED` "server
//!   closed" and wakes parked reads), aborts the handler tasks, then shuts the node down.
//! * [`AsterServer::drain`] drains, then shuts down: `aster_server_drain` refuses new connections and calls,
//!   lets in-flight calls finish until `grace`, then closes the rest.
//! * Dropping an `AsterServer` stops serving: the same idempotent stop request as `shutdown`, which
//!   needs no tokio runtime and does not block. The library server is destroyed on a reserved
//!   worker, never inline; a retained `Node` clone stays usable. No graceful flush and no
//!   immediate discovery removal: `shutdown` and `drain` are the awaited paths.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicU8, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, RwLock};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use aster_sys as sys;
use tokio::runtime::Handle;
use tokio::task::AbortHandle;

use super::codec::StreamHeader;
use super::contract::{MethodPattern, ServiceContract};
use super::server::{decode_kv, Call, CallContext, ServerCore, ServiceDispatch};
use crate::abi::core::Status;
use crate::bridge::pool::Spec;
use crate::config::{AsterConfig, RelayMode};
use crate::error::{translate, Context, Error, Result};
use crate::id::NodeId;
use crate::node::{Node, Side, RPC_ALPN};
use crate::ticket::{Credential, Ticket};

/// The ring that queues routed calls for the poller.
const RING_CAPACITY: u32 = 256;
/// Events one poll reads.
const POLL_BATCH: u32 = 64;
/// How long one poll waits for its first event: how soon a stopped poller notices.
const POLL_SLICE_MS: u32 = 100;

/// Builds the instance of a session-scoped service.
type Factory = super::surface::Factory;

/// What a drain did.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct DrainReport {
    /// Calls in flight when the drain started.
    pub calls_in_flight: u64,
    /// Calls that finished before the deadline.
    pub calls_completed: u64,
    /// Calls still running at the deadline, cancelled by closing their connection.
    pub calls_cancelled: u64,
    /// New calls answered `UNAVAILABLE` (draining) during the drain.
    pub calls_refused: u64,
    /// Physical connections the drain closed.
    pub connections_closed: u64,
    /// New connections refused at accept during the drain.
    pub connections_refused: u64,
    /// Whether the deadline passed with work outstanding.
    pub deadline_reached: bool,
    /// How long the drain took.
    pub elapsed: Duration,
}

/// Builder for an [`AsterServer`].
pub struct AsterServerBuilder {
    services: Vec<Arc<dyn ServiceDispatch>>,
    /// Session-scoped services: their contract is read from a probe instance, and one instance
    /// per session is built by the factory.
    session_services: Vec<(Arc<dyn ServiceDispatch>, Factory)>,
    config: Option<AsterConfig>,
    identity: Option<std::path::PathBuf>,
    persistent: Option<std::path::PathBuf>,
    relay: Option<RelayMode>,
    discovery: Option<bool>,
    hooks: Option<bool>,
    max_sessions_per_connection: Option<usize>,
    response_buffer_bytes: Option<u64>,
    handler_timeout: Option<Option<Duration>>,
    deferred: bool,
    audit: Option<crate::audit_outbox::AuditOutbox>,
    /// Strict outbound admission startup policy (C ABI 9.36, brief decision 27).
    strict: Option<crate::gate::StrictAdmission>,
    runtime: Option<crate::composition::SharedRuntime>,
    attachments: Vec<crate::composition::BuilderAttachment>,
    /// Health listener override; `None` defers to the config's `[health]` keys.
    health: Option<crate::ops::HealthConfig>,
    attributes: Option<super::AttributeStore>,
}

impl AsterServerBuilder {
    /// Use `store` for Gate-3 capability checks: the attributes (`aster.role`) written to it
    /// before [`start`](Self::start) are in effect before the server admits its first inbound
    /// call. The store stays writable while the server runs (a write is in effect for the next
    /// call it admits) and is shared by its clones; a failed start, a stop
    /// or a drop leaves its entries in place. **One live server per store**: a start with a store that still has a live server is
    /// `InvalidArgument`, and a stopped or dropped server frees it. Role restrictions are not
    /// offered (they target a live enrollment session); see
    /// [`AttributeStore`](super::AttributeStore).
    pub fn attributes(mut self, store: super::AttributeStore) -> Self {
        self.attributes = Some(store);
        self
    }

    /// Serve `/healthz`, `/readyz` and `/metrics` on `config.host:config.port` (see
    /// [`crate::ops`]), overriding the config's `[health]` keys. Without this, the listener
    /// starts when [`AsterConfig::is_health_enabled`].
    ///
    /// The listener is bound before the server starts, so a port conflict fails the start
    /// cleanly; it answers not-ready until the server serves, and not-ready again from the
    /// moment the server stops. It goes with the server.
    pub fn health(mut self, config: crate::ops::HealthConfig) -> Self {
        self.health = Some(config);
        self
    }

    /// Record every `aster.ops.NodeConfig` `set` and `clear` in `outbox` (kinds
    /// `aster.node_config.set` / `aster.node_config.clear`, with the caller, time and
    /// generation) before it is stored; a change the outbox refuses is not made. The server's
    /// node starts on the outbox's library runtime (see
    /// [`audit_outbox`](crate::audit_outbox)): close the outbox before
    /// the node's shutdown, and use one outbox per server. This is
    /// [`on_runtime`](Self::on_runtime) with the outbox's runtime plus an attachment, the
    /// mechanism of [`composition`](crate::composition).
    ///
    /// **Who closes what.** The server's shutdown closes only the server and its node: the
    /// outbox, its runtime and any sibling on it stay usable. Close the
    /// outbox yourself, before the runtime goes: flush with a bound, then
    /// [`close`](crate::audit_outbox::AuditOutbox::close) even if the flush failed, then shut the
    /// server down. An outbox made with [`open`](crate::audit_outbox::AuditOutbox::open) owns
    /// its runtime, which closes when its last holder is dropped (or at
    /// `outbox.runtime().close()`); one made with
    /// [`open_on_runtime`](crate::audit_outbox::AuditOutbox::open_on_runtime) leaves the runtime
    /// to the [`SharedRuntime`](crate::composition::SharedRuntime)'s owner. The recommended
    /// order for an outbox and a server is in the [`composition`](crate::composition) docs.
    pub fn audit_outbox(mut self, outbox: crate::audit_outbox::AuditOutbox) -> Self {
        self.audit = Some(outbox);
        self
    }

    /// Enforce outbound admission in the transport core (C ABI 9.36): the
    /// server's dials to peers the policy does not admit are refused before
    /// any packet is sent, on every ALPN except the admission ALPNs,
    /// independently of the admission hook loop. The policy's peers are
    /// admitted before the node's first dial; the live
    /// [`Gate`](crate::gate::Gate) (admit / revoke) is on
    /// [`AsterServer::strict_admission`](crate::rpc::AsterServer::strict_admission).
    /// With enrollment configured this is refused at start: enrollment
    /// decides admission.
    pub fn strict_admission(mut self, policy: crate::gate::StrictAdmission) -> Self {
        self.strict = Some(policy);
        self
    }

    /// Start the server's node on `runtime` instead of a runtime of its own, so a same-process
    /// library that holds resources of that runtime can attach to the server
    /// ([`attach_to_builder`](Self::attach_to_builder)). The runtime outlives the server; the
    /// caller closes it. See [`composition`](crate::composition).
    ///
    /// **Who closes what.** The runtime outlives the server: the server's
    /// [`shutdown`](AsterServer::shutdown) (or [`drain`](AsterServer::drain), or a shutdown of
    /// its [`Node`] through a clone) stops only the server and closes only its node, and
    /// leaves the runtime and every sibling on it (an audit outbox, a same-process library's
    /// resources, other operations) open. The runtime's owner closes it with
    /// [`SharedRuntime::close`](crate::composition::SharedRuntime::close), last. This does not
    /// make several servers on one runtime a supported shape. A failed start also leaves the
    /// runtime to its owner. The runtime's operation budget is the owner's; a
    /// `max_inflight_operations` in the server's config must match it.
    pub fn on_runtime(mut self, runtime: &crate::composition::SharedRuntime) -> Self {
        self.runtime = Some(runtime.clone());
        self
    }

    /// Run `attachment` once when the server starts, after the library's server builder exists
    /// and holds the registered services, and before the server starts. Attachments run in the
    /// order they were added. See [`composition`](crate::composition) for what the target is and
    /// what an attachment must not do.
    pub fn attach_to_builder(
        mut self,
        attachment: impl for<'a> FnOnce(&crate::composition::BuilderTarget<'a>) -> Result<()>
            + Send
            + 'static,
    ) -> Self {
        self.attachments.push(Box::new(attachment));
        self
    }

    /// Register a service. None is required: the baseline `NodeInfo` service is always served,
    /// so a server with no services of its own is legal, as in the native facade.
    pub fn service(mut self, svc: impl ServiceDispatch) -> Self {
        self.services.push(Arc::new(svc));
        self
    }

    /// Register a **session-scoped** service: `factory` builds a fresh instance for each
    /// session id. The instance is created on the session's first call (on that call's task),
    /// serves every call of the session, and is dropped when the session ends (the client closes
    /// it, its connection closes, or the server stops). As with [`service`](Self::service), none of
    /// either kind is required.
    pub fn register_session<S, F>(mut self, factory: F) -> Self
    where
        S: ServiceDispatch,
        F: Fn() -> S + Send + Sync + 'static,
    {
        let factory = Arc::new(factory);
        let probe: Arc<dyn ServiceDispatch> = Arc::new(factory());
        let make: Factory = Arc::new(move || Arc::new(factory()) as Arc<dyn ServiceDispatch>);
        self.session_services.push((probe, make));
        self
    }

    /// Base configuration. The convenience setters below override the corresponding fields.
    /// Without this, an all-defaults in-memory config is used.
    pub fn config(mut self, config: AsterConfig) -> Self {
        self.config = Some(config);
        self
    }

    /// Persist the endpoint's secret key at `path` for a restart-stable [`NodeId`]. The file
    /// is created (64 hex chars) on first start and read on subsequent starts.
    pub fn identity(mut self, path: impl Into<std::path::PathBuf>) -> Self {
        self.identity = Some(path.into());
        self
    }

    /// Make the node persistent, storing its state under `dir`.
    pub fn persistent(mut self, dir: impl Into<std::path::PathBuf>) -> Self {
        self.persistent = Some(dir.into());
        self
    }

    /// Select the relay mode.
    pub fn relay(mut self, mode: RelayMode) -> Self {
        self.relay = Some(mode);
        self
    }

    /// Enable local-network (mDNS) peer discovery.
    pub fn discovery(mut self, enabled: bool) -> Self {
        self.discovery = Some(enabled);
        self
    }

    /// Enable admission hooks.
    pub fn hooks(mut self, enabled: bool) -> Self {
        self.hooks = Some(enabled);
        self
    }

    /// Cap active sessions per connection.
    pub fn max_sessions_per_connection(mut self, max: usize) -> Self {
        self.max_sessions_per_connection = Some(max);
        self
    }

    /// Cap each served call's queued plus in-flight response bytes, in bytes (default 128 MiB,
    /// also the maximum). Overrides [`AsterConfig::response_buffer_bytes`] (code beats env
    /// beats file). A method may tighten it further. Zero or a value above 128 MiB is refused
    /// at [`start`](Self::start).
    pub fn response_buffer_bytes(mut self, bytes: u64) -> Self {
        self.response_buffer_bytes = Some(bytes);
        self
    }

    /// Cap how long any handler may run (`None` = no cap).
    pub fn handler_timeout(mut self, max: Option<Duration>) -> Self {
        self.handler_timeout = Some(max);
        self
    }

    /// Start without application services: the node and its baseline services run, and the
    /// application's are installed later in one step by
    /// [`AsterServer::activate`](AsterServer::activate) (and withdrawn by `deactivate`). Calls to
    /// a service not yet activated answer `UNAVAILABLE`. Registering a service on a
    /// deferred builder is refused at `start` (`InvalidArgument`).
    pub fn deferred_surface(mut self) -> Self {
        self.deferred = true;
        self
    }

    /// Start the node and begin serving the registered services. Must be awaited inside a
    /// tokio runtime: handlers run there.
    pub async fn start(self) -> Result<AsterServer> {
        Box::pin(self.start_inner()).await
    }

    async fn start_inner(self) -> Result<AsterServer> {
        let handle = Handle::try_current().map_err(|_| {
            Error::InvalidArgument(
                "AsterServer::start must be awaited inside a tokio runtime: handlers run there"
                    .into(),
            )
        })?;
        // An early, unlocked look so a refused start costs nothing; the hand-over below is the
        // authority (a store another start takes in between is refused there).
        if let Some(store) = &self.attributes {
            drop(store.begin_start()?);
        }
        let mut config = self.config.unwrap_or_default();
        if let Some(path) = self.identity {
            config.secret_key_file = Some(path);
        }
        if let Some(dir) = self.persistent {
            config.storage_path = Some(dir);
        }
        if let Some(mode) = self.relay {
            config.relay_mode = mode;
        }
        if let Some(on) = self.discovery {
            config.local_discovery = on;
        }
        if let Some(on) = self.hooks {
            config.enable_hooks = on;
        }
        let health_config = self.health.or_else(|| config.health_config());
        // Everything that can be refused is refused before a node starts.
        if self.deferred && !(self.services.is_empty() && self.session_services.is_empty()) {
            return Err(Error::InvalidArgument(
                "a deferred surface starts with no application services: hand them to `activate` \
                 (native also accepts host services here; the C ABI does not)"
                    .into(),
            ));
        }
        let registered = register_services(&self.services, &self.session_services)?;
        let audit = self.audit;
        // The outbox's runtime is the server's; naming another with `on_runtime` is refused
        // whichever of the two was called first.
        let runtime = match (&self.runtime, &audit) {
            (Some(named), Some(outbox)) => {
                if !Arc::ptr_eq(&named.rt, &outbox.runtime().rt) {
                    return Err(Error::InvalidArgument(
                        "audit_outbox and on_runtime name different runtimes: the server starts \
                         on the outbox's runtime"
                            .into(),
                    ));
                }
                Some(named.clone())
            }
            (Some(named), None) => Some(named.clone()),
            (None, Some(outbox)) => Some(outbox.runtime()),
            (None, None) => None,
        };
        let node = match &runtime {
            // A node on a shared runtime closes only itself (its owner closes the runtime), on a
            // failed start and at shutdown alike: the node records that when it starts.
            Some(shared) => {
                Node::start_with(
                    &shared.rt,
                    &config,
                    &[RPC_ALPN.to_vec()],
                    Side::Server,
                    false,
                    self.strict.clone(),
                )
                .await?
            }
            None => {
                Node::start_on(
                    config,
                    vec![RPC_ALPN.to_vec()],
                    Side::Server,
                    self.strict.clone(),
                )
                .await?
            }
        };
        // Bound before serving so a port conflict fails the start cleanly. It answers not-ready
        // until the server serves.
        let health = match health_config {
            None => None,
            Some(cfg) => match crate::ops::HealthServer::start(&node, cfg).await {
                Ok(health) => Some(health),
                Err(err) => {
                    node.shutdown().await;
                    return Err(err);
                }
            },
        };
        let launch = Launch {
            health: health.clone(),
            audit,
            attachments: self.attachments,
            attributes: self.attributes,
            deferred: self.deferred,
            max_sessions: self.max_sessions_per_connection,
            response_buffer_bytes: self.response_buffer_bytes,
            handler_timeout: self.handler_timeout,
        };
        match Self::serve(&node, registered, launch, handle).await {
            Ok(server) => Ok(server),
            Err(e) => {
                if let Some(health) = &health {
                    health.shutdown().await;
                }
                node.shutdown().await;
                Err(e)
            }
        }
    }

    async fn serve(
        node: &Node,
        registered: Vec<Registered>,
        launch: Launch,
        handle: Handle,
    ) -> Result<AsterServer> {
        let Launch {
            health,
            audit,
            attachments,
            attributes,
            deferred,
            max_sessions,
            response_buffer_bytes,
            handler_timeout,
        } = launch;
        let rt = node.inner.rt.clone();
        let builder = node
            .inner
            .node
            .server_builder_new()
            .map_err(|e| translate(e, Context::Start))?;
        for (i, svc) in registered.iter().enumerate() {
            let idx = builder
                .add_service_json(&svc.json)
                .map_err(|e| translate(e, Context::Start))?;
            if idx as usize != i {
                return Err(Error::Transport(anyhow::anyhow!(
                    "the library numbered service {} as {idx}",
                    svc.name
                )));
            }
        }
        if let Some(outbox) = &audit {
            rt.abi()
                .server_set_audit_outbox(&builder, &outbox.inner.handle)
                .map_err(|e| translate(e, Context::Start))?;
        }
        if deferred {
            builder
                .defer_surface()
                .map_err(|e| translate(e, Context::Start))?;
        }
        if let Some(health) = &health {
            // A successful start sets it ready; the library's destroy clears it first.
            health.attach_to(&builder)?;
        }
        let option = |key: u32, value: u64| {
            builder
                .set_option(key, value)
                .map_err(|e| translate(e, Context::Start))
        };
        // The baseline `aster.ops.NodeInfo` service, as the native facade serves by default.
        option(sys::ASTER_SERVER_OPTION_BUILTIN_NODE_INFO, 1)?;
        if let Some(max) = max_sessions {
            option(
                sys::ASTER_SERVER_OPTION_MAX_SESSIONS_PER_CONNECTION,
                max as u64,
            )?;
        }
        // Overrides the node config's value; the library validates it (ABI 9.32).
        if let Some(bytes) = response_buffer_bytes {
            option(sys::ASTER_SERVER_OPTION_RESPONSE_BUFFER_BYTES, bytes)?;
        }
        match handler_timeout {
            Some(None) => option(sys::ASTER_SERVER_OPTION_HANDLER_TIMEOUT_MS, 0)?,
            Some(Some(d)) => option(
                sys::ASTER_SERVER_OPTION_HANDLER_TIMEOUT_MS,
                (d.as_millis() as u64).max(1),
            )?,
            None => {}
        }
        // Starting may block (it is refused on a library thread for an enrolled node), so it
        // runs on the pool; the library consumes the builder whatever the outcome.
        // The cleanup path for this server exists before the server does.
        let cleanup = crate::bridge::pool::pool().reserve_owner()?;
        let core_rt = rt.core().clone();
        let start_rt = rt.clone();
        let target = (rt.id(), builder.raw());
        let started = rt
            .blocking(Spec::io(0), Context::Start, move || {
                // Attachments run on this thread, in order, with the builder complete and not
                // started; one that fails drops (frees) the builder, which the start never
                // consumed (CONTRACTS.md, section 5).
                for attachment in attachments {
                    let target = crate::composition::BuilderTarget::new(target.0, target.1);
                    if let Err(e) = attachment(&target) {
                        return Ok(Err(e));
                    }
                }
                // The attribute store is held from the hand-over of its entries until the
                // started server is registered with it, so a write is either among the entries
                // (the library puts them in the Gate-3 store before it serves: ABI 9.27) or
                // waits and is forwarded to the running server: no call the server admits can
                // miss a write that has returned.
                let guard = match attributes.as_ref().map(|store| store.begin_start()) {
                    Some(Err(e)) => return Ok(Err(e)),
                    Some(Ok(guard)) => Some(guard),
                    None => None,
                };
                if let Some(guard) = &guard {
                    for (peer, pairs) in guard.entries() {
                        if let Err(e) = builder.set_peer_attributes(
                            peer.as_bytes(),
                            &crate::rpc::attributes::encode_kv(&pairs),
                        ) {
                            return Ok(Err(translate(e, Context::Start)));
                        }
                    }
                }
                let started = crate::abi::core::Runtime { core: core_rt }
                    .server_start(builder, RING_CAPACITY)?;
                let core = ServerCore::new(started, start_rt);
                if let Some(guard) = guard {
                    guard.finish(Arc::new(ServerSink(Arc::downgrade(&core))));
                }
                Ok(Ok(core))
            })
            .await??;
        let core = started;
        let state = Arc::new(Dispatch {
            core,
            handle,
            services: RwLock::new(Surface {
                epoch: 0,
                services: Arc::new(registered),
            }),
            deferred,
            surface_active: AtomicBool::new(false),
            surface_gate: Arc::new(tokio::sync::Mutex::new(())),
            health: health.clone(),
            rt: rt.clone(),
            live: Mutex::new(LiveSet::default()),
            sessions: Mutex::new(HashMap::new()),
            poll_gate: PollGate::default(),
            poller_fault: AtomicU8::new(POLLER_OK),
            teardown_gate: TeardownGate::default(),
            stop: AtomicBool::new(false),
            poller: Mutex::new(None),
            stopped: Default::default(),
            teardowns: AtomicUsize::new(0),
            redemptions: Mutex::new(RedemptionPump::NotStarted),
            _cleanup: cleanup,
        });
        let spawned = {
            let state = state.clone();
            std::thread::Builder::new()
                .name("aster-server-poll".into())
                .spawn(move || poll_loop(state))
        };
        match spawned {
            Ok(poller) => *lock(&state.poller) = Some(poller),
            Err(e) => {
                // Started but unserved: stop it the way any stop goes, and say why.
                state.request_stop();
                state.stopped.wait().await;
                return Err(Error::Transport(anyhow::anyhow!(
                    "cannot start the poller: {e}"
                )));
            }
        }
        let enrollment = crate::enrollment::Enrollment::new(
            node.clone(),
            state.handle.clone(),
            state.stopped.clone(),
        );
        Ok(AsterServer {
            node: node.clone(),
            state,
            enrollment,
        })
    }
}

/// A running server as the attribute store's write target: the library's
/// `aster_server_set_peer_attributes`. It holds the server weakly, so the store never keeps one
/// alive.
struct ServerSink(std::sync::Weak<ServerCore>);

impl super::attributes::Sink for ServerSink {
    fn set(&self, peer: &str, kv: &[u8]) -> std::result::Result<(), super::attributes::SinkError> {
        use super::attributes::SinkError;
        let Some(core) = self.0.upgrade() else {
            return Err(SinkError::Closed);
        };
        if core.is_stopping() {
            return Err(SinkError::Closed);
        }
        core.server
            .get()
            .set_peer_attributes(peer.as_bytes(), kv)
            .map_err(|e| SinkError::from_abi(&e))
    }

    fn gone(&self) -> bool {
        self.0.upgrade().is_none_or(|core| core.is_stopping())
    }
}

/// The invite-redemption pump of a server. The sender lives here only while the pump runs: when
/// the pump ends (server stop, the library's end of queue, a failed or malformed read) the
/// sender is dropped, so every receiver sees `Closed` instead of waiting for ever, and a
/// receiver taken afterwards starts closed.
enum RedemptionPump {
    NotStarted,
    Running(tokio::sync::broadcast::Sender<crate::invites::Redemption>),
    Ended,
}

/// The surface epoch while a deactivation is under way: the library never issues it, so no
/// routed call matches it.
const WITHDRAWING_EPOCH: u32 = u32::MAX;

/// What the builder settled before the library's server is built.
struct Launch {
    health: Option<crate::ops::HealthServer>,
    audit: Option<crate::audit_outbox::AuditOutbox>,
    attachments: Vec<crate::composition::BuilderAttachment>,
    attributes: Option<super::AttributeStore>,
    deferred: bool,
    max_sessions: Option<usize>,
    response_buffer_bytes: Option<u64>,
    handler_timeout: Option<Option<Duration>>,
}

/// A service the builder checked and lowered to the library's registration form.
struct Registered {
    svc: Arc<dyn ServiceDispatch>,
    /// Set for a session-scoped service: builds one instance per session.
    factory: Option<Factory>,
    name: String,
    json: Vec<u8>,
    /// Method names and patterns in registration order (the event's `method_idx`).
    methods: Vec<(String, MethodPattern)>,
}

fn register_services(
    services: &[Arc<dyn ServiceDispatch>],
    sessions: &[(Arc<dyn ServiceDispatch>, Factory)],
) -> Result<Vec<Registered>> {
    // The baseline NodeInfo service is on by default, so a server with no services of its own
    // is legal, as in the native facade.
    let mut seen = std::collections::HashSet::new();
    let mut out = Vec::new();
    let all = services
        .iter()
        .map(|s| (s, None))
        .chain(sessions.iter().map(|(s, f)| (s, Some(f.clone()))));
    for (svc, factory) in all {
        let key = (svc.name().to_string(), svc.version());
        if !seen.insert(key.clone()) {
            return Err(Error::InvalidArgument(format!(
                "service {} v{} registered twice",
                key.0, key.1
            )));
        }
        let scoped = if factory.is_some() {
            super::contract::ScopeKind::Session
        } else {
            super::contract::ScopeKind::Shared
        };
        let mut registered = match (svc.contract_artifacts(), svc.raw_descriptor()) {
            (Some(artifacts), None) => {
                let mut contract = artifacts.contract.clone();
                if factory.is_some() {
                    contract.scoped = scoped;
                }
                lower(svc.clone(), &contract)?
            }
            (None, Some(raw)) => lower_raw(svc.clone(), &raw, scoped)?,
            (Some(_), Some(_)) => {
                return Err(Error::InvalidArgument(format!(
                    "service {} declares both a contract and a raw descriptor: a service is \
                     typed or raw, never both",
                    key.0
                )))
            }
            (None, None) => {
                return Err(Error::InvalidArgument(format!(
                    "service {} has neither a contract nor a raw descriptor: the library routes \
                     by one of them (use `#[aster::service]`, or declare the service raw with \
                     `raw_descriptor`)",
                    key.0
                )))
            }
        };
        registered.factory = factory;
        out.push(registered);
    }
    Ok(out)
}

/// The library's registration form of a contract (`aster_server_add_service_json`): the
/// service, and per method its pattern and the hashes of its request and response types.
fn lower(svc: Arc<dyn ServiceDispatch>, contract: &ServiceContract) -> Result<Registered> {
    let mut methods = Vec::new();
    let mut json_methods = Vec::new();
    for m in &contract.methods {
        let mut method = serde_json::json!({
            "name": m.name,
            "pattern": m.pattern.as_str(),
            "request": {"hash": m.request_type},
            "response": {"hash": m.response_type},
        });
        if m.idempotent {
            method["idempotent"] = true.into();
        }
        if m.default_timeout > 0.0 {
            method["default_timeout"] = m.default_timeout.into();
        }
        if let Some(requires) = &m.requires {
            method["requires"] = serde_json::to_value(requires)
                .map_err(|e| Error::InvalidArgument(format!("requires: {e}")))?;
        }
        // Runtime policy, not part of the contract: the library validates it (ABI 9.32).
        if let Some(bytes) = svc.response_buffer_bytes(&m.name) {
            method["limits"] = serde_json::json!({ "response_buffer_bytes": bytes as u64 });
        }
        json_methods.push(method);
        methods.push((m.name.clone(), m.pattern));
    }
    let mut json = serde_json::json!({
        "name": contract.name,
        "version": contract.version,
        "methods": json_methods,
        "scope": match contract.scoped {
            super::contract::ScopeKind::Shared => "shared",
            super::contract::ScopeKind::Session => "session",
        },
    });
    if let Some(requires) = &contract.requires {
        json["requires"] = serde_json::to_value(requires)
            .map_err(|e| Error::InvalidArgument(format!("requires: {e}")))?;
    }
    Ok(Registered {
        svc,
        factory: None,
        name: contract.name.clone(),
        json: serde_json::to_vec(&json).map_err(|e| Error::InvalidArgument(e.to_string()))?,
        methods,
    })
}

/// The library's raw registration form of a [`RawDescriptor`](super::raw::RawDescriptor)
/// (`aster_server_add_service_json` with `raw_payloads`): no type hashes, no modes, no
/// manifest. What the library checks is the native facade's `DynamicService::validate`.
fn lower_raw(
    svc: Arc<dyn ServiceDispatch>,
    raw: &super::raw::RawDescriptor,
    scoped: super::contract::ScopeKind,
) -> Result<Registered> {
    let name = svc.name().to_string();
    let declared = svc.methods();
    if !declared.is_empty()
        && (declared.len() != raw.methods.len()
            || declared.iter().zip(&raw.methods).any(|(a, b)| *a != b.name))
    {
        return Err(Error::InvalidArgument(format!(
            "service {name}: `methods()` and the raw descriptor name different methods"
        )));
    }
    let mut methods = Vec::new();
    let mut json_methods = Vec::new();
    for m in &raw.methods {
        let mut method = serde_json::json!({
            "name": m.name,
            "pattern": m.pattern.as_str(),
        });
        if let Some(timeout) = m.default_timeout.filter(|t| !t.is_zero()) {
            method["default_timeout"] = timeout.as_secs_f64().into();
        }
        if let Some(requires) = svc.method_requires(&m.name) {
            method["requires"] = serde_json::to_value(requires)
                .map_err(|e| Error::InvalidArgument(format!("requires: {e}")))?;
        }
        let mut limits = serde_json::Map::new();
        if let Some(bytes) = m.max_frame_size {
            limits.insert("max_frame_size".into(), bytes.into());
        }
        if let Some(bytes) = svc.response_buffer_bytes(&m.name) {
            limits.insert("response_buffer_bytes".into(), (bytes as u64).into());
        }
        if !limits.is_empty() {
            method["limits"] = limits.into();
        }
        json_methods.push(method);
        methods.push((m.name.clone(), m.pattern));
    }
    let mut json = serde_json::json!({
        "raw_payloads": true,
        "name": name,
        "version": svc.version(),
        "serialization_modes": [],
        "methods": json_methods,
        "scope": match scoped {
            super::contract::ScopeKind::Shared => "shared",
            super::contract::ScopeKind::Session => "session",
        },
    });
    if raw.iroh_only {
        json["iroh_only"] = true.into();
    }
    if let Some(requires) = svc.service_requires() {
        json["requires"] = serde_json::to_value(requires)
            .map_err(|e| Error::InvalidArgument(format!("requires: {e}")))?;
    }
    Ok(Registered {
        svc,
        factory: None,
        name,
        json: serde_json::to_vec(&json).map_err(|e| Error::InvalidArgument(e.to_string()))?,
        methods,
    })
}

/// A call whose handler runs now: its cancel flag, and the task to drop at a deadline.
struct Live {
    cancelled: Arc<super::server::CancelFlag>,
    abort: AbortHandle,
}

impl Live {
    fn cancel(self) {
        self.cancelled.set();
        self.abort.abort();
    }
}

/// The handlers that run now. Closing and collecting them is one step under one lock, and a
/// registration under the same lock sees `closed`: a call admitted by the poller after the stop
/// request is never given a handler (the library ends it, `CANCELLED` "server closed").
#[derive(Default)]
struct LiveSet {
    closed: bool,
    by_call: HashMap<u64, Live>,
}

impl LiveSet {
    /// Refuse further registrations and hand back what is registered.
    fn close(&mut self) -> Vec<Live> {
        self.closed = true;
        self.by_call.drain().map(|(_, l)| l).collect()
    }
}

/// The services of one surface. A call's `service_idx` indexes the services of the activation
/// that routed it (the library's `surface_epoch`), and a later activation reuses the indices, so
/// a queued call is resolved only against the surface it was routed under.
struct Surface {
    epoch: u32,
    services: Arc<Vec<Registered>>,
}

/// What the poller and the handlers share, and what a stop request ends.
struct Dispatch {
    core: Arc<ServerCore>,
    handle: Handle,
    /// The services the poller routes to, by the library's `service_idx`: those registered at
    /// start, or the active surface's, with the epoch the library stamps on the calls it routes
    /// to them.
    services: RwLock<Surface>,
    /// Started with a deferred surface.
    deferred: bool,
    /// The health listener, stopped by the teardown after the library server is destroyed.
    health: Option<crate::ops::HealthServer>,
    /// A surface is active (set under `surface_gate`; read by `surface_state`).
    surface_active: AtomicBool,
    /// One activation or deactivation at a time. The operation's pool job holds the guard until
    /// it has updated this state, so dropping the caller's future cannot split the two.
    surface_gate: Arc<tokio::sync::Mutex<()>>,
    rt: Arc<crate::bridge::rt::Rt>,
    live: Mutex<LiveSet>,
    /// The session-scoped instances, by the library's session key (one per session and service).
    sessions: Mutex<HashMap<u64, Arc<SessionRecord>>>,
    /// Parks the poller between polls (tests only: `AsterServer::hold_poller`).
    poll_gate: PollGate,
    /// Makes the poller end by itself, as if it had failed (tests only:
    /// `AsterServer::fail_poller`): [`POLLER_OK`], [`POLLER_RETURN`] or [`POLLER_PANIC`].
    poller_fault: AtomicU8,
    /// Parks the teardown job before it destroys the library server (tests only:
    /// `AsterServer::hold_teardown`).
    teardown_gate: TeardownGate,
    /// A stop was requested (by `Drop`, `shutdown`, `drain`, a cancelled `run`, or the
    /// poller seeing the runtime close). One request does the work; the rest return.
    stop: AtomicBool,
    poller: Mutex<Option<std::thread::JoinHandle<()>>>,
    /// The teardown the stop request queued is complete: the library server is destroyed, the
    /// poller has joined, the capacity waiters are woken.
    stopped: Arc<crate::bridge::Latch>,
    /// How many teardowns were queued (always 1 once stopped; tests assert it).
    teardowns: AtomicUsize,
    /// The invite redemptions, fed by a pump task started by the first `invite_redemptions`.
    redemptions: Mutex<RedemptionPump>,
    /// The cleanup path of this server, established before `start` succeeded. Declared last: it
    /// outlives the release `core` queues when the last owner goes.
    _cleanup: crate::bridge::pool::Reservation,
}

const POLLER_OK: u8 = 0;
const POLLER_RETURN: u8 = 1;
const POLLER_PANIC: u8 = 2;

/// How long [`PollGate::hold`] waits for the poller to park.
const HOLD_BOUND: Duration = Duration::from_secs(30);

/// A gate the poller passes between polls. Open unless a test holds it: a held gate parks the
/// poller, so calls the library routes meanwhile stay queued in its ring.
#[derive(Default)]
struct PollGate {
    state: Mutex<GateState>,
    changed: std::sync::Condvar,
}

#[derive(Default)]
struct GateState {
    held: bool,
    /// The poller is parked at the gate.
    parked: bool,
}

impl PollGate {
    /// The poller's side: wait while the gate is held.
    fn pass(&self) {
        let mut g = lock(&self.state);
        while g.held {
            g.parked = true;
            self.changed.notify_all();
            g = self.changed.wait(g).unwrap_or_else(|e| e.into_inner());
        }
        g.parked = false;
    }

    /// Hold the gate and return once the poller is parked at it (it is not inside a poll), or
    /// after [`HOLD_BOUND`] if it never parks (it already exited, or is stuck in a poll): a
    /// test helper must not hang the test that called it.
    fn hold(&self) {
        let mut g = lock(&self.state);
        g.held = true;
        let deadline = Instant::now() + HOLD_BOUND;
        while !g.parked {
            let Some(left) = deadline.checked_duration_since(Instant::now()) else {
                return;
            };
            g = self
                .changed
                .wait_timeout(g, left)
                .unwrap_or_else(|e| e.into_inner())
                .0;
        }
    }

    fn open(&self) {
        lock(&self.state).held = false;
        self.changed.notify_all();
    }
}

/// A gate the teardown job passes before it destroys the library server. Open unless a test
/// holds it; the hold is bounded by [`HOLD_BOUND`] so a leaked guard cannot wedge the pool.
#[derive(Default)]
struct TeardownGate {
    held: Mutex<bool>,
    changed: std::sync::Condvar,
}

impl TeardownGate {
    fn pass(&self) {
        let deadline = Instant::now() + HOLD_BOUND;
        let mut held = lock(&self.held);
        while *held {
            let Some(left) = deadline.checked_duration_since(Instant::now()) else {
                return;
            };
            held = self
                .changed
                .wait_timeout(held, left)
                .unwrap_or_else(|e| e.into_inner())
                .0;
        }
    }

    fn set(&self, held: bool) {
        *lock(&self.held) = held;
        self.changed.notify_all();
    }
}

/// While alive, the teardown job of a stop is parked before it destroys the library server, so
/// a test can look at what the stop alone (the synchronous half) did. For tests
/// (`AsterServer::hold_teardown`).
#[doc(hidden)]
pub struct TeardownHold(Arc<Dispatch>);

impl Drop for TeardownHold {
    fn drop(&mut self) {
        self.0.teardown_gate.set(false);
    }
}

/// While alive, the server's poller is parked: calls routed meanwhile queue in the library's
/// ring unread. For tests (`AsterServer::hold_poller`).
#[doc(hidden)]
pub struct PollerHold(Arc<Dispatch>);

impl Drop for PollerHold {
    fn drop(&mut self) {
        self.0.poll_gate.open();
    }
}

/// One session's instance, built on the first call that needs it.
struct SessionRecord {
    instance: std::sync::OnceLock<Arc<dyn ServiceDispatch>>,
}

/// Sets the latch however the teardown job ends, a panic included.
struct SetOnDrop(Arc<crate::bridge::Latch>);

impl Drop for SetOnDrop {
    fn drop(&mut self) {
        self.0.set();
    }
}

impl Dispatch {
    /// Install `services` as the surface calls of `epoch` resolve against.
    fn set_surface(&self, epoch: u32, services: Vec<Registered>) {
        *self.services.write().unwrap_or_else(|e| e.into_inner()) = Surface {
            epoch,
            services: Arc::new(services),
        };
    }

    fn set_epoch(&self, epoch: u32) {
        self.services
            .write()
            .unwrap_or_else(|e| e.into_inner())
            .epoch = epoch;
    }

    /// Ask the server to stop. Idempotent, synchronous up to queueing the teardown, and needs
    /// no tokio runtime and no async context: it is what `Drop` calls.
    ///
    /// In order: (0) the call table's stop flag is set and the library's admission closes
    /// (`aster_server_close_admission`, synchronous and non-blocking: nothing new is admitted from
    /// here on); (1) the handler registry closes and its handlers are cancelled and aborted
    /// (one lock, so a handler registered concurrently is either collected here or refused);
    /// (2) one teardown job goes to the reserve lane, which destroys the library server (ABI
    /// 9.21: admission closes, parked reads and the poll wake, held calls end `CANCELLED`
    /// "server closed" through the terminal arbitration), joins the poller, wakes the capacity
    /// waiters and then signals completion. The destroy's result is handled, not discarded.
    fn request_stop(self: &Arc<Self>) {
        if self.stop.swap(true, Ordering::AcqRel) {
            return;
        }
        self.core.begin_stop();
        // The library's admission closes here, on the caller's thread (ABI 9.28, brief decision
        // 21): readiness false and the native ingress sealed, so no call is admitted from now
        // on, built-in services included, however long the teardown below waits for a thread.
        // It does not block (no join, no callback), so it is safe in `Drop` on any thread. A
        // refusal is the runtime or server already gone, which is the state it asks for.
        if let Err(e) = self.core.server.get().close_admission() {
            if !matches!(e.status, Status::NotFound | Status::AlreadyClosed) {
                tracing::warn!(error = %e.message, "aster_server_close_admission failed");
            }
        }
        // A held poller must not outlive the stop: the teardown joins it.
        self.poll_gate.open();
        let live = lock(&self.live).close();
        for l in live {
            l.cancel();
        }
        self.teardowns.fetch_add(1, Ordering::AcqRel);
        let state = self.clone();
        let queued = crate::bridge::pool::pool().reserve(move || {
            let _signal = SetOnDrop(state.stopped.clone());
            state.teardown_gate.pass();
            match state.core.server.get().destroy() {
                Ok(()) => {}
                // Already gone: the runtime closed first.
                Err(e) if matches!(e.status, Status::NotFound | Status::AlreadyClosed) => {}
                Err(e) => tracing::warn!(error = %e.message, "aster_server_destroy failed"),
            }
            let poller = lock(&state.poller).take();
            if let Some(poller) = poller {
                if poller.join().is_err() {
                    tracing::error!("the server's poller panicked");
                }
            }
            // The destroy cleared readiness; the listener goes before the node's runtime does.
            if let Some(health) = &state.health {
                health.stop_blocking();
            }
            state.core.close_waiters();
            // The session instances are the consumer's code: they are dropped here, on a plain
            // pool thread after everything that could still call them has stopped, never on the
            // thread that dropped the server.
            let sessions: Vec<_> = lock(&state.sessions).drain().map(|(_, r)| r).collect();
            drop(sessions);
        });
        if !queued {
            // No thread could take the teardown (the reservation makes this unreachable). Say
            // so, and release the waiters rather than leave them hanging.
            tracing::error!("the server's teardown could not be queued");
            self.core.close_waiters();
            self.stopped.set();
        }
    }
}

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

fn unix_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as i64)
}

/// However the poller ends, the serving is over: the stop path runs (idempotent, so a poller
/// that ended because a stop was requested changes nothing). Without this a poller that
/// returned or panicked on its own would leave a server that accepts calls nothing delivers,
/// and nothing waiting on [`AsterServer::finished`] would wake.
struct PollerExit(Arc<Dispatch>);

impl Drop for PollerExit {
    fn drop(&mut self) {
        self.0.request_stop();
    }
}

fn poll_loop(state: Arc<Dispatch>) {
    let _exit = PollerExit(state.clone());
    while !state.stop.load(Ordering::Acquire) {
        state.poll_gate.pass();
        match state.poller_fault.load(Ordering::Acquire) {
            POLLER_RETURN => return,
            POLLER_PANIC => panic!("the poller was made to panic (test hook)"),
            _ => {}
        }
        // A closed runtime polls as empty without waiting: the serving is over, and a loop that
        // went on would spin. The same stop request ends it and releases whoever waits.
        if state.rt.is_closing() {
            state.request_stop();
            break;
        }
        let events = state.core.server.get().poll(POLL_BATCH, POLL_SLICE_MS);
        for ev in events {
            // A panic while handling one event must not end the loop: the server would go on
            // accepting calls that nothing delivers.
            let handled =
                std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| on_event(&state, &ev)));
            if handled.is_err() {
                tracing::error!(
                    call_id = ev.call_id,
                    "a dispatch event panicked; the call is abandoned"
                );
                let _ = state.core.server.get().dispatch_abandon(ev.call_id);
            }
        }
    }
}

fn text(ptr: *const u8, len: u32) -> String {
    if ptr.is_null() || len == 0 {
        return String::new();
    }
    // SAFETY: the event leases `len` bytes at `ptr` until its buffer is released, which the
    // caller does after copying.
    String::from_utf8_lossy(unsafe { std::slice::from_raw_parts(ptr, len as usize) }).into_owned()
}

fn on_event(state: &Arc<Dispatch>, ev: &sys::aster_dispatch_event_t) {
    let server = state.core.server.get();
    match u32::from(ev.kind) {
        sys::ASTER_DISPATCH_EVENT_CALL => on_call(state, ev),
        sys::ASTER_DISPATCH_EVENT_RESPONSE_WRITABLE => {
            state.core.capacity_event(ev.call_id, true);
        }
        sys::ASTER_DISPATCH_EVENT_RESPONSE_CLOSED => {
            state.core.capacity_event(ev.call_id, false);
        }
        sys::ASTER_DISPATCH_EVENT_CANCELLED => {
            // The peer cancelled, or the library already answered (deadline, corrupt request).
            let live = lock(&state.live).by_call.remove(&ev.call_id);
            if let Some(live) = live {
                // A peer cancel (or the stream failing under the call) drops the handler, as a
                // deadline does, whatever the pattern (native `aster/src/rpc/server.rs`,
                // "peer cancel ... drops the handler"). The flag is set first, for whatever the
                // handler spawned.
                live.cancelled.set();
                live.abort.abort();
            }
        }
        sys::ASTER_DISPATCH_EVENT_SESSION_CLOSED => {
            // The session was reaped: its instance goes, off the poller (its `Drop` is the
            // consumer's code).
            let record = lock(&state.sessions).remove(&ev.session_key);
            if let Some(record) = record {
                state.handle.spawn(async move { drop(record) });
            }
            if ev.buffer != 0 {
                server.release_buffer(ev.buffer);
            }
        }
        // Connection bookkeeping and non-RPC connections are phase C: release what
        // the event carries and move on.
        _ => {
            if ev.buffer != 0 {
                server.release_buffer(ev.buffer);
            }
        }
    }
}

fn on_call(state: &Arc<Dispatch>, ev: &sys::aster_dispatch_event_t) {
    let server = state.core.server.get();
    let request = if ev.request_ptr.is_null() || ev.request_len == 0 {
        Vec::new()
    } else {
        // SAFETY: leased until `release_buffer` below.
        unsafe { std::slice::from_raw_parts(ev.request_ptr, ev.request_len as usize) }.to_vec()
    };
    let principal = text(ev.peer_ptr, ev.peer_len);
    if ev.buffer != 0 {
        server.release_buffer(ev.buffer);
    }
    let call_id = ev.call_id;
    let surface = {
        let guard = state.services.read().unwrap_or_else(|e| e.into_inner());
        (guard.epoch, guard.services.clone())
    };
    // A call routed under another surface than the current one: its index means nothing here.
    // It is ended (`INTERNAL` "handler dropped call"), never given to a service that happens to
    // sit at the same index.
    let (epoch, services) = surface;
    if ev.surface_epoch != epoch {
        abandon(state, call_id);
        return;
    }
    let Some(registered) = services.get(ev.service_idx as usize) else {
        abandon(state, call_id);
        return;
    };
    let Some((method, pattern)) = registered.methods.get(ev.method_idx as usize).cloned() else {
        abandon(state, call_id);
        return;
    };
    // Metadata and attributes are separate reads; a call that is already over has neither.
    let metadata = if ev.flags & sys::ASTER_DISPATCH_FLAG_HAS_METADATA != 0 {
        match server.dispatch_metadata(call_id) {
            Ok(kv) => decode_kv(&kv),
            Err(e) => return read_failed(state, call_id, &e),
        }
    } else {
        Vec::new()
    };
    let attributes: HashMap<String, String> =
        if ev.flags & sys::ASTER_DISPATCH_FLAG_HAS_ATTRIBUTES != 0 {
            match server.dispatch_attributes(call_id) {
                Ok(kv) => decode_kv(&kv).into_iter().collect(),
                Err(e) => return read_failed(state, call_id, &e),
            }
        } else {
            HashMap::new()
        };
    let deadline = (ev.deadline_unix_ms > 0).then(|| {
        let left = (ev.deadline_unix_ms - unix_ms()).max(0) as u64;
        Instant::now() + Duration::from_millis(left)
    });
    let header = StreamHeader {
        service: registered.name.clone(),
        method: method.clone(),
        version: registered.svc.version(),
        call_id: ev.wire_call_id,
        deadline: 0,
        serialization_mode: 0,
        metadata_keys: metadata.iter().map(|(k, _)| k.clone()).collect(),
        metadata_values: metadata.into_iter().map(|(_, v)| v).collect(),
        session_id: ev.session_id as i32,
    };
    let cancelled = Arc::new(super::server::CancelFlag::default());
    // A forwarded call's identity is read once, while the call is live; the library produces
    // it only for a token that passed verification.
    let forwarded = if ev.flags & sys::ASTER_DISPATCH_FLAG_ON_BEHALF_OF != 0 {
        match server.dispatch_on_behalf_of(call_id) {
            Ok(kv) => {
                let roles = attributes
                    .get("aster.role")
                    .map(|r| {
                        r.split(',')
                            .filter(|s| !s.is_empty())
                            .map(str::to_owned)
                            .collect()
                    })
                    .unwrap_or_default();
                super::identity::ForwardedIdentity::from_kv(&decode_kv(&kv), roles)
            }
            Err(e) => return read_failed(state, call_id, &e),
        }
    } else {
        None
    };
    // The caller's trace context, read once while the call is live: the handler's future runs
    // under it, so its outbound calls continue the caller's trace.
    let pass = if ev.flags
        & (sys::ASTER_DISPATCH_FLAG_HAS_INBOUND_TRACE | sys::ASTER_DISPATCH_FLAG_HAS_TRACE)
        != 0
    {
        let inbound = if ev.flags & sys::ASTER_DISPATCH_FLAG_HAS_INBOUND_TRACE != 0 {
            match server.dispatch_inbound_trace(call_id) {
                Ok(kv) => decode_kv(&kv),
                Err(e) => return read_failed(state, call_id, &e),
            }
        } else {
            Vec::new()
        };
        let span = if ev.flags & sys::ASTER_DISPATCH_FLAG_HAS_TRACE != 0 {
            server
                .dispatch_trace_context(call_id)
                .ok()
                .and_then(|c| super::trace::TraceContext::from_server_span(&c))
        } else {
            None
        };
        super::trace::pass_of(&inbound, span)
    } else {
        None
    };
    // The event's peer is the principal; when the library resolved a principal other than the
    // transport's caller (a forwarded call, `ASTER_DISPATCH_FLAG_HAS_PRINCIPAL`), the transport
    // peer is read once, while the call is live (`aster_dispatch_identity`).
    let peer = if ev.flags & sys::ASTER_DISPATCH_FLAG_HAS_PRINCIPAL != 0 {
        match server.identity(call_id) {
            Ok(identity) => String::from_utf8_lossy(&identity.peer).into_owned(),
            Err(e) => return read_failed(state, call_id, &e),
        }
    } else {
        principal.clone()
    };
    let ctx = CallContext::new(
        header,
        peer,
        principal,
        attributes,
        deadline,
        cancelled.clone(),
        forwarded,
    )
    .with_provenance(super::server::PeerProvenance::from_flags(ev.flags))
    .served_by(Arc::downgrade(&state.core), call_id);
    let call = Call::new(state.core.clone(), call_id, pattern, ctx, request);
    // A session-scoped service's instance is the session's: the record is registered here (the
    // poller sees a session's first call before its close), the instance built by the first
    // call's task.
    let record = registered.factory.as_ref().map(|_| {
        lock(&state.sessions)
            .entry(ev.session_key)
            .or_insert_with(|| {
                Arc::new(SessionRecord {
                    instance: std::sync::OnceLock::new(),
                })
            })
            .clone()
    });
    let svc = registered.svc.clone();
    let factory = registered.factory.clone();
    let task_state = state.clone();
    // Registered before the task can finish, so its entry is removed by the task itself.
    let mut live = lock(&state.live);
    if live.closed {
        // A stop was requested: this call gets no handler. Its `Call` was never built, so the
        // library's destroy ends it as it ends every held call.
        return;
    }
    let task = state.handle.spawn(async move {
        // Removes the entry however the task ends: it returns, panics or is aborted.
        let _entry = LiveEntry(task_state, call_id);
        super::trace::scoped(pass, async move {
            match (record, factory) {
                (Some(record), Some(factory)) => {
                    let instance = record.instance.get_or_init(|| factory()).clone();
                    instance.dispatch(&method, call).await;
                }
                _ => svc.dispatch(&method, call).await,
            }
        })
        .await
    });
    live.by_call.insert(
        call_id,
        Live {
            cancelled,
            abort: task.abort_handle(),
        },
    );
}

/// A running handler's entry in `Dispatch::live`, removed when its task ends in any way.
struct LiveEntry(Arc<Dispatch>, u64);

impl Drop for LiveEntry {
    fn drop(&mut self) {
        lock(&self.0.live).by_call.remove(&self.1);
    }
}

/// A per-call read failed while the call was being set up. A call that is over (the peer
/// cancelled it, the deadline passed, the server closed) needs nothing; any other failure leaves
/// a live call no handler will ever answer, so it is ended (`INTERNAL`) now rather than held
/// until its deadline or the server's destroy. Abandoning is idempotent.
fn read_failed(state: &Arc<Dispatch>, call_id: u64, e: &crate::abi::core::Error) {
    if !matches!(
        e.status,
        Status::NotFound | Status::AlreadyClosed | Status::Cancelled
    ) {
        abandon(state, call_id);
    }
}

fn abandon(state: &Arc<Dispatch>, call_id: u64) {
    let _ = state.core.server.get().dispatch_abandon(call_id);
}

/// A node serving registered services over `aster/1`.
pub struct AsterServer {
    node: Node,
    state: Arc<Dispatch>,
    /// The server's enrollment when the configuration installs one.
    enrollment: Option<crate::enrollment::Enrollment>,
}

impl AsterServer {
    /// Create an invite from explicit settings with this server's issuer (`[enrollment.issuer]
    /// delegation_file`). Hand [`CreatedInvite::ticket`](crate::enrollment::CreatedInvite::ticket)
    /// to the new node; it is a secret until the invite is used up or expires. Forwards to
    /// [`Enrollment::create_invite`](crate::enrollment::Enrollment::create_invite), which lists
    /// the refusals: `InvalidArgument` for no issuer or the library's own `INVALID_ARGUMENT`;
    /// claims beyond the delegation (`PERMISSION_DENIED`) and a failing record store are
    /// `Transport` errors that keep the library's status for `abi_failure()`. (The named-profile
    /// `invite` shortcut is not in this build.)
    pub async fn create_invite(
        &self,
        invite: crate::enrollment::Invite,
    ) -> Result<crate::enrollment::CreatedInvite> {
        match &self.enrollment {
            Some(enrollment) => enrollment.create_invite(invite).await,
            None => Err(Error::InvalidArgument(
                "invites need an issuer: set [enrollment.issuer] delegation_file".into(),
            )),
        }
    }

    /// Every invite record this server's issuer holds, used up and expired ones included; never
    /// the token or ticket. Forwards to
    /// [`Enrollment::invites`](crate::enrollment::Enrollment::invites); without an issuer it
    /// refuses as [`create_invite`](Self::create_invite) does.
    pub async fn invites(&self) -> Result<Vec<crate::enrollment::InviteRecord>> {
        match &self.enrollment {
            Some(enrollment) => enrollment.invites().await,
            None => Err(Error::InvalidArgument(
                "invites need an issuer: set [enrollment.issuer] delegation_file".into(),
            )),
        }
    }

    /// The [`Enrollment`](crate::enrollment::Enrollment) installed from `[enrollment]`, or `None`
    /// when enrollment is off. Use it to check peers and follow revocations.
    pub fn enrollment(&self) -> Option<&crate::enrollment::Enrollment> {
        self.enrollment.as_ref()
    }

    /// Successful invite redemptions, for polling instead of `on_invite_redeemed`; `None`
    /// without an issuer. The first call starts a task that waits on the library's redemption
    /// queue (`aster_enrollment_next_redemption`) until the server stops; every receiver gets
    /// every redemption from the queue's start (see [`InviteRedemptions`](crate::enrollment::InviteRedemptions)).
    pub fn invite_redemptions(&self) -> Option<crate::enrollment::InviteRedemptions> {
        self.node.issuer_info().ok().flatten()?;
        let mut pump_state = lock(&self.state.redemptions);
        let rx = match &*pump_state {
            RedemptionPump::Running(sender) => sender.subscribe(),
            RedemptionPump::Ended => {
                // The pump is gone: a receiver that starts closed.
                let (_, rx) = tokio::sync::broadcast::channel(1);
                rx
            }
            RedemptionPump::NotStarted => {
                let (sender, rx) =
                    tokio::sync::broadcast::channel(crate::invites::REDEMPTION_CAPACITY);
                let pump = sender.clone();
                let node = self.node.clone();
                let state = self.state.clone();
                // The pump holds the node, not the server: it ends when the server's stop
                // completes (dropping the pending operation cancels it), the library says there
                // is no more, or a read fails; whichever ends it, the sender is dropped so the
                // receivers see `Closed`.
                self.state.handle.spawn(async move {
                    let rt = node.inner.rt.clone();
                    let wait = async {
                        loop {
                            let Some(enrollment) = &node.inner.enrollment else {
                                return;
                            };
                            let done = rt
                                .operation(
                                    |_runtime, user_data| enrollment.next_redemption(user_data),
                                    sys::ASTER_EVENT_ENROLLMENT_RESULT,
                                    None,
                                    Context::Other,
                                )
                                .await;
                            let Ok(done) = done else { return };
                            match crate::invites::Redemption::from_json(&done.data) {
                                Ok(item) => {
                                    // No receiver is not an error. As native's broadcast, what
                                    // is reported while none is subscribed is not kept.
                                    let _ = pump.send(item);
                                }
                                Err(e) => {
                                    tracing::error!(error = %e, "malformed invite redemption; the redemption stream ends");
                                    return;
                                }
                            }
                        }
                    };
                    crate::bridge::either(wait, state.stopped.wait()).await;
                    *lock(&state.redemptions) = RedemptionPump::Ended;
                    drop(pump);
                });
                *pump_state = RedemptionPump::Running(sender);
                rx
            }
        };
        Some(crate::enrollment::InviteRedemptions::new(rx))
    }

    /// Replace this server's `[enrollment] replicas` while it runs, for example to add a peer
    /// deployed after the server started: it enrolls with the new list, synchronizes the fleet
    /// namespace from the first replica that completes, and maintains the new list from then on
    /// (`aster_enrollment_replace_replicas`). `InvalidArgument` for an empty or invalid list or
    /// without enrollment; `Unavailable`-shaped failures keep the previous list.
    pub async fn replace_policy_replicas(
        &self,
        replicas: &[String],
    ) -> Result<crate::enrollment::ReplicaAttachment> {
        match &self.enrollment {
            Some(enrollment) => enrollment.replace_policy_replicas(replicas).await,
            None => Err(Error::InvalidArgument(
                "enrollment is not configured on this server".into(),
            )),
        }
    }

    /// Start building a server.
    pub fn builder() -> AsterServerBuilder {
        AsterServerBuilder {
            services: Vec::new(),
            session_services: Vec::new(),
            config: None,
            identity: None,
            persistent: None,
            relay: None,
            discovery: None,
            hooks: None,
            max_sessions_per_connection: None,
            response_buffer_bytes: None,
            handler_timeout: None,
            deferred: false,
            audit: None,
            strict: None,
            runtime: None,
            attachments: Vec::new(),
            health: None,
            attributes: None,
        }
    }

    /// This server's connectable address as an `aster1...` ticket. Hand it to a client
    /// (`Ticket::from_base58`). It carries no credential.
    pub fn address(&self) -> Result<String> {
        Ticket::from_node_addr(&self.node.addr(), Credential::Open)?.to_base58()
    }

    /// This server's [`NodeId`].
    pub fn id(&self) -> NodeId {
        self.node.id()
    }

    /// The underlying [`Node`].
    pub fn node(&self) -> &Node {
        &self.node
    }

    /// The live strict outbound admission control this server started with
    /// ([`AsterServerBuilder::strict_admission`]); `None` without the policy.
    pub fn strict_admission(&self) -> Option<crate::gate::Gate> {
        self.node.strict_admission()
    }

    /// A channel for this server's own outbound calls: peer selection under the node config's
    /// `[connect]` and `endpoint_addr`.
    ///
    /// - Started on first use and kept by the server; the registry doc (`[connect] registry`)
    ///   is joined then, and calls answer "candidates pending" until it loads. Every channel
    ///   returned shares that state.
    /// - Each candidate is admitted through this server's enrollment, and locality ranking uses
    ///   its own credential. Without enrollment, published fields count only with
    ///   `trust_published = "unverified"`.
    /// - Always selection: a lone `endpoint_addr` is one static candidate with the selection
    ///   defaults, since an override may add `endpoint_addrs` later.
    /// - This node is never its own candidate.
    ///
    /// Fails when the `[connect]` in force is invalid for selection or the registry cannot be
    /// joined (`InvalidArgument`); the next call tries again.
    ///
    /// The `[connect]` in force is the one the server started with; it cannot be changed
    /// while the server runs.
    pub async fn channel(&self) -> Result<crate::connect::Channel> {
        Ok(crate::connect::Channel::from(self.selection().await?))
    }

    async fn selection(&self) -> Result<crate::connect::Selection> {
        let core = self.state.core.clone();
        let channel = self
            .node
            .inner
            .rt
            .blocking(Spec::call(0), Context::Start, move || {
                core.server.get().channel_from_server()
            })
            .await?;
        Ok(crate::connect::Selection::from_channel(&self.node, channel))
    }

    /// What [`channel`](Self::channel)'s selection would do for `service`: each candidate and
    /// why it is or is not eligible, without calling anything. Node ids and fields: log it
    /// locally, never return it to a caller.
    pub async fn explain_selection(
        &self,
        service: &str,
    ) -> Result<crate::connect::SelectionReport> {
        self.selection().await?.explain(service, None).await
    }

    /// The health/readiness/metrics HTTP listener, when enabled by the config's `[health]` keys
    /// or [`AsterServerBuilder::health`]. Use its [`addr`](crate::ops::HealthServer::addr) for
    /// the bound port, and [`check`](crate::ops::HealthServer::check) to gate readiness on a
    /// dependency.
    pub fn health(&self) -> Option<&crate::ops::HealthServer> {
        self.state.health.as_ref()
    }

    /// Whether a surface is active. Always [`Active`](super::SurfaceState::Active) for a server
    /// built without [`deferred_surface`](AsterServerBuilder::deferred_surface).
    pub fn surface_state(&self) -> super::SurfaceState {
        if !self.state.deferred || self.state.surface_active.load(Ordering::Acquire) {
            super::SurfaceState::Active
        } else {
            super::SurfaceState::Inactive
        }
    }

    fn require_deferred(&self) -> Result<()> {
        if self.state.deferred {
            return Ok(());
        }
        Err(Error::rpc(
            super::StatusCode::FailedPrecondition,
            "this AsterServer serves its services from start; build it with \
             deferred_surface() to activate an rpc surface later",
        ))
    }

    /// Activate `surface`: install its services and report ready, as one step. Returns once the
    /// services are callable; on error the server is as it was before the call.
    ///
    /// Fails with `FAILED_PRECONDITION` unless the server was built with
    /// [`deferred_surface()`](AsterServerBuilder::deferred_surface) or when a surface is already
    /// active (surfaces are immutable: deactivate first), and with `InvalidArgument` when the
    /// surface is empty or names a service twice.
    pub async fn activate(&self, surface: super::RpcSurface) -> Result<super::SurfaceActivation> {
        self.require_deferred()?;
        let state = &self.state;
        let gate = state.surface_gate.clone().lock_owned().await;
        if state.surface_active.load(Ordering::Acquire) {
            return Err(Error::rpc(
                super::StatusCode::FailedPrecondition,
                "an rpc surface is already active; deactivate it first",
            ));
        }
        let registered = register_services(&surface.services, &surface.sessions)?;
        if registered.is_empty() {
            return Err(Error::InvalidArgument(
                "an rpc surface needs at least one service".into(),
            ));
        }
        let services: Vec<(String, i32)> = registered
            .iter()
            .map(|r| (r.name.clone(), r.svc.version()))
            .collect();
        let mut json = vec![b'['];
        for (i, r) in registered.iter().enumerate() {
            if i > 0 {
                json.push(b',');
            }
            json.extend_from_slice(&r.json);
        }
        json.push(b']');
        // The whole operation is one pool job, which owns the gate: a job still queued when the
        // caller gives up is removed and changes nothing; one that has begun runs to the end,
        // state included, so the library and this crate never disagree about the surface.
        let me = state.clone();
        state
            .rt
            .blocking(Spec::io(0), Context::Serve, move || {
                let _gate = gate;
                let server = me.core.server.get();
                let epoch = server.surface_epoch()?;
                // Installed before the library routes to it, so a call the activation admits
                // finds its service; withdrawn again when the activation fails.
                me.set_surface(epoch + 1, registered);
                match server.activate(&json) {
                    Ok(()) => {
                        // One activation at a time, so the library's epoch is the one installed.
                        let actual = server.surface_epoch().unwrap_or(epoch + 1);
                        if actual != epoch + 1 {
                            tracing::error!(expected = epoch + 1, actual, "surface epoch skew");
                            me.set_epoch(actual);
                        }
                        me.surface_active.store(true, Ordering::Release);
                        Ok(())
                    }
                    Err(e) => {
                        me.set_surface(epoch, Vec::new());
                        Err(e)
                    }
                }
            })
            .await?;
        Ok(super::SurfaceActivation { services })
    }

    /// Stop the active surface, if any: report not ready, then stop dispatching to it (later
    /// calls answer `UNAVAILABLE`; calls already running finish). The node stays up. A no-op
    /// when nothing is active; `FAILED_PRECONDITION` on a server that is not deferred.
    ///
    /// Calls the library routed to the surface but this crate had not yet taken from its queue
    /// are ended (`INTERNAL` "handler dropped call"). Cancel-safe in the
    /// sense of [`activate`](Self::activate): once the library's withdrawal has begun it is
    /// completed, state included.
    pub async fn deactivate(&self) -> Result<()> {
        self.require_deferred()?;
        let state = &self.state;
        let gate = state.surface_gate.clone().lock_owned().await;
        if !state.surface_active.load(Ordering::Acquire) {
            return Ok(());
        }
        let me = state.clone();
        state
            .rt
            .blocking(Spec::io(0), Context::Serve, move || {
                let _gate = gate;
                let server = me.core.server.get();
                // The surface is withdrawn here before the library stops routing to it: from
                // this point a call the library routed under it (epoch mismatch) is ended by
                // `on_call`, never run against the services being withdrawn. Restored if the
                // library refuses.
                let before = {
                    let mut surface = me.services.write().unwrap_or_else(|e| e.into_inner());
                    std::mem::replace(
                        &mut *surface,
                        Surface {
                            epoch: WITHDRAWING_EPOCH,
                            services: Arc::new(Vec::new()),
                        },
                    )
                };
                if let Err(e) = server.deactivate() {
                    *me.services.write().unwrap_or_else(|e| e.into_inner()) = before;
                    return Err(e);
                }
                me.surface_active.store(false, Ordering::Release);
                me.set_surface(server.surface_epoch().unwrap_or(0), Vec::new());
                // The session instances go with the surface (a fresh activation builds fresh
                // ones); they are the consumer's code, so they drop off this worker.
                let sessions: Vec<_> = lock(&me.sessions).drain().map(|(_, r)| r).collect();
                me.handle.spawn(async move { drop(sessions) });
                Ok(())
            })
            .await
    }

    /// The peers connected now and a receiver of every change after them, taken together so no
    /// peer falls between the two . After
    /// [`Lagged`](tokio::sync::broadcast::error::RecvError::Lagged) take a new pair. A server
    /// that is stopping returns no peers and a receiver that has ended.
    pub fn peer_events(
        &self,
    ) -> (
        Vec<super::peers::PeerSnapshot>,
        super::peers::PeerEventReceiver,
    ) {
        match self.state.core.server.get().peer_events() {
            Ok((events, snapshot)) => (
                super::peers::snapshot_from_json(&snapshot),
                super::peers::PeerEventReceiver::new(self.node.inner.rt.clone(), events),
            ),
            Err(_) => (Vec::new(), super::peers::PeerEventReceiver::ended()),
        }
    }

    /// How many handlers are running now (diagnostics and tests): an entry per call whose
    /// handler task has not ended, however it ended.
    #[doc(hidden)]
    pub fn running_handlers(&self) -> usize {
        lock(&self.state.live).by_call.len()
    }

    /// Resolves when this server's serving has ended, without owning or stopping it: the node
    /// was shut down through any clone, or this server's stop completed (by `shutdown`, `drain`,
    /// a cancelled `run`, or the poller ending unexpectedly, which drives the same stop). It is
    /// what [`run`](Self::run) waits on.
    ///
    /// * **Non-owning and cancel-safe.** The future holds only the stop and node-close signals,
    ///   not the server and not a borrow of it: dropping it, or never polling it, changes
    ///   nothing, and any number of waiters all wake. It does not stop the server and does not
    ///   keep it armed.
    /// * **Intended use.** An owner that must keep the server for [`shutdown`](Self::shutdown) or
    ///   [`drain`](Self::drain) (both consume it) races `finished()` against its own stop signal
    ///   in one task, for example with `select!`, and calls `shutdown` when its signal wins.
    ///   Calling `shutdown` or `drain` yourself ends the serving too, but those consume the
    ///   server, so another task's waiter is what sees that.
    /// * **What it is not.** It resolves on the end of serving, not on the node's or a shared
    ///   runtime's close: a stop alone (a dropped server, an unexpected poller exit) leaves the
    ///   node and its runtime open, and a retained [`Node`] stays usable. Deactivating a
    ///   deferred surface alone is not an end. It does not replace the completion of
    ///   `shutdown` or `drain`.
    ///
    /// (Native `AsterServer::run` waits on its private `ServerHandle::wait_loops`, which the
    /// loops end when the node closes or the handle aborts; `ServerHandle::joined` consumes the
    /// handle. `aster/src/rpc/runtime.rs:2126`, `aster/src/rpc/server.rs:2651`.)
    pub fn finished(&self) -> impl std::future::Future<Output = ()> + Send + 'static {
        let node = self.node.clone();
        let stopped = self.state.stopped.clone();
        async move { crate::bridge::either(node.closed(), stopped.wait()).await }
    }

    /// Serve until the serving ends ([`finished`](Self::finished)): the node is shut down through
    /// any clone, or this server's stop completes. The server stays armed while it runs:
    /// dropping this future drops the server, which stops serving (a cancelled `run` leaves no
    /// server behind).
    pub async fn run(self) {
        // `self` is held to the end of the wait, so the owner stays armed.
        self.finished().await;
        drop(self);
    }

    /// Make the poller end by itself, as if it had returned or panicked (tests only): the stop
    /// path must run and wake [`finished`](Self::finished). It takes effect at the poller's next
    /// pass, and a held poller ([`hold_poller`](Self::hold_poller)) acts on it once released.
    #[doc(hidden)]
    pub fn fail_poller(&self, panic: bool) {
        let fault = if panic { POLLER_PANIC } else { POLLER_RETURN };
        self.state.poller_fault.store(fault, Ordering::Release);
    }

    /// Park the poller until the returned guard drops; returns once it is parked. A call the
    /// library routes meanwhile waits in its ring (tests only).
    #[doc(hidden)]
    pub fn hold_poller(&self) -> PollerHold {
        self.state.poll_gate.hold();
        PollerHold(self.state.clone())
    }

    /// Park the teardown of a later stop before it destroys the library server, until the guard
    /// drops (tests only). Drop the server, look at the state the stop alone left, then drop
    /// the guard.
    #[doc(hidden)]
    pub fn hold_teardown(&self) -> TeardownHold {
        self.state.teardown_gate.set(true);
        TeardownHold(self.state.clone())
    }

    /// How many calls the library's server holds now, routed and not yet finished (tests only).
    #[doc(hidden)]
    pub fn library_live_calls(&self) -> u64 {
        self.state.core.server.get().live_calls()
    }

    /// The epoch the library reports for the latest activation (0: none yet; tests only).
    #[doc(hidden)]
    pub fn library_surface_epoch(&self) -> u32 {
        self.state.core.server.get().surface_epoch().unwrap_or(0)
    }

    /// The blocking pool's Read-lane jobs of this server's runtime now, `(parked, queued)`:
    /// the per-runtime view the process-wide [`blocking_pool_stats`](crate::blocking_pool_stats)
    /// cannot give while other runtimes use the pool (tests only).
    #[doc(hidden)]
    pub fn blocking_pool_counts(&self) -> (usize, usize) {
        crate::bridge::pool::runtime_read_counts(self.node.inner.rt.id())
    }

    /// A view of this server's stop for tests: it outlives the server.
    #[doc(hidden)]
    pub fn stop_probe(&self) -> StopProbe {
        StopProbe(self.state.clone())
    }

    /// Stop the dispatch loop and tear down the library server: the request is made here,
    /// synchronously, and the teardown is one job on the reserved lane that runs to the end
    /// whether or not anyone waits. Used by `Drop` and by `shutdown`.
    fn stop(&self) {
        self.state.request_stop();
    }

    /// Stop serving and cleanly shut the node down, flushing persistent state. Does not drain:
    /// calls in flight are ended (the peer sees `CANCELLED` "server closed" while the transport
    /// can deliver it); use [`drain`](Self::drain) to let them finish.
    ///
    /// **Who closes what.** The server stops itself and closes its own node,
    /// and the runtime only when the node made it: a server started without
    /// [`on_runtime`](AsterServerBuilder::on_runtime) or an audit outbox closes its private
    /// runtime, so every call and operation of it ends with `CANCELLED` "runtime closed"; a
    /// server on a [`SharedRuntime`](crate::composition::SharedRuntime) (also the runtime of an
    /// [`AuditOutbox`](crate::audit_outbox::AuditOutbox)) leaves it open, with the outbox and
    /// every sibling usable, for the runtime's owner to close last. Close and flush the outbox
    /// before this call; the order is in [`composition`](crate::composition).
    ///
    /// Cancel-safe: the stop is requested at the first poll, and the node's close is queued
    /// behind the stop's completion on a thread of its own, so dropping this future leaves both
    /// running.
    pub async fn shutdown(self) {
        self.stop();
        self.node
            .inner
            .shutdown_after(Some(self.state.stopped.clone()))
            .await;
    }

    /// Drain, then [`shutdown`](Self::shutdown): the graceful way to take a replica out of
    /// rotation.
    ///
    /// New connections are closed right after their handshake and new calls on existing
    /// connections get `UNAVAILABLE` with the `aster.draining` detail; each connection is
    /// closed as soon as it has no call in flight and no live session; in-flight calls run
    /// until `grace`, then every remaining connection is closed, which cancels them.
    pub async fn drain(self, grace: Duration) -> DrainReport {
        let rt = self.node.inner.rt.clone();
        let state = self.state.clone();
        let grace_ms = grace.as_millis().min(u128::from(u32::MAX)) as u32;
        // The drain waits for the calls in flight, up to `grace`: it parks a worker for that
        // long, on what the peers' calls are doing, which is what the call lane is for (an
        // I/O worker is for calls that wait only on the library's own work, the reserved lane
        // for releases that must never queue behind a long wait).
        let report = rt
            .blocking(Spec::call(0), Context::Serve, move || {
                state.core.server.get().drain(grace_ms)
            })
            .await;
        self.shutdown().await;
        match report {
            Ok(r) => DrainReport {
                calls_in_flight: r.calls_in_flight,
                calls_completed: r.calls_completed,
                calls_cancelled: r.calls_cancelled,
                calls_refused: r.calls_refused,
                connections_closed: r.connections_closed,
                connections_refused: r.connections_refused,
                deadline_reached: r.deadline_reached != 0,
                elapsed: Duration::from_millis(r.elapsed_ms),
            },
            Err(e) => {
                tracing::warn!(error = %e, "aster server drain failed");
                DrainReport::default()
            }
        }
    }
}

/// What a test may observe of a server's stop after the server itself is gone.
#[doc(hidden)]
pub struct StopProbe(Arc<Dispatch>);

impl StopProbe {
    /// How many stop teardowns were queued: 0 before a stop, then 1 whatever mix of `Drop`,
    /// `shutdown`, `drain` and `run` asked for it.
    pub fn teardowns_queued(&self) -> usize {
        self.0.teardowns.load(Ordering::Acquire)
    }

    /// The teardown completed: the library server is destroyed and the poller has joined.
    pub fn is_stopped(&self) -> bool {
        self.0.stopped.is_set()
    }
}

impl Drop for AsterServer {
    fn drop(&mut self) {
        // A server dropped without `shutdown` stops serving: the same request `shutdown` makes
        // (one idempotent stop path). It needs no runtime and does not block: the handlers are
        // cancelled here, the library server is destroyed on a reserved worker. The node and its
        // runtime go on until their last owner does, so a retained `Node` stays usable. No
        // graceful flush, no immediate discovery removal: `shutdown` and `drain` are the awaited
        // paths.
        self.state.request_stop();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rpc::CapabilityRequirement;

    fn live() -> Live {
        let handle = tokio::runtime::Builder::new_current_thread()
            .build()
            .expect("runtime");
        let task = handle.spawn(std::future::pending::<()>());
        Live {
            cancelled: Arc::new(crate::rpc::server::CancelFlag::default()),
            abort: task.abort_handle(),
        }
    }

    /// The registry closes and is collected in one step: what was registered comes back exactly
    /// once, and a registration that finds the set closed is refused (the call gets no handler).
    #[test]
    fn closing_the_live_set_collects_its_handlers_once_and_refuses_later_ones() {
        let mut set = LiveSet::default();
        set.by_call.insert(1, live());
        set.by_call.insert(2, live());
        assert!(!set.closed);
        let collected = set.close();
        assert_eq!(collected.len(), 2);
        assert!(set.closed && set.by_call.is_empty());
        assert!(set.close().is_empty(), "a second close collects nothing");
    }

    /// A hand-written service with what a test sets, and no handler.
    struct Declared {
        raw: Option<crate::rpc::RawDescriptor>,
        requires: Option<CapabilityRequirement>,
        method_requires: Option<(&'static str, CapabilityRequirement)>,
        buffer: Option<usize>,
    }

    #[async_trait::async_trait]
    impl ServiceDispatch for Declared {
        fn name(&self) -> &str {
            "Exec"
        }
        fn version(&self) -> i32 {
            1
        }
        fn service_requires(&self) -> Option<CapabilityRequirement> {
            self.requires.clone()
        }
        fn method_requires(&self, method: &str) -> Option<CapabilityRequirement> {
            self.method_requires
                .as_ref()
                .filter(|(m, _)| *m == method)
                .map(|(_, r)| r.clone())
        }
        fn response_buffer_bytes(&self, _method: &str) -> Option<usize> {
            self.buffer
        }
        fn raw_descriptor(&self) -> Option<crate::rpc::RawDescriptor> {
            self.raw.clone()
        }
        async fn dispatch(&self, _method: &str, _call: Call) {}
    }

    fn lowered(svc: Declared, session: bool) -> serde_json::Value {
        let svc: Arc<dyn ServiceDispatch> = Arc::new(svc);
        let (shared, sessions) = if session {
            let make: Factory = {
                let svc = svc.clone();
                Arc::new(move || svc.clone())
            };
            (Vec::new(), vec![(svc, make)])
        } else {
            (vec![svc], Vec::new())
        };
        let registered = register_services(&shared, &sessions).expect("registers");
        serde_json::from_slice(&registered[0].json).expect("json")
    }

    /// The descriptor ax sends today for Exec v1 (`raw_service_descriptor` plus `iroh_only`,
    /// per-method `default_timeout` and `limits.max_frame_size`), keys and values: the lowering
    /// of the same declaration.
    #[test]
    fn a_raw_descriptor_lowers_to_the_form_ax_sends() {
        use crate::rpc::{RawDescriptor, RawMethod};
        let descriptor = RawDescriptor::new()
            .iroh_only(true)
            .method(
                RawMethod::unary("status")
                    .default_timeout(Duration::from_secs(30))
                    .max_frame_size(65536),
            )
            .method(RawMethod::server_stream("watch").max_frame_size(65536));
        let json = lowered(
            Declared {
                raw: Some(descriptor),
                requires: None,
                method_requires: None,
                buffer: None,
            },
            false,
        );
        assert_eq!(
            json,
            serde_json::json!({
                "raw_payloads": true,
                "name": "Exec",
                "version": 1,
                "scope": "shared",
                "serialization_modes": [],
                "iroh_only": true,
                "methods": [
                    {"name": "status", "pattern": "unary", "default_timeout": 30.0,
                     "limits": {"max_frame_size": 65536}},
                    {"name": "watch", "pattern": "server_stream",
                     "limits": {"max_frame_size": 65536}},
                ],
            })
        );
    }

    /// Requirements, the response buffer and the session scope come from the service and the
    /// registration, as the typed path takes them.
    #[test]
    fn a_raw_service_keeps_its_requirements_buffer_and_session_scope() {
        use crate::rpc::{require_any_of, require_role, RawDescriptor, RawMethod};
        let declared = || Declared {
            raw: Some(
                RawDescriptor::new()
                    .method(RawMethod::unary("send"))
                    .method(RawMethod::unary("count")),
            ),
            requires: Some(require_role("ax.exec")),
            method_requires: Some(("count", require_any_of(["a", "b"]))),
            buffer: Some(4096),
        };
        let json = lowered(declared(), true);
        assert_eq!(json["scope"], "session");
        assert_eq!(
            json["requires"],
            serde_json::json!({"kind": "role", "roles": ["ax.exec"]})
        );
        assert!(json.get("iroh_only").is_none(), "not declared, not sent");
        let (send, count) = (&json["methods"][0], &json["methods"][1]);
        assert!(send.get("requires").is_none());
        assert_eq!(
            count["requires"],
            serde_json::json!({"kind": "any_of", "roles": ["a", "b"]})
        );
        assert_eq!(
            send["limits"],
            serde_json::json!({"response_buffer_bytes": 4096})
        );
        assert_eq!(lowered(declared(), false)["scope"], "shared");
    }

    /// A zero default timeout means none and is not sent.
    #[test]
    fn a_zero_default_timeout_is_not_sent() {
        use crate::rpc::{RawDescriptor, RawMethod};
        let json = lowered(
            Declared {
                raw: Some(
                    RawDescriptor::new()
                        .method(RawMethod::unary("m").default_timeout(Duration::ZERO)),
                ),
                requires: None,
                method_requires: None,
                buffer: None,
            },
            false,
        );
        assert!(json["methods"][0].get("default_timeout").is_none());
    }
}
