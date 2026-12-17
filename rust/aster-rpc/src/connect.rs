//! Calling through a channel: [`Channel`], over one connection or with peer selection, and the
//! call policy ([`ConnectConfig`]) it applies.
//!
//! A generated client is built over a `Channel` (`EchoClient::new(connection)` converts a
//! connection into one). The channel is the library's (`aster_channel_*`): the SDK sends the
//! call's header fields as call options and gets the response or the trailer back, and the
//! library runs retries, backoff, the breaker and the deadline (configured by `[connect]`).
//!
//! With `[connect]` peer selection (`AsterClient`, `AsterServer::channel`) the channel is a
//! [`Selection`]: the library's selected channel, which chooses a node for each call. What it
//! would choose, and why, is [`SelectionReport`], decoded from the library's Fory report.
//! Notes on selection are on [`Selection`].

use std::collections::HashMap;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use aster_sys as sys;

use crate::abi::core::Error as AbiError;
use crate::abi::generated::{config_init, config_set_connect, Channel as AbiChannel};
use crate::bridge::pool::{Deadline, Spec};
use crate::error::{translate, Context, Error, Result};
use crate::rpc::client::{CallOptions, RpcConnection};
use crate::rpc::client_stream::{
    settle_failed_send, BidiSink, CallCore, RequestSink, ResponseFuture, ResponseStream,
};
use crate::rpc::codec::{deadline_header_secs, StreamHeader};
use crate::rpc::contract::MethodPattern;
use crate::rpc::interceptor::{ClientCallContext, Pipeline};
use crate::rpc::status::{status_to_error, RpcStatus};

mod report;
mod selection;
mod wire;

pub use crate::connect_config::{
    BreakerConfig, CallPolicy, CandidateSource, ConnectConfig, Failover, HolderVia, RankBy,
    ResolvedTarget, RetryConfig, TargetConfig, DEFAULT_ATTEMPT_TIMEOUT, DEFAULT_BACKOFF,
    DEFAULT_BREAKER_AFTER_FAILURES, DEFAULT_BREAKER_FOR, DEFAULT_MAX_ATTEMPTS, DEFAULT_MAX_BACKOFF,
};
pub use report::{Attempt, AttemptOutcome, CallReport};
pub use selection::{CandidateReport, Selection, SelectionReport};

fn millis(d: Duration) -> u64 {
    d.as_millis().min(u128::from(u64::MAX)) as u64
}

/// How an RPC call reaches a peer: over one connection, with a call policy, or through peer
/// selection. Cheap to clone.
#[derive(Clone)]
pub struct Channel {
    inner: Arc<ChannelInner>,
}

/// Where a channel's calls go.
enum Target {
    /// The channel of an `AsterClient` that has no server: every call fails.
    NoServer,
    /// One connection, under an optional call policy.
    Connection {
        conn: RpcConnection,
        policy: Option<Box<ConnectConfig>>,
    },
    /// The library's selected channel.
    Selected(Selection),
}

struct ChannelInner {
    target: Target,
    /// The default call deadline `[connect]` gives each service, read from the library once
    /// (a unary call that sets no deadline is bounded by it from the moment it is made).
    default_deadlines: Mutex<HashMap<String, Option<Duration>>>,
    /// The library's channel over one connection, created on first use: `Channel::from`
    /// cannot fail, so the failure (a closed runtime) is reported by the call.
    channel: OnceLock<std::result::Result<Arc<AbiChannel>, AbiError>>,
}

impl From<RpcConnection> for Channel {
    fn from(conn: RpcConnection) -> Self {
        Channel::over(conn, None)
    }
}

impl From<&RpcConnection> for Channel {
    fn from(conn: &RpcConnection) -> Self {
        Channel::over(conn.clone(), None)
    }
}

impl From<Selection> for Channel {
    fn from(selection: Selection) -> Self {
        Channel::with_target(Target::Selected(selection))
    }
}

impl From<&Selection> for Channel {
    fn from(selection: &Selection) -> Self {
        Channel::from(selection.clone())
    }
}

impl Channel {
    fn with_target(target: Target) -> Self {
        Channel {
            inner: Arc::new(ChannelInner {
                target,
                default_deadlines: Mutex::new(HashMap::new()),
                channel: OnceLock::new(),
            }),
        }
    }

    fn over(conn: RpcConnection, policy: Option<ConnectConfig>) -> Self {
        Channel::with_target(Target::Connection {
            conn,
            policy: policy.map(Box::new),
        })
    }

    /// The channel of a client that has no server: every call fails `INVALID_ARGUMENT`.
    pub(crate) fn no_server() -> Self {
        Channel::with_target(Target::NoServer)
    }

    fn no_server_error() -> Error {
        Error::InvalidArgument(
            "this AsterClient has no server (built without_server): name a peer with \
             client.node().rpc_connect(..) instead"
                .into(),
        )
    }

    /// The connection of a channel over one: `None` for a selected channel .
    pub fn connection(&self) -> Option<&RpcConnection> {
        match &self.inner.target {
            Target::Connection { conn, .. } => Some(conn),
            _ => None,
        }
    }

    /// The channel's peer selection, when it has one.
    pub fn selection(&self) -> Option<&Selection> {
        match &self.inner.target {
            Target::Selected(selection) => Some(selection),
            _ => None,
        }
    }

    fn pipeline(&self) -> Result<&Pipeline> {
        match &self.inner.target {
            Target::NoServer => Err(Self::no_server_error()),
            Target::Connection { conn, .. } => Ok(&conn.pipeline),
            Target::Selected(selection) => Ok(selection.pipeline()),
        }
    }

    fn rt(&self) -> Result<Arc<crate::bridge::rt::Rt>> {
        match &self.inner.target {
            Target::NoServer => Err(Self::no_server_error()),
            Target::Connection { conn, .. } => Ok(conn.inner.rt.clone()),
            Target::Selected(selection) => Ok(selection.runtime()),
        }
    }

    /// A channel over `connection` that applies `policy` (a default deadline, retries and a
    /// circuit breaker) to every unary call.
    pub fn pinned(connection: RpcConnection, policy: &ConnectConfig) -> Self {
        Channel::over(connection, Some(policy.clone()))
    }

    /// The default deadline of `service` on this channel; `None` for none, or when the library
    /// cannot say (the call then goes with no budget of its own and the library applies the
    /// default from when it starts the call).
    fn default_deadline(&self, service: &str, channel: &Arc<AbiChannel>) -> Option<Duration> {
        let mut known = self
            .inner
            .default_deadlines
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        if let Some(found) = known.get(service) {
            return *found;
        }
        // A selected channel's library resolves its targets and can say; a channel over one
        // connection cannot be asked (`aster_channel_selection_report` refuses it), so the
        // policy it was built with is resolved here: the longest matching target's deadline,
        // else `[connect] deadline_ms`.
        let found = match &self.inner.target {
            Target::NoServer | Target::Connection { policy: None, .. } => Some(None),
            Target::Connection {
                policy: Some(policy),
                ..
            } => Some(policy_default_deadline(policy, service)),
            Target::Selected(_) => selection::channel_default_deadline(channel, service).ok(),
        };
        let deadline = found.flatten();
        if let Some(found) = found {
            known.insert(service.to_owned(), found);
        }
        deadline
    }

    fn library_channel(&self) -> Result<Arc<AbiChannel>> {
        let (conn, policy) = match &self.inner.target {
            Target::NoServer => return Err(Self::no_server_error()),
            Target::Selected(selection) => return Ok(selection.library_channel()),
            Target::Connection { conn, policy } => (conn, policy),
        };
        let made = self.inner.channel.get_or_init(|| {
            let conn = &conn.inner;
            match policy {
                None => conn.conn.channel_from_connection(None).map(Arc::new),
                Some(policy) => {
                    // A config whose `[connect]` is the policy, released with the channel
                    // call (the library copies it).
                    let mut config = config_init()?;
                    let json = serde_json::to_vec(&policy.to_json()).unwrap_or_default();
                    config_set_connect(&mut config, &json)?;
                    conn.conn
                        .channel_from_connection(Some(&config))
                        .map(Arc::new)
                }
            }
        });
        match made {
            Ok(channel) => Ok(channel.clone()),
            Err(e) => Err(translate(e.clone(), Context::Call)),
        }
    }

    /// One unary call. `idempotent` says the method may be sent again after its request may
    /// have been delivered (a transport failure after delivery, an attempt timeout, an answered
    /// `UNAVAILABLE`, `RESOURCE_EXHAUSTED` or `ABORTED`); without it only a refusal before
    /// delivery is retried. A non-OK trailer is [`Error::Rpc`].
    ///
    /// Dropping the returned future cancels the call: its pooled stream is discarded and
    /// cancelled, so the server sees the cancel (the ABI's cancel token).
    pub async fn unary_marked(
        &self,
        header: &StreamHeader,
        request: Vec<u8>,
        options: &CallOptions,
        idempotent: bool,
    ) -> Result<Vec<u8>> {
        let pipeline = self.pipeline()?;
        if pipeline.is_passthrough() {
            return self
                .unary_through(header, request, options, idempotent)
                .await;
        }
        let mut metadata: Vec<(String, String)> = header
            .metadata_keys
            .iter()
            .cloned()
            .zip(header.metadata_values.iter().cloned())
            .collect();
        metadata.extend(options.metadata.iter().cloned());
        let ctx = ClientCallContext {
            service: header.service.clone(),
            method: header.method.clone(),
            attempt: 1,
            deadline: options.deadline,
            metadata,
        };
        pipeline
            .run_unary(ctx, request, |req| {
                self.unary_through(header, req, options, idempotent)
            })
            .await
    }

    /// The library call, after the interceptors.
    async fn unary_through(
        &self,
        header: &StreamHeader,
        request: Vec<u8>,
        options: &CallOptions,
        idempotent: bool,
    ) -> Result<Vec<u8>> {
        let channel = self.library_channel()?;
        let rt = self.rt()?;
        let mut call = CallArgs::new(header, options, idempotent);
        // The call's one budget, from the effective deadline (the call's own, the header's or
        // the channel's default), fixed now: the time queued for a slot is part of it.
        let budget = match call.budget() {
            Some(budget) => Some(budget),
            None => self.default_deadline(&header.service, &channel),
        };
        let token = Arc::new(
            rt.abi()
                .cancel_token_new()
                .map_err(|e| translate(e, Context::Call))?,
        );
        let cancel = token.clone();
        let mut spec = Spec::call(0).abandon_with(move || {
            let _ = cancel.cancel();
        });
        if let Some(budget) = budget {
            spec = spec.with_deadline(Deadline::within(budget));
        }
        let outcome = rt
            .blocking_within(spec, Context::Call, move |remaining| {
                // Only what is left of the budget goes to the library.
                if let Some(left) = remaining {
                    call.set_budget(left);
                }
                let raw = call.as_raw();
                channel.rpc_unary_cancellable(&raw.options(), &token, &request)
            })
            .await?;
        let (response, code, status) = outcome;
        if code == 0 {
            return Ok(response);
        }
        // The call is over with a trailer: its status as the server (or the library's channel)
        // sent it, details included.
        match RpcStatus::decode(&status) {
            Ok(status) => Err(status_to_error(status)),
            Err(_) => Err(Error::Rpc {
                code,
                message: "the call failed with a trailer that did not decode".into(),
                details: Vec::new(),
            }),
        }
    }

    /// Open a library call of `pattern` over this channel's connection.
    async fn open_call(
        &self,
        pattern: MethodPattern,
        header: &StreamHeader,
        options: &CallOptions,
    ) -> Result<Arc<CallCore>> {
        let channel = self.library_channel()?;
        let rt = self.rt()?;
        // A stream is not retried once opened; the library's channel moves on only from a
        // refusal before the call opened.
        CallCore::open(&rt, channel, pattern, CallArgs::new(header, options, false)).await
    }

    /// A server-streaming call: one request, a stream of responses. The deadline bounds the
    /// whole call, reading the stream included. Dropping the stream cancels the call.
    pub async fn server_stream_with(
        &self,
        header: &StreamHeader,
        request: Vec<u8>,
        options: &CallOptions,
    ) -> Result<ResponseStream> {
        let core = self
            .open_call(MethodPattern::ServerStream, header, options)
            .await?;
        let sink = RequestSink::new(core.clone());
        let stream = ResponseStream::new(core);
        // The request ends the request stream. A send that finds the call already over is not
        // the failure: the stream's read reports the outcome.
        match sink.send_last(request).await {
            Ok(()) => {}
            Err(Error::Rpc { code, message, .. })
                if code == crate::rpc::StatusCode::Cancelled.as_i32()
                    && message == "call closed" => {}
            Err(e) => return Err(e),
        }
        Ok(stream)
    }

    /// A client-streaming call with every request known up front (at least one).
    pub async fn client_stream_with(
        &self,
        header: &StreamHeader,
        requests: Vec<Vec<u8>>,
        options: &CallOptions,
    ) -> Result<Vec<u8>> {
        if requests.is_empty() {
            return Err(Error::InvalidArgument(
                "client-streaming requires at least one request".into(),
            ));
        }
        let (sink, response) = self.client_stream_open(header, options).await?;
        match sink.send_many(requests, true).await {
            Ok(()) => response.await,
            Err(sent) => {
                // The call stays open until its outcome is read: a dropped sink would cancel it.
                let outcome = settle_failed_send(sent, response).await;
                drop(sink);
                outcome
            }
        }
    }

    /// Open a client-streaming call for incremental sending: a [`RequestSink`] and the
    /// [`ResponseFuture`] of the single response. Send at least one request.
    pub async fn client_stream_open(
        &self,
        header: &StreamHeader,
        options: &CallOptions,
    ) -> Result<(RequestSink, ResponseFuture)> {
        let core = self
            .open_call(MethodPattern::ClientStream, header, options)
            .await?;
        Ok((RequestSink::new(core.clone()), ResponseFuture::new(core)))
    }

    /// A bidirectional call with every request known up front (at least one): a background
    /// task sends them while the caller reads the stream.
    pub async fn bidi_with(
        &self,
        header: &StreamHeader,
        requests: Vec<Vec<u8>>,
        options: &CallOptions,
    ) -> Result<ResponseStream> {
        if requests.is_empty() {
            return Err(Error::InvalidArgument(
                "bidi streaming requires at least one request".into(),
            ));
        }
        let (sink, stream) = self.bidi_open_with(header, options).await?;
        tokio::spawn(async move {
            // The sink lives to the end of the sends; a failed send leaves the outcome to the
            // stream's read.
            let _ = sink.send_many(requests, true).await;
        });
        Ok(stream)
    }

    /// Open a bidirectional call for incremental sending: a [`BidiSink`] whose sends go out at
    /// once, and the [`ResponseStream`] to read concurrently. The deadline bounds the whole
    /// call.
    pub async fn bidi_open_with(
        &self,
        header: &StreamHeader,
        options: &CallOptions,
    ) -> Result<(BidiSink, ResponseStream)> {
        let core = self
            .open_call(MethodPattern::BidiStream, header, options)
            .await?;
        Ok((RequestSink::new(core.clone()), ResponseStream::new(core)))
    }

    /// [`unary_marked`](Channel::unary_marked) for a method that is not marked idempotent.
    pub async fn unary_with(
        &self,
        header: &StreamHeader,
        request: Vec<u8>,
        options: &CallOptions,
    ) -> Result<Vec<u8>> {
        self.unary_marked(header, request, options, false).await
    }
}

/// The default deadline `policy` gives `service` on a pinned channel, as native's
/// `ConnectConfig::pinned_policy` resolves it (`aster/src/config/connect.rs:976-990`, the
/// pattern rule at `:1042`): each target scores its best matching pattern (its length, plus one
/// for an exact name, so an exact name outranks a wildcard of the same length), the highest-scoring target wins (the
/// last of equals in name order, as `max_by_key` over the `BTreeMap`), and its deadline applies
/// over `[connect] deadline`; zero is none. The library reports this only for a selected channel
/// (`aster_channel_selection_report` refuses a pinned one), so the SDK resolves it here, from the
/// same `ConnectConfig` it handed the library; `pinned_default_deadline_matches_native` pins it.
fn policy_default_deadline(policy: &ConnectConfig, service: &str) -> Option<Duration> {
    let pattern_matches = |pattern: &str| match pattern.strip_suffix('*') {
        Some(prefix) => service.starts_with(prefix),
        None => pattern == service,
    };
    let target = policy
        .targets
        .values()
        .filter_map(|target| {
            target
                .services
                .iter()
                .filter(|p| pattern_matches(p))
                .map(|p| p.len() + usize::from(!p.ends_with('*')))
                .max()
                .map(|score| (score, target))
        })
        .max_by_key(|(score, _)| *score)
        .map(|(_, target)| target);
    target
        .and_then(|t| t.deadline)
        .or(policy.deadline)
        .filter(|d| !d.is_zero())
}

/// A call's options as owned memory, so the closure that runs on a worker carries them.
pub(crate) struct CallArgs {
    service: Vec<u8>,
    method: Vec<u8>,
    metadata: Vec<u8>,
    version: i32,
    session_id: u32,
    deadline_ms: u32,
    serialization_mode: i32,
    wire_call_id: i32,
    idempotent: bool,
    /// The selector narrowing this call's choice of node (UTF-8; empty = none).
    selector: Vec<u8>,
    /// The library's call report, kept alive for the call.
    report: Option<std::sync::Arc<crate::abi::generated::CallReport>>,
}

impl CallArgs {
    pub(crate) fn new(header: &StreamHeader, options: &CallOptions, idempotent: bool) -> Self {
        // The header's metadata first, then the options', as the native facade appends them.
        let entries: Vec<(&str, &str)> = header
            .metadata_keys
            .iter()
            .map(String::as_str)
            .zip(header.metadata_values.iter().map(String::as_str))
            .chain(
                options
                    .metadata
                    .iter()
                    .map(|(k, v)| (k.as_str(), v.as_str())),
            )
            .collect();
        // The running handler's trace context, when the call carries none of its own.
        let carried = crate::rpc::trace::outbound(|key| entries.iter().any(|(k, _)| *k == key));
        let entries: Vec<(&str, &str)> = entries
            .into_iter()
            .chain(carried.iter().map(|(k, v)| (*k, v.as_str())))
            .collect();
        let mut metadata = Vec::new();
        if !entries.is_empty() {
            metadata.extend((entries.len() as u32).to_le_bytes());
            for (k, v) in entries {
                for part in [k, v] {
                    metadata.extend((part.len() as u32).to_le_bytes());
                    metadata.extend(part.as_bytes());
                }
            }
        }
        // The deadline the header carries is whole seconds rounded up; the call budget is
        // in milliseconds and the library applies the same rounding on the wire.
        let deadline_ms = match options.deadline {
            Some(d) => millis(d).min(u64::from(u32::MAX)) as u32,
            None if header.deadline > 0 => u32::from(header.deadline as u16) * 1000,
            None => 0,
        };
        let _ = deadline_header_secs;
        CallArgs {
            service: header.service.clone().into_bytes(),
            method: header.method.clone().into_bytes(),
            metadata,
            version: header.version,
            session_id: if options.session_id != 0 {
                options.session_id
            } else {
                header.session_id.max(0) as u32
            },
            deadline_ms,
            serialization_mode: options
                .serialization_mode
                .map_or(i32::from(header.serialization_mode), |m| {
                    i32::from(m.as_i8())
                }),
            wire_call_id: header.call_id,
            idempotent,
            selector: options
                .selector
                .as_ref()
                .map(ToString::to_string)
                .unwrap_or_default()
                .into_bytes(),
            report: options.report.as_ref().and_then(CallReport::library),
        }
    }

    pub(crate) fn as_raw(&self) -> RawOptions<'_> {
        RawOptions(self)
    }

    /// The budget this call sets itself (an explicit deadline or the header's); `None` when it
    /// sets none, which the library reads as the channel's default.
    fn budget(&self) -> Option<Duration> {
        (self.deadline_ms != 0).then(|| Duration::from_millis(u64::from(self.deadline_ms)))
    }

    /// Replace the budget by what is left of it, in whole milliseconds rounded up and never
    /// zero (zero means the channel's default to the library).
    fn set_budget(&mut self, left: Duration) {
        let ms = left
            .as_nanos()
            .div_ceil(1_000_000)
            .clamp(1, u128::from(u32::MAX));
        self.deadline_ms = ms as u32;
    }
}

pub(crate) struct RawOptions<'a>(&'a CallArgs);

impl RawOptions<'_> {
    /// The library's view of the options, valid while `self` is.
    pub(crate) fn options(&self) -> sys::aster_call_options_t {
        let a = self.0;
        let view = |b: &[u8]| sys::aster_bytes_t {
            ptr: if b.is_empty() {
                std::ptr::null()
            } else {
                b.as_ptr()
            },
            len: b.len(),
        };
        sys::aster_call_options_t {
            struct_size: std::mem::size_of::<sys::aster_call_options_t>() as u32,
            version: a.version,
            service: view(&a.service),
            method: view(&a.method),
            metadata: view(&a.metadata),
            session_id: a.session_id,
            deadline_ms: a.deadline_ms,
            serialization_mode: a.serialization_mode,
            wire_call_id: a.wire_call_id,
            selector: view(&a.selector),
            idempotent: u32::from(a.idempotent),
            report: a.report.as_ref().map_or(0, |r| r.raw()),
        }
    }
}

#[cfg(test)]
mod pinned_deadline_tests {
    use super::*;
    use crate::connect_config::TargetConfig;

    fn target(services: &[&str], secs: u64) -> TargetConfig {
        TargetConfig {
            services: services.iter().map(|s| s.to_string()).collect(),
            deadline: Some(Duration::from_secs(secs)),
            ..TargetConfig::default()
        }
    }

    /// The cases native's `pinned_policy` decides (`aster/src/config/connect.rs:976-990`).
    #[test]
    fn pinned_default_deadline_matches_native() {
        let mut policy = ConnectConfig {
            deadline: Some(Duration::from_secs(9)),
            ..ConnectConfig::default()
        };
        policy
            .targets
            .insert("a_wild".into(), target(&["orders.Get*"], 1));
        policy
            .targets
            .insert("b_exact".into(), target(&["orders.Get"], 2));
        policy
            .targets
            .insert("c_prefix".into(), target(&["orders.*"], 3));
        let at = |policy: &ConnectConfig, s: &str| {
            policy_default_deadline(policy, s).map(|d| d.as_secs())
        };
        // Exact `orders.Get` (10 + 1) ties the wildcard `orders.Get*` (11 + 0); the later target
        // in name order wins the tie, as native's `max_by_key` does.
        assert_eq!(at(&policy, "orders.Get"), Some(2));
        // Only the wildcards match a longer name: the longer wildcard wins.
        assert_eq!(at(&policy, "orders.GetAll"), Some(1));
        assert_eq!(at(&policy, "orders.Put"), Some(3));
        // No target: `[connect] deadline`.
        assert_eq!(at(&policy, "billing.Pay"), Some(9));
        // A zero deadline is none.
        policy.deadline = Some(Duration::ZERO);
        assert_eq!(at(&policy, "billing.Pay"), None);
    }
}
