//! The client side of a call: [`RpcConnection`], a live connection to a peer's RPC server, and
//! the per-call [`CallOptions`].
//!
//! A unary call goes through a library channel over the connection, which applies
//! the `[connect]` call policy; `RpcConnection::unary` is one attempt.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

use super::client_stream::{BidiSink, RequestSink, ResponseFuture, ResponseStream};
use super::codec::{SerializationMode, StreamHeader};
use super::interceptor::{Interceptor, Pipeline};
use crate::abi::generated::Connection;
use crate::bridge::pool::{pool, Spec};
use crate::bridge::rt::Rt;
use crate::connect::{Channel, ConnectConfig, Failover};
use crate::error::{translate, Context, Error, Result};
use crate::rpc::status::{status_to_error, RpcStatus, StatusCode};

/// Per-call options for the `*_with` methods. `Default` is "no options".
///
/// Each set field overrides the corresponding [`StreamHeader`] field:
/// * `session_id`: non-zero replaces `header.session_id` (and selects that session's pooled
///   stream for unary calls).
/// * `deadline`: the call's whole budget (`DEADLINE_EXCEEDED`), written into the header as
///   whole seconds rounded up. Through a [`Channel`] (every generated client) it covers
///   dialing, every attempt and the backoff between them.
/// * `metadata`: appended to the header's metadata.
/// * `serialization_mode`: replaces `header.serialization_mode`.
#[derive(Clone, Debug, Default)]
pub struct CallOptions {
    /// Session id; `0` keeps the header's.
    pub session_id: u32,
    /// The call's budget; `None` = the `[connect] deadline_ms` default, or no client deadline.
    pub deadline: Option<Duration>,
    /// Extra `(key, value)` metadata, appended to the header's.
    pub metadata: Vec<(String, String)>,
    /// Serialization-mode override.
    pub serialization_mode: Option<SerializationMode>,
    /// Narrows the choice of node for this call, ANDed with the target's selector. Only a
    /// selected channel (`[connect]` peer selection) uses it.
    pub selector: Option<crate::select::Selector>,
    /// Records which node served the call and what each attempt did.
    pub report: Option<crate::connect::CallReport>,
}

impl CallOptions {
    /// No options (same as `Default`).
    pub fn new() -> Self {
        Self::default()
    }

    /// Set the session id.
    pub fn session(mut self, session_id: u32) -> Self {
        self.session_id = session_id;
        self
    }

    /// Set the call's budget.
    pub fn deadline(mut self, deadline: Duration) -> Self {
        self.deadline = Some(deadline);
        self
    }

    /// Add one metadata entry.
    pub fn metadata(mut self, key: impl Into<String>, value: impl Into<String>) -> Self {
        self.metadata.push((key.into(), value.into()));
        self
    }

    /// Make the call on behalf of a user: attach `jwt` as the `aster-on-behalf-of` entry,
    /// replacing any earlier one. Mint an edge token with
    /// [`Node::mint_user_token`](crate::Node). The server must accept the entry
    /// (`accept_on_behalf_of`) and this node must hold `aster.gateway`.
    pub fn on_behalf_of(mut self, jwt: impl Into<String>) -> Self {
        let key = super::identity::ON_BEHALF_OF_METADATA;
        self.metadata.retain(|(k, _)| !k.eq_ignore_ascii_case(key));
        self.metadata.push((key.to_string(), jwt.into()));
        self
    }

    /// Override the serialization mode.
    pub fn serialization_mode(mut self, mode: SerializationMode) -> Self {
        self.serialization_mode = Some(mode);
        self
    }

    /// Narrow the choice of node for this call (see [`selector`](Self::selector)). ANDed with
    /// any selector set before.
    pub fn select(mut self, selector: crate::select::Selector) -> Self {
        self.selector = Some(match self.selector.take() {
            Some(earlier) => earlier.and(selector),
            None => selector,
        });
        self
    }

    /// Record which node served the call and what each attempt did (see
    /// [`CallReport`](crate::connect::CallReport)).
    pub fn report(mut self, report: &crate::connect::CallReport) -> Self {
        self.report = Some(report.clone());
        self
    }
}

/// A client connection to a peer's RPC server. Obtain one with
/// [`Node::rpc_connect`](crate::Node::rpc_connect). Cheap to clone; clones share the underlying
/// connection.
///
/// Dropping the last handle closes the connection with code 0 and no reason, unless this node
/// serves calls back on it
/// ([`AsterConfig::answer_calls_on_dialed_connections`](crate::AsterConfig::answer_calls_on_dialed_connections)):
/// the peer may still call back then, so it stays open until `close` is called, the peer
/// closes it, or the node shuts down.
#[derive(Clone)]
pub struct RpcConnection {
    pub(crate) inner: Arc<ConnInner>,
    /// The interceptors of this handle (clones made after `with_interceptor` carry them).
    pub(crate) pipeline: Pipeline,
}

pub(crate) struct ConnInner {
    pub(crate) rt: Arc<Rt>,
    pub(crate) conn: Connection,
    closed: AtomicBool,
}

impl RpcConnection {
    pub(crate) fn new(rt: Arc<Rt>, conn: Connection) -> Self {
        RpcConnection {
            inner: Arc::new(ConnInner {
                rt,
                conn,
                closed: AtomicBool::new(false),
            }),
            pipeline: Pipeline::default(),
        }
    }

    /// Add a client [`Interceptor`] (runs `on_request`/`on_response`/`on_error` around unary
    /// calls). Builder-style; it applies to this handle and the channels and clients made from
    /// it afterwards, not to other handles of the same connection.
    pub fn with_interceptor(mut self, interceptor: impl Interceptor) -> Self {
        self.pipeline.interceptors.push(Arc::new(interceptor));
        self
    }

    /// Close the connection now, for every handle to it: in-flight calls and streams fail, and
    /// the peer sees `code` and `reason` (keep the reason short; QUIC bounds it by the packet
    /// size).
    pub fn close(&self, code: u32, reason: &[u8]) {
        self.inner.closed.store(true, Ordering::Release);
        let _ = self.inner.conn.close(code, reason);
    }

    /// Unary call: send one request payload, get the response payload back. A non-OK trailer
    /// surfaces as [`Error::Rpc`]. One attempt, no retries.
    pub async fn unary(&self, header: &StreamHeader, request: Vec<u8>) -> Result<Vec<u8>> {
        self.unary_with(header, request, &CallOptions::default())
            .await
    }

    /// [`unary`](RpcConnection::unary) with [`CallOptions`]: one attempt, bounded by
    /// `options.deadline`.
    pub async fn unary_with(
        &self,
        header: &StreamHeader,
        request: Vec<u8>,
        options: &CallOptions,
    ) -> Result<Vec<u8>> {
        self.one_attempt()
            .unary_marked(header, request, options, false)
            .await
    }

    /// Whether the connection is still open: not closed by either side and not lost. Reads the
    /// library's connection state (`aster_connection_info`); it does not dial.
    pub fn is_open(&self) -> bool {
        if self.inner.closed.load(Ordering::Acquire) {
            return false;
        }
        match self.inner.conn.info() {
            Ok(info) => info.is_connected != 0,
            Err(_) => false,
        }
    }

    /// The network path currently carrying this connection's calls, if any: its remote address
    /// or relay URL and RTT. `None` before a path is selected. A closed connection may still
    /// report the last path it selected, and nothing promises it keeps reporting it: use
    /// [`is_open`](Self::is_open) for liveness, never this.
    ///
    /// Read from the library (`aster_connection_selected_path`). A path list the library cannot produce (a closed runtime) is
    /// `None`; `PathInfo` has no `stats` (see [`crate::PathInfo`]).
    pub fn selected_path(&self) -> Option<crate::PathInfo> {
        let list = self.inner.conn.selected_path().ok()?;
        crate::PathInfo::from_list(&list)
            .into_iter()
            .find(|p| p.is_selected)
    }

    /// Open a client session on this connection: a fresh session id from the connection's
    /// counter (shared with every client on the connection, so ids never collide), bound to an
    /// [`RpcSession`] that stamps it on each call. The server creates the session instance on the
    /// first call that carries the id.
    pub fn open_session(&self) -> Result<RpcSession> {
        let id = self
            .inner
            .conn
            .next_session_id()
            .map_err(|e| translate(e, Context::Call))?;
        Ok(RpcSession {
            inner: Arc::new(SessionInner {
                conn: self.clone(),
                id,
                closed: AtomicBool::new(false),
            }),
        })
    }

    /// A channel over this connection that makes one attempt per call.
    fn one_attempt(&self) -> Channel {
        let policy = ConnectConfig {
            failover: Failover::None,
            ..ConnectConfig::default()
        };
        Channel::pinned(self.clone(), &policy)
    }

    /// Server-streaming call: send one request, read a stream of responses.
    pub async fn server_stream(
        &self,
        header: &StreamHeader,
        request: Vec<u8>,
    ) -> Result<ResponseStream> {
        self.server_stream_with(header, request, &CallOptions::default())
            .await
    }

    /// [`server_stream`](RpcConnection::server_stream) with [`CallOptions`]. The deadline
    /// bounds the whole call, reading the stream included.
    pub async fn server_stream_with(
        &self,
        header: &StreamHeader,
        request: Vec<u8>,
        options: &CallOptions,
    ) -> Result<ResponseStream> {
        self.one_attempt()
            .server_stream_with(header, request, options)
            .await
    }

    /// Client-streaming call: send many requests (at least one), get one response.
    pub async fn client_stream(
        &self,
        header: &StreamHeader,
        requests: Vec<Vec<u8>>,
    ) -> Result<Vec<u8>> {
        self.client_stream_with(header, requests, &CallOptions::default())
            .await
    }

    /// [`client_stream`](RpcConnection::client_stream) with [`CallOptions`].
    pub async fn client_stream_with(
        &self,
        header: &StreamHeader,
        requests: Vec<Vec<u8>>,
        options: &CallOptions,
    ) -> Result<Vec<u8>> {
        self.one_attempt()
            .client_stream_with(header, requests, options)
            .await
    }

    /// Open a client-streaming call for incremental sending: a [`RequestSink`] to send requests
    /// as they are produced, and the [`ResponseFuture`] of the single response. Send at least
    /// one request: the server dispatches the call on the first.
    pub async fn client_stream_open(
        &self,
        header: &StreamHeader,
        options: &CallOptions,
    ) -> Result<(RequestSink, ResponseFuture)> {
        self.one_attempt().client_stream_open(header, options).await
    }

    /// Bidirectional call: send many requests (at least one) while reading responses; a
    /// background task writes them. For requests produced over time use
    /// [`bidi_open`](RpcConnection::bidi_open).
    pub async fn bidi(
        &self,
        header: &StreamHeader,
        requests: Vec<Vec<u8>>,
    ) -> Result<ResponseStream> {
        self.bidi_with(header, requests, &CallOptions::default())
            .await
    }

    /// [`bidi`](RpcConnection::bidi) with [`CallOptions`].
    pub async fn bidi_with(
        &self,
        header: &StreamHeader,
        requests: Vec<Vec<u8>>,
        options: &CallOptions,
    ) -> Result<ResponseStream> {
        self.one_attempt()
            .bidi_with(header, requests, options)
            .await
    }

    /// Open a bidirectional call for incremental sending: a [`BidiSink`] whose sends go out at
    /// once, and the [`ResponseStream`] to read concurrently. Send an initial request promptly:
    /// the server dispatches the call on the first.
    pub async fn bidi_open(&self, header: &StreamHeader) -> Result<(BidiSink, ResponseStream)> {
        self.bidi_open_with(header, &CallOptions::default()).await
    }

    /// [`bidi_open`](RpcConnection::bidi_open) with [`CallOptions`]. The deadline bounds the
    /// whole call: sends and reads past it fail with `DEADLINE_EXCEEDED`.
    pub async fn bidi_open_with(
        &self,
        header: &StreamHeader,
        options: &CallOptions,
    ) -> Result<(BidiSink, ResponseStream)> {
        self.one_attempt().bidi_open_with(header, options).await
    }
}

/// How long a session's close waits for the server.
const SESSION_CLOSE_MS: u32 = 5_000;

/// A client session on one connection: every call made through it carries the session's id, so
/// a session-scoped service sees one instance for all of them. Cheap to clone. Created with
/// [`RpcConnection::open_session`].
///
/// Dropping the last handle ends the session without waiting (the close runs on the SDK's
/// reserve lane); [`close`](RpcSession::close) ends it and reports how.
#[derive(Clone)]
pub struct RpcSession {
    inner: Arc<SessionInner>,
}

struct SessionInner {
    conn: RpcConnection,
    id: u32,
    closed: AtomicBool,
}

impl Drop for SessionInner {
    fn drop(&mut self) {
        if self.closed.swap(true, Ordering::AcqRel) {
            return;
        }
        // The close blocks on the server (up to the bound): a pool thread does it, never the
        // thread that dropped the session. The pool holds the connection's runtime open.
        let core = self.conn.inner.clone();
        let id = self.id;
        pool().reserve(move || {
            let _ = core.conn.close_session(id, SESSION_CLOSE_MS);
        });
    }
}

impl RpcSession {
    /// End the session: the server drops its instance and the session's pooled stream is
    /// closed. Idempotent; closing a session twice, or one the server never saw, succeeds.
    ///
    /// Fails with `PERMISSION_DENIED` if the session belongs to another principal, or with an
    /// `UNAVAILABLE` status if the server cannot be reached within a few seconds. Either way
    /// the session is closed locally.
    pub async fn close(&self) -> Result<()> {
        if self.inner.closed.swap(true, Ordering::AcqRel) {
            return Ok(());
        }
        let core = self.inner.conn.inner.clone();
        let rt = core.rt.clone();
        let id = self.inner.id;
        let (code, status) = rt
            .blocking(Spec::call(0), Context::Call, move || {
                core.conn.close_session(id, SESSION_CLOSE_MS)
            })
            .await?;
        if code == 0 {
            return Ok(());
        }
        match RpcStatus::decode(&status) {
            Ok(status) => Err(status_to_error(status)),
            Err(_) => Err(Error::rpc(
                StatusCode::Unavailable,
                "the session close failed with a status that did not decode",
            )),
        }
    }

    /// Whether [`close`](RpcSession::close) has been called.
    pub fn is_closed(&self) -> bool {
        self.inner.closed.load(Ordering::Acquire)
    }

    fn check_open(&self) -> Result<()> {
        if self.is_closed() {
            return Err(Error::rpc(
                StatusCode::NotFound,
                format!("session {} is closed", self.inner.id),
            ));
        }
        Ok(())
    }

    /// The session id (non-zero).
    pub fn id(&self) -> u32 {
        self.inner.id
    }

    /// The connection the session runs on.
    pub fn connection(&self) -> &RpcConnection {
        &self.inner.conn
    }

    /// Default options for this session (`session_id` set).
    pub fn options(&self) -> CallOptions {
        CallOptions::default().session(self.inner.id)
    }

    fn bind(&self, options: &CallOptions) -> CallOptions {
        let mut o = options.clone();
        o.session_id = self.inner.id;
        o
    }

    /// [`RpcConnection::unary`] in this session.
    pub async fn unary(&self, header: &StreamHeader, request: Vec<u8>) -> Result<Vec<u8>> {
        self.check_open()?;
        self.inner
            .conn
            .unary_with(header, request, &self.options())
            .await
    }

    /// [`RpcConnection::unary_with`] in this session (`options.session_id` is replaced by the
    /// session's id).
    pub async fn unary_with(
        &self,
        header: &StreamHeader,
        request: Vec<u8>,
        options: &CallOptions,
    ) -> Result<Vec<u8>> {
        self.check_open()?;
        self.inner
            .conn
            .unary_with(header, request, &self.bind(options))
            .await
    }

    /// [`RpcConnection::server_stream_with`] in this session.
    pub async fn server_stream(
        &self,
        header: &StreamHeader,
        request: Vec<u8>,
        options: &CallOptions,
    ) -> Result<ResponseStream> {
        self.check_open()?;
        self.inner
            .conn
            .server_stream_with(header, request, &self.bind(options))
            .await
    }

    /// [`RpcConnection::client_stream_open`] in this session.
    pub async fn client_stream_open(
        &self,
        header: &StreamHeader,
        options: &CallOptions,
    ) -> Result<(RequestSink, ResponseFuture)> {
        self.check_open()?;
        self.inner
            .conn
            .client_stream_open(header, &self.bind(options))
            .await
    }

    /// [`RpcConnection::bidi_open_with`] in this session.
    pub async fn bidi_open(
        &self,
        header: &StreamHeader,
        options: &CallOptions,
    ) -> Result<(BidiSink, ResponseStream)> {
        self.check_open()?;
        self.inner
            .conn
            .bidi_open_with(header, &self.bind(options))
            .await
    }
}

// Dropping a `CallOptions` may drop a `CallReport`, which releases a library handle, so these run
// only where a library is linked.
#[cfg(all(test, aster_sdk_linked))]
mod options_tests {
    use super::*;

    /// Native's `CallOptions::on_behalf_of` (`aster/src/rpc/client.rs`): one entry, the latest
    /// token wins, whatever the earlier key's case, and other metadata stays.
    #[test]
    fn on_behalf_of_keeps_one_entry_and_the_latest_token() {
        let options = CallOptions::new()
            .metadata("k", "v")
            .metadata("Aster-On-Behalf-Of", "old")
            .on_behalf_of("first")
            .on_behalf_of("second");
        assert_eq!(
            options.metadata,
            vec![
                ("k".to_string(), "v".to_string()),
                ("aster-on-behalf-of".to_string(), "second".to_string())
            ]
        );
    }

    #[test]
    fn a_call_selector_is_anded_with_an_earlier_one() {
        let a = crate::select::Selector::from_normalised("role=a");
        let b = crate::select::Selector::from_normalised("role=b");
        let options = CallOptions::new().select(a).select(b);
        assert_eq!(
            options
                .selector
                .as_ref()
                .map(ToString::to_string)
                .as_deref(),
            Some("role=a, role=b")
        );
    }
}
