//! [`Node`]: a started node, its identity and address book, and RPC connections to peers.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use aster_sys as sys;

use crate::abi::generated::{Connection, Enrollment as AbiEnrollment, Node as AbiNode};
use crate::bridge::reactor::Completion;
use crate::bridge::rt::Rt;
use crate::bridge::Latch;
use crate::config::AsterConfig;
use crate::error::{translate, Context, Error, Result};
use crate::id::{NodeAddr, NodeId};
use crate::rpc::client::RpcConnection;
use crate::ticket::Ticket;

/// A dial deadline in the ABI's whole milliseconds, rounded up (never zero for a non-zero
/// deadline; saturating).
pub(crate) fn whole_millis_up(deadline: std::time::Duration) -> u64 {
    u64::try_from(deadline.as_nanos().div_ceil(1_000_000)).unwrap_or(u64::MAX)
}

/// The start of the reason of an [`Error::Connection`] from a dial that missed its own
/// deadline ([`Node::rpc_connect_within`]).
pub const DIAL_DEADLINE_REASON: &str = "dial deadline";

/// The Aster RPC ALPN (`aster/1`).
pub const RPC_ALPN: &[u8] = b"aster/1";

/// How a node was started: enrollment is installed only for a server or a client of
/// `AsterServer` / `AsterClient`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Side {
    Plain,
    Server,
    Client,
}

impl Side {
    fn abi(self) -> u32 {
        match self {
            Side::Client => sys::ASTER_ENROLLMENT_SIDE_CLIENT,
            _ => sys::ASTER_ENROLLMENT_SIDE_SERVER,
        }
    }
}

/// A running node. Cheap to clone; clones share the node. The node ends with
/// [`shutdown`](Node::shutdown) or when the last clone and everything started from it is
/// dropped. The library runtime it runs on ends with it only when the node created that runtime
/// itself; a node started on a [`SharedRuntime`](crate::composition::SharedRuntime) leaves the
/// runtime to its owner (see [`shutdown`](Node::shutdown)).
#[derive(Clone)]
pub struct Node {
    pub(crate) inner: Arc<NodeInner>,
}

pub(crate) struct NodeInner {
    pub(crate) rt: Arc<Rt>,
    pub(crate) node: AbiNode,
    /// The enrollment the library installed on this node (`[trust]` / `[enrollment]`); `None`
    /// when the configuration leaves enrollment off.
    pub(crate) enrollment: Option<AbiEnrollment>,
    id: NodeId,
    answer_calls: bool,
    /// Whether this node created its library runtime (a private one) and so closes it at the
    /// end of its shutdown. Recorded when the node starts : a node started
    /// on a [`SharedRuntime`](crate::composition::SharedRuntime) leaves the runtime to its owner.
    owns_runtime: bool,
    /// Shutdown has begun (one caller starts it; it then runs without any caller).
    closed: AtomicBool,
    /// Shutdown is complete: the node is closed (the flush is done) and, for a node that owns its
    /// runtime, the runtime is closed.
    done: Latch,
    /// The strict outbound admission gate this node started with, for the
    /// live admit / revoke control. Dropping the node's copy does not disable
    /// the installed restriction.
    strict_gate: Option<crate::gate::Gate>,
}

impl Node {
    /// Start a node from `config`. The node is in-memory unless the config sets a persistent
    /// data directory.
    pub async fn start(config: AsterConfig) -> Result<Node> {
        Self::start_with_alpns(config, Vec::new()).await
    }

    /// Like [`start`](Node::start) but also accept inbound connections on each custom ALPN in
    /// `alpns`.
    pub async fn start_with_alpns(config: AsterConfig, alpns: Vec<Vec<u8>>) -> Result<Node> {
        Box::pin(Self::start_on(config, alpns, Side::Plain, None)).await
    }

    pub(crate) async fn start_on(
        config: AsterConfig,
        alpns: Vec<Vec<u8>>,
        side: Side,
        strict: Option<crate::gate::StrictAdmission>,
    ) -> Result<Node> {
        // Validated before the runtime exists: a bad value never creates one.
        let budget = config.runtime_options().effective_budget()?;
        let rt = Rt::with_budget(0, budget)?;
        let started = Self::start_with(&rt, &config, &alpns, side, true, strict).await;
        match started {
            Ok(node) => Ok(node),
            Err(e) => {
                // The runtime is ours alone and nothing else holds it.
                rt.close().await;
                Err(e)
            }
        }
    }

    /// Start a node on `rt`. `owns_runtime` is recorded for the node's life: `true` when the
    /// caller made `rt` for this node alone (its shutdown closes the runtime), `false` for a
    /// runtime someone else owns (its shutdown closes only the node).
    pub(crate) async fn start_with(
        rt: &Arc<Rt>,
        config: &AsterConfig,
        alpns: &[Vec<u8>],
        side: Side,
        owns_runtime: bool,
        strict: Option<crate::gate::StrictAdmission>,
    ) -> Result<Node> {
        // Enrollment decides admission; the combination is refused before
        // anything starts (the library refuses it too, on the enrolled path).
        if strict.is_some() && config.is_enrollment_enabled() {
            return Err(Error::InvalidArgument(
                "strict_admission: enrollment decides admission; the two cannot be combined".into(),
            ));
        }
        // A node started on a runtime that already exists inherits its operation budget: an
        // omitted setting is accepted, a matching explicit one too, a conflict is refused before
        // anything starts (for a runtime this call created, the two are equal by construction).
        let wanted = config.runtime_options().effective_budget()?;
        if config.runtime_max_inflight_operations.is_some()
            && wanted != rt.max_inflight_operations()
        {
            return Err(Error::InvalidArgument(format!(
                "the config sets runtime max_inflight_operations {wanted}, but the runtime the \
                 node starts on was created with {}: the runtime's owner sets it once",
                rt.max_inflight_operations()
            )));
        }
        // The gate is created and seeded before the node starts, so the
        // initial admissions are in effect for the node's first dial (a
        // client that connects at startup).
        let strict_gate = match &strict {
            Some(policy) => Some(crate::gate::Gate::seeded(rt.abi(), policy)?),
            None => None,
        };
        let mut abi = config.to_abi(alpns)?;
        if let Some(gate) = &strict_gate {
            gate.install_on(abi.owned_mut())?;
        }
        // The gate rides the config's library storage only: passing it as
        // `aster_node_start`'s gate would also install it as the INBOUND
        // gate (the ABI enables hooks and drives after_handshake from it),
        // which native strict admission is not — it is outbound only.
        let trust = match side {
            Side::Server | Side::Client => config.trust_json(),
            Side::Plain => None,
        };
        let abi_side = side.abi();
        let core = rt.core().clone();
        let cleanup: Box<dyn FnOnce(Completion) + Send> = Box::new(move |c| {
            if c.kind == sys::ASTER_EVENT_NODE_CREATED && c.handle != 0 {
                if c.related != 0 {
                    drop(AbiEnrollment::from_raw(core.clone(), c.related));
                }
                drop(AbiNode::from_raw(core, c.handle));
            }
        });
        let completion = rt
            .operation(
                move |runtime, user_data| {
                    let started = match &trust {
                        Some(json) => runtime.node_start_enrolled(
                            Some(abi.config()),
                            json,
                            abi_side,
                            user_data,
                        ),
                        None => runtime.node_start(Some(abi.config()), None, user_data),
                    };
                    // The library copied the config before returning.
                    drop(abi);
                    started
                },
                sys::ASTER_EVENT_NODE_CREATED,
                Some(cleanup),
                Context::Start,
            )
            .await?;
        let node = AbiNode::from_raw(rt.core().clone(), completion.handle);
        let enrollment = (completion.related != 0)
            .then(|| AbiEnrollment::from_raw(rt.core().clone(), completion.related));
        let id = node
            .id()
            .map_err(|e| translate(e, Context::Start))
            .and_then(|b| {
                String::from_utf8(b)
                    .map_err(|e| Error::Transport(anyhow::anyhow!("node id is not text: {e}")))
            })?;
        Ok(Node {
            inner: Arc::new(NodeInner {
                rt: rt.clone(),
                node,
                enrollment,
                id: NodeId::from_hex(id),
                answer_calls: config.answer_calls_on_dialed_connections,
                owns_runtime,
                closed: AtomicBool::new(false),
                done: Latch::default(),
                strict_gate,
            }),
        })
    }

    /// How many operations this node's runtime routes through its event poller now: a response
    /// read that waits is one. Returns to zero when nothing waits (tests only).
    #[doc(hidden)]
    pub fn pending_operations(&self) -> usize {
        self.inner.rt.routes()
    }

    /// The operation budget (`max_inflight_operations`) of the library runtime this node runs on:
    /// what the config that started it set, what the runtime it was attached to was created with,
    /// or the default (4096). A binding-runtime limit, see
    /// [`RuntimeOptions`](crate::composition::RuntimeOptions).
    pub fn max_inflight_operations(&self) -> u32 {
        self.inner.rt.max_inflight_operations()
    }

    /// This node's identity.
    pub fn id(&self) -> NodeId {
        self.inner.id.clone()
    }

    /// The live strict outbound admission control this node started with
    /// ([`AsterServerBuilder::strict_admission`](crate::rpc::AsterServerBuilder::strict_admission) /
    /// [`AsterClientBuilder::strict_admission`](crate::rpc::AsterClientBuilder::strict_admission)):
    /// [`Gate::admit`](crate::gate::Gate::admit) and
    /// [`revoke`](crate::gate::Gate::revoke) change which peers the node's
    /// future dials reach, before any packet is sent. `None` when the node
    /// started without the policy.
    pub fn strict_admission(&self) -> Option<crate::gate::Gate> {
        self.inner.strict_gate.clone()
    }

    /// This node's address (id + relay + direct addresses).
    pub fn addr(&self) -> NodeAddr {
        match self.inner.node.addr_info() {
            Ok(addr) => {
                let text = |b: Vec<u8>| String::from_utf8_lossy(&b).into_owned();
                NodeAddr {
                    node_id: NodeId::from_hex(text(addr.endpoint_id)),
                    relay_url: addr.relay_url.map(text),
                    direct_addresses: addr.direct_addresses.into_iter().map(text).collect(),
                }
            }
            // A node the library no longer knows has no address to give.
            Err(_) => NodeAddr {
                node_id: self.inner.id.clone(),
                relay_url: None,
                direct_addresses: Vec::new(),
            },
        }
    }

    /// Register a peer's address material (id + relay + direct addresses) in this node's
    /// address book, so later operations addressed by node id can reach it without discovery.
    pub fn add_node_addr(&self, addr: NodeAddr) -> Result<()> {
        let id = addr.node_id.as_str().as_bytes();
        let relay = addr.relay_url.as_deref().unwrap_or("").as_bytes();
        let direct: Vec<sys::aster_bytes_t> = addr
            .direct_addresses
            .iter()
            .map(|a| sys::aster_bytes_t {
                ptr: a.as_ptr(),
                len: a.len(),
            })
            .collect();
        let raw = sys::aster_node_addr_t {
            endpoint_id: sys::aster_bytes_t {
                ptr: id.as_ptr(),
                len: id.len(),
            },
            relay_url: sys::aster_bytes_t {
                ptr: if relay.is_empty() {
                    std::ptr::null()
                } else {
                    relay.as_ptr()
                },
                len: relay.len(),
            },
            direct_addresses: sys::aster_bytes_list_t {
                items: if direct.is_empty() {
                    std::ptr::null()
                } else {
                    direct.as_ptr()
                },
                len: direct.len(),
            },
        };
        self.inner
            .node
            .add_node_addr(&raw)
            .map_err(|e| translate(e, Context::Connect))
    }

    /// Register a peer's [`Ticket`] address material in this node's address book. Returns the
    /// peer's [`NodeId`].
    pub fn add_ticket_addr(&self, ticket: &Ticket) -> Result<NodeId> {
        let addr = ticket.to_node_addr()?;
        let id = addr.node_id.clone();
        self.add_node_addr(addr)?;
        Ok(id)
    }

    /// Open an RPC connection to `peer` on the Aster RPC ALPN (`aster/1`). The peer must be
    /// serving RPC.
    pub async fn rpc_connect(&self, peer: &NodeId) -> Result<RpcConnection> {
        self.rpc_connect_with_answer_calls(peer, self.inner.answer_calls)
            .await
    }

    /// [`rpc_connect`](Self::rpc_connect) with a deadline of its own for the dial: the
    /// connection hooks, the address and route lookup, and the handshake
    /// (`aster_connect_within`). Nothing done on the connection afterwards is bounded by it.
    ///
    /// A dial that misses its deadline is [`Error::Connection`] whose reason starts with
    /// [`DIAL_DEADLINE_REASON`] and names the peer; [`Error::is_dial_deadline`] tells it apart
    /// from a refusal or a transport failure. A zero `deadline` is
    /// [`Error::InvalidArgument`]. The deadline is rounded up to whole milliseconds (the
    /// ABI's unit), so a sub-millisecond one is 1 ms.
    pub async fn rpc_connect_within(
        &self,
        peer: &NodeId,
        deadline: std::time::Duration,
    ) -> Result<RpcConnection> {
        if deadline.is_zero() {
            return Err(Error::InvalidArgument(
                "a dial deadline must be longer than zero".into(),
            ));
        }
        let deadline_ms = whole_millis_up(deadline);
        let rt = &self.inner.rt;
        let id = peer.as_str().to_string();
        let core = rt.core().clone();
        let cleanup: Box<dyn FnOnce(Completion) + Send> = Box::new(move |c| {
            if c.kind == sys::ASTER_EVENT_CONNECTED && c.handle != 0 {
                drop(Connection::from_raw(core, c.handle));
            }
        });
        let node = &self.inner.node;
        let completion = rt
            .operation(
                |_runtime, user_data| {
                    let config = sys::aster_connect_config_t {
                        struct_size: std::mem::size_of::<sys::aster_connect_config_t>() as u32,
                        flags: 0,
                        node_id: sys::aster_bytes_t {
                            ptr: id.as_ptr(),
                            len: id.len(),
                        },
                        alpn: sys::aster_bytes_t {
                            ptr: RPC_ALPN.as_ptr(),
                            len: RPC_ALPN.len(),
                        },
                        addr: std::ptr::null(),
                    };
                    node.connect_within(&config, deadline_ms, user_data)
                },
                sys::ASTER_EVENT_CONNECTED,
                Some(cleanup),
                Context::DialWithin,
            )
            .await?;
        Ok(RpcConnection::new(
            rt.clone(),
            Connection::from_raw(rt.core().clone(), completion.handle),
        ))
    }

    /// Dial a new connection with an immutable reverse-answering choice.
    pub async fn rpc_connect_with_answer_calls(
        &self,
        peer: &NodeId,
        answer_calls: bool,
    ) -> Result<RpcConnection> {
        let rt = &self.inner.rt;
        let id = peer.as_str().to_string();
        let core = rt.core().clone();
        let cleanup: Box<dyn FnOnce(Completion) + Send> = Box::new(move |c| {
            if c.kind == sys::ASTER_EVENT_CONNECTED && c.handle != 0 {
                drop(Connection::from_raw(core, c.handle));
            }
        });
        let node = &self.inner.node;
        let completion = rt
            .operation(
                |_runtime, user_data| {
                    let config = sys::aster_connect_config_t {
                        struct_size: std::mem::size_of::<sys::aster_connect_config_t>() as u32,
                        flags: 0,
                        node_id: sys::aster_bytes_t {
                            ptr: id.as_ptr(),
                            len: id.len(),
                        },
                        alpn: sys::aster_bytes_t {
                            ptr: RPC_ALPN.as_ptr(),
                            len: RPC_ALPN.len(),
                        },
                        addr: std::ptr::null(),
                    };
                    node.connect_with_answer_calls(&config, u32::from(answer_calls), user_data)
                },
                sys::ASTER_EVENT_CONNECTED,
                Some(cleanup),
                Context::Other,
            )
            .await?;
        Ok(RpcConnection::new(
            rt.clone(),
            Connection::from_raw(rt.core().clone(), completion.handle),
        ))
    }

    /// Enroll with the server at `server` over the reciprocal handshake, as a client node
    /// started with `[trust]` / `[enrollment]` does before its first call to it: the server
    /// verifies this node's credential and this node the server's, the fleet namespace the
    /// server offers is synchronised and renewal starts (`aster_enrollment_enroll`). Returns
    /// whether the library is now renewing this node's credential. A node without enrollment
    /// has nothing to do and returns `Ok(false)`.
    ///
    /// An admission decision (the server refused this node, or this node the server) is an
    /// [`Error::Transport`] whose source downcasts to
    /// [`AdmissionError`](crate::enrollment::AdmissionError); anything else (the server cannot
    /// be reached or does not finish the handshake) is [`Error::Connection`].
    pub(crate) async fn enroll_with(&self, server: &NodeAddr) -> Result<bool> {
        if self.inner.enrollment.is_none() {
            return Ok(false);
        }
        let result = self.enroll_raw(server).await?;
        let result: serde_json::Value = serde_json::from_slice(&result).map_err(|e| {
            Error::Transport(anyhow::anyhow!(
                "enrolling with the server: unreadable result: {e}"
            ))
        })?;
        Ok(result["renewing"].as_bool().unwrap_or(false))
    }

    /// The enrollment handshake with `server`: the library's result JSON, or the failure with its
    /// meaning kept (an admission decision downcasts to
    /// [`AdmissionError`](crate::enrollment::AdmissionError); anything else is a connection
    /// error). The node must have enrollment.
    pub(crate) async fn enroll_raw(&self, server: &NodeAddr) -> Result<Vec<u8>> {
        let enrollment = self
            .inner
            .enrollment
            .as_ref()
            .expect("the caller checked for enrollment");
        let body = serde_json::to_vec(&serde_json::json!({
            "node_id": server.node_id.as_str(),
            "relay_url": server.relay_url,
            "direct_addresses": server.direct_addresses,
        }))
        .map_err(|e| Error::Transport(e.into()))?;
        let completion = self
            .inner
            .rt
            .operation_raw(
                |_runtime, user_data| enrollment.enroll(&body, user_data),
                None,
                Context::Connect,
            )
            .await?;
        if completion.kind == sys::ASTER_EVENT_ENROLLMENT_RESULT && completion.status == 0 {
            return Ok(completion.data);
        }
        let message = String::from_utf8_lossy(&completion.data).into_owned();
        Err(enroll_failure(
            completion.status,
            completion.flags,
            completion.related,
            &message,
        ))
    }

    /// Cleanly shut the node down, flushing persistent state first. Whoever created the library
    /// runtime closes it:
    ///
    /// * A node that started its own runtime (`Node::start`, and the node of an
    ///   [`AsterClient`](crate::rpc::AsterClient) or an
    ///   [`AsterServer`](crate::rpc::AsterServer) started without
    ///   [`on_runtime`](crate::rpc::AsterServerBuilder::on_runtime) or an audit outbox) closes
    ///   that runtime after the node's own close: calls and operations of the runtime end with
    ///   `CANCELLED` "runtime closed".
    /// * A node started on a [`SharedRuntime`](crate::composition::SharedRuntime) closes only
    ///   itself. The runtime, and every sibling on it (an audit outbox, a same-process
    ///   library's resources, another operation), stays usable until the `SharedRuntime`'s owner
    ///   calls [`close`](crate::composition::SharedRuntime::close).
    ///
    /// The ownership is recorded when the node starts, so a shutdown through any clone of the
    /// node, or through the server that owns it, does the same. The close runs once, to
    /// completion, on a thread of its own: dropping this future abandons only the wait, and a
    /// second or concurrent caller waits for the same completion. It makes progress when the
    /// runtime's operation budget is spent (the library admits a close beyond the budget, ABI
    /// 9.31), and a refusal because the close reserve is spent too is repeated until admitted.
    ///
    /// It returns nothing, so these are logged (`warn`, "the node's close failed") and the
    /// shutdown still completes, closing the runtime after them if the node owns it:
    ///
    /// * the runtime was closed before the node's close completed (its owner closed a
    ///   [`SharedRuntime`](crate::composition::SharedRuntime) first): `CANCELLED` "runtime
    ///   closed";
    /// * the library no longer knows the node or the runtime (`NOT_FOUND`, `ALREADY_CLOSED`);
    /// * any other refusal of `aster_node_close` to start.
    ///
    /// The library's close itself reports no failure: once started it always completes with
    /// `ASTER_EVENT_CLOSED` and `OK`. Closing an owned runtime reports nothing either; a runtime
    /// already closed is left as it is.
    pub async fn shutdown(self) {
        self.inner.shutdown().await;
    }

    /// Whether this node closes its library runtime when it shuts down (tests only).
    #[doc(hidden)]
    pub fn owns_runtime(&self) -> bool {
        self.inner.owns_runtime
    }

    /// Whether the library runtime this node runs on has begun to close (tests only).
    #[doc(hidden)]
    pub fn is_runtime_closed(&self) -> bool {
        self.inner.rt.is_closing()
    }

    /// Whether the node's shutdown is complete (for tests).
    #[doc(hidden)]
    pub fn is_shut_down(&self) -> bool {
        self.inner.done.is_set()
    }

    /// Resolves when the node is shut down through any clone.
    pub(crate) async fn closed(&self) {
        self.inner.done.wait().await;
    }
}

/// The failure of an enrollment handshake, by what the library reported:
///
/// * an admission decision (`flags` names it) is an `Error::Transport` whose source downcasts to
///   [`AdmissionError`](crate::enrollment::AdmissionError);
/// * a server that could not be reached or did not finish in time (`UNAVAILABLE` with `flags` 0,
///   and `INTERNAL` with `flags` 0, which is the library reporting the same case wrongly) is
///   `Error::Connection` with the library's message;
/// * anything else (`INVALID_ARGUMENT` for a bad address, `ABI_MISMATCH`, `ALREADY_CLOSED`, ...)
///   is the SDK's ordinary translation, so it is never read as an unreachable server or a
///   refusal.
fn enroll_failure(status: u32, flags: u32, related: u64, message: &str) -> Error {
    const WHAT: &str = "enrolling with the server";
    match crate::enrollment::AdmissionError::from_flags(flags, related, message) {
        Some(decision) => {
            let text = format!("{WHAT}: {decision}");
            Error::Transport(anyhow::Error::new(decision).context(text))
        }
        None => {
            let failure = crate::abi::core::Error {
                raw: status as i32,
                status: crate::abi::core::Status::from_raw(status as i32),
                message: format!("{WHAT}: {message}"),
                required_len: None,
            };
            match failure.status {
                // An unreachable server, or a handshake that does not finish, is `UNAVAILABLE`
                // with flags 0 (header `H:6708`).
                //
                // WORKAROUND: `INTERNAL` is the same case. The library's `enroll_error`
                // (`ffi/src/enrollment.rs:1094`, `:1102`) sends a non-admission
                // `aster::Error::Transport`, such as the handshake timeout, to `other_error`,
                // which is `INTERNAL` with flags 0, against `H:6708`. Remove this arm once the
                // library reports `UNAVAILABLE`.
                crate::abi::core::Status::Unavailable | crate::abi::core::Status::Internal => {
                    Error::Connection(failure.message)
                }
                _ => translate(failure, Context::Connect),
            }
        }
    }
}

impl NodeInner {
    /// Shut the node down and return when it is done, whoever started it. The close runs to
    /// completion on a thread of its own, independent of the caller's future: dropping that
    /// future (a `timeout` around `shutdown`) abandons only the wait, never the flush, and a
    /// second or concurrent caller waits for the same completion instead of returning early.
    pub(crate) async fn shutdown(self: &Arc<Self>) {
        self.shutdown_after(None).await;
    }

    /// [`shutdown`](Self::shutdown), the close beginning only once `after` is set (a server's
    /// stop, which must destroy the library server before the node goes).
    pub(crate) async fn shutdown_after(self: &Arc<Self>, after: Option<Arc<Latch>>) {
        if !self.closed.swap(true, Ordering::AcqRel) {
            let inner = self.clone();
            let after_for_inline = after.clone();
            let spawned = std::thread::Builder::new()
                .name("aster-node-close".into())
                .spawn(move || {
                    // A runtime of its own: the close needs only the reactor's poller thread
                    // and the pool, so it does not depend on the consumer's runtime staying up.
                    match tokio::runtime::Builder::new_current_thread()
                        .enable_time()
                        .build()
                    {
                        Ok(rt) => rt.block_on(async {
                            if let Some(after) = after {
                                after.wait().await;
                            }
                            inner.close_sequence().await
                        }),
                        Err(e) => {
                            tracing::error!(error = %e, "cannot build the node close runtime");
                            inner.done.set();
                        }
                    }
                });
            if let Err(e) = spawned {
                // No thread: run the close in this future after all (cancel-unsafe, logged).
                tracing::error!(error = %e, "cannot start the node close thread; closing inline");
                if let Some(after) = &after_for_inline {
                    after.wait().await;
                }
                self.close_sequence().await;
            }
        }
        self.done.wait().await;
    }

    async fn close_sequence(&self) {
        // The graceful close is an operation: the library flushes persistent state and
        // completes it. A failure is logged and the sequence still ends: what is left (the
        // library's registry) goes with the runtime, which only its owner closes.
        if let Err(e) = self.close_node().await {
            tracing::warn!(error = %e, "the node's close failed");
        }
        if self.owns_runtime {
            self.rt.close().await;
        }
        self.done.set();
    }

    /// The library's node close, repeated while the library refuses it for capacity.
    ///
    /// A close is admitted past the operation budget from a reserve of its own, so
    /// a refusal here means that reserve is spent by other closes: a definite local refusal,
    /// nothing started, that clears when one of them completes (a close waits on no other
    /// operation). It is never read as "closed" and never ends the sequence. Any other failure
    /// (the runtime closed under it, the node already gone) is final and returned.
    async fn close_node(&self) -> Result<()> {
        let mut pause = std::time::Duration::from_millis(1);
        loop {
            let closed = self
                .rt
                .operation(
                    |_runtime, user_data| self.node.close(user_data),
                    sys::ASTER_EVENT_CLOSED,
                    None,
                    Context::Other,
                )
                .await;
            match closed {
                Ok(_) => return Ok(()),
                Err(e) if e.is_operation_limit() => {
                    self.rt.note_close_refused();
                    tokio::time::sleep(pause).await;
                    pause = (pause * 2).min(std::time::Duration::from_millis(50));
                }
                Err(e) => return Err(e),
            }
        }
    }
}

#[cfg(all(test, aster_sdk_linked))]
mod tests {
    #[test]
    fn a_dial_deadline_rounds_up_to_whole_milliseconds() {
        use super::whole_millis_up;
        use std::time::Duration;
        assert_eq!(whole_millis_up(Duration::from_nanos(1)), 1);
        assert_eq!(whole_millis_up(Duration::from_micros(999)), 1);
        assert_eq!(whole_millis_up(Duration::from_millis(1)), 1);
        assert_eq!(whole_millis_up(Duration::from_micros(1_001)), 2);
        assert_eq!(whole_millis_up(Duration::from_millis(500)), 500);
        assert_eq!(whole_millis_up(Duration::MAX), u64::MAX);
    }

    use std::time::Duration;

    use super::*;
    use crate::audit_outbox::{AuditEvent, AuditOutbox, Destination, OutboxConfig};
    use crate::composition::SharedRuntime;
    use crate::config::RelayMode;

    fn loopback() -> AsterConfig {
        AsterConfig::builder()
            .relay(RelayMode::Disabled)
            .bind_addr("127.0.0.1:0")
            .build()
    }

    /// Fill `shared`'s whole operation budget with parked audit flushes (an outbox with one
    /// undeliverable record: a flush waits for the timeout, one operation each).
    async fn saturate(
        shared: &SharedRuntime,
        budget: usize,
    ) -> (
        tempfile::TempDir,
        AuditOutbox,
        Vec<tokio::task::JoinHandle<crate::audit_outbox::Result<()>>>,
    ) {
        let dir = tempfile::tempdir().expect("dir");
        let outbox = AuditOutbox::open_on_runtime(
            shared,
            OutboxConfig::new(
                dir.path(),
                Destination {
                    endpoint: "http://127.0.0.1:9/audit".into(),
                    receiver_identity: None,
                    authorization: None,
                },
            ),
        )
        .await
        .expect("outbox");
        outbox
            .submit(AuditEvent {
                timestamp_ms: 1,
                kind: "intent".into(),
                payload: serde_json::json!({}),
            })
            .await
            .expect("submit");
        let flushes = (0..budget)
            .map(|_| {
                let outbox = outbox.clone();
                tokio::spawn(async move { outbox.flush(Duration::from_secs(120)).await })
            })
            .collect();
        let started = std::time::Instant::now();
        while shared.rt.routes() != budget {
            assert!(
                started.elapsed() < Duration::from_secs(30),
                "{} parked of {budget}",
                shared.rt.routes()
            );
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        (dir, outbox, flushes)
    }

    /// Regression: the library's node close is an operation and needs a slot of
    /// the runtime's budget. With the budget spent by other operations the close is refused
    /// (`OPERATION_LIMIT`, nothing started), and the sequence used to discard that and report
    /// done, so a node on a runtime that stays open was never closed. The node must be closed
    /// (its handle gone from the library) when the close returns.
    #[tokio::test]
    async fn a_node_close_refused_for_capacity_still_closes_the_node() {
        let shared = SharedRuntime::start_with(
            crate::composition::RuntimeOptions::new().max_inflight_operations(3),
        )
        .expect("runtime");
        let node = Node::start_with(&shared.rt, &loopback(), &[], Side::Plain, false, None)
            .await
            .expect("node");
        let (_dir, outbox, flushes) = saturate(&shared, 3).await;
        assert!(node.inner.node.id().is_ok(), "the node is live");

        tokio::time::timeout(Duration::from_secs(30), node.clone().shutdown())
            .await
            .expect("the close made progress at saturation");

        assert!(node.is_shut_down());
        assert!(
            node.inner.node.id().is_err(),
            "the library still knows the node: its close never ran, yet the sequence is done"
        );
        assert!(!shared.rt.is_closing(), "the runtime is its owner's");
        outbox.close().await.expect("close");
        for f in flushes {
            let _ = f.await;
        }
        shared.close().await;
    }
}

#[cfg(test)]
mod enroll_failure_tests {
    use super::*;
    use crate::enrollment::AdmissionError;

    #[test]
    fn an_admission_decision_keeps_its_kind_whatever_the_status() {
        let error = enroll_failure(15, sys::ASTER_ENROLLMENT_ERROR_DENIED, 0, "no");
        match &error {
            Error::Transport(source) => assert!(matches!(
                source.downcast_ref::<AdmissionError>(),
                Some(AdmissionError::Denied { reason: None, .. })
            )),
            other => panic!("{other:?}"),
        }
    }

    /// A refused server's reason survives as typed data (C ABI 9.37), not only in the message.
    #[test]
    fn a_denial_keeps_its_reason() {
        let error = enroll_failure(
            7,
            sys::ASTER_ENROLLMENT_ERROR_DENIED,
            u64::from(sys::ASTER_DENIAL_REASON_NODE_REVOKED),
            "server revoked",
        );
        let Error::Transport(source) = &error else {
            panic!("{error:?}");
        };
        let Some(AdmissionError::Denied {
            reason: Some(reason),
            ..
        }) = source.downcast_ref::<AdmissionError>()
        else {
            panic!("{error:?}");
        };
        assert_eq!(reason.code, "node_revoked");
        assert!(reason.definite);
        // A code this SDK does not know stays a denial without a reason.
        let unknown = enroll_failure(7, sys::ASTER_ENROLLMENT_ERROR_DENIED, 999, "x");
        let Error::Transport(source) = &unknown else {
            panic!("{unknown:?}");
        };
        assert!(matches!(
            source.downcast_ref::<AdmissionError>(),
            Some(AdmissionError::Denied { reason: None, .. })
        ));
    }

    #[test]
    fn a_flagless_unavailable_or_internal_is_a_connection_error_and_other_statuses_stay_themselves()
    {
        for status in [19, 7] {
            match enroll_failure(status, 0, 0, "gone") {
                Error::Connection(m) => {
                    assert_eq!(m, "enrolling with the server: gone", "status {status}")
                }
                other => panic!("status {status}: {other:?}"),
            }
        }
        for (status, name) in [
            (12, "ASTER_STATUS_ABI_MISMATCH"),
            (3, "ASTER_STATUS_ALREADY_CLOSED"),
            (21, "ASTER_STATUS_PANIC"),
        ] {
            let error = enroll_failure(status, 0, 0, "x");
            assert!(!matches!(error, Error::Connection(_)), "{name}: {error:?}");
            assert_eq!(error.abi_failure().map(|f| f.status), Some(name));
        }
        assert!(matches!(
            enroll_failure(1, 0, 0, "bad address"),
            Error::InvalidArgument(_)
        ));
    }

    #[test]
    fn a_flagged_internal_keeps_its_admission_kind() {
        let error = enroll_failure(7, sys::ASTER_ENROLLMENT_ERROR_NOT_ADMITTED, 0, "no");
        match &error {
            Error::Transport(source) => assert!(matches!(
                source.downcast_ref::<AdmissionError>(),
                Some(AdmissionError::NotAdmitted)
            )),
            other => panic!("{other:?}"),
        }
    }
}
