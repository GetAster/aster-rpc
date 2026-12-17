//! The durable audit outbox: open, an owned and shared handle, a durable `submit`, attaching it
//! to a server builder, a bounded `flush` and `close`. Configured limits (retention included)
//! pass to the library unchanged.
//!
//! This release does not include `status`, reading and acknowledging, quarantine, export,
//! replay, `reconfigure` or batch verification.
//!
//! # Notes
//!
//! * The library's outbox belongs to one library runtime, and a node serves on the runtime it
//!   was started on. [`AuditOutbox::open`] therefore starts a runtime of its own, and a server
//!   built with [`AsterServerBuilder::audit_outbox`](crate::rpc::AsterServerBuilder::audit_outbox)
//!   starts its node on that runtime. A server's shutdown closes only the server and its node:
//!   the outbox, its runtime and any sibling stay usable until the
//!   runtime's owner closes it, and a runtime the outbox made for itself closes when its last
//!   holder is dropped or at `outbox.runtime().close()`. Closing the runtime ends every clone
//!   of the outbox, so **flush (bounded) and close the outbox before the server's shutdown and
//!   before the runtime's close** (the order is in
//!   [`composition`](crate::composition#shutdown-order-for-an-outbox-and-a-server-on-one-runtime)).
//!   One outbox serves one server.
//! * An error that is not one of the library's audit codes (the runtime closed, a malformed
//!   argument) is reported with the nearest [`AuditErrorKind`]: `Closed` for a runtime or handle
//!   that is gone, `InvalidConfig` or `InvalidEvent` for a rejected argument of `open` or
//!   `submit`, `QueueOverloaded` for `ASTER_STATUS_OPERATION_LIMIT` (the runtime's operation
//!   budget is spent and nothing started: a capacity refusal, never an uncertain result),
//!   `WorkerFailed` otherwise. The text is the library's.
//! * The runtime is the outbox's own unless [`AuditOutbox::open_on_runtime`] names one: then the
//!   outbox, a server started with
//!   [`on_runtime`](crate::rpc::AsterServerBuilder::on_runtime) and any same-process library
//!   share one runtime, and one operation budget
//!   ([`RuntimeOptions`](crate::composition::RuntimeOptions)), which the owner of that runtime
//!   sets once.

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use aster_sys as sys;
use serde::{Deserialize, Serialize};

use crate::abi::generated::AuditOutbox as AbiOutbox;
use crate::bridge::reactor::Completion;
use crate::bridge::rt::Rt;
use crate::error::{Context, Error as SdkError};

/// The largest event the library accepts (`max_event_bytes` is at most this).
pub const MAX_EVENT_BYTES: usize = 1024 * 1024;
/// The default `max_event_bytes`.
pub const DEFAULT_EVENT_BYTES: usize = 64 * 1024;
/// The default `max_retained_bytes`.
pub const DEFAULT_RETAINED_BYTES: u64 = 256 * 1024 * 1024;
/// The default bound on retained acknowledgement-log entries.
pub const DEFAULT_ACK_LOG_ENTRIES: u64 = 100_000;
/// The upper bound on the configurable acknowledgement-log entry count.
pub const MAX_ACK_LOG_ENTRIES: u64 = 1_000_000;
/// The default acknowledgement-log age bound: seven days.
pub const DEFAULT_ACK_LOG_AGE_MS: u64 = 7 * 24 * 60 * 60 * 1000;

/// Stable language-neutral error codes of the audit outbox (the library's
/// `aster_audit_outbox_error_t`). Switch on this, never on the text.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AuditErrorKind {
    InvalidConfig,
    InvalidEvent,
    EventTooLarge,
    StorageFull,
    Storage,
    /// The commit outcome is uncertain: the event may or may not be stored. Retrying may
    /// duplicate an accepted event, so a caller that must not duplicate never retries blindly.
    CommitUncertain,
    QueueOverloaded,
    Maintenance,
    Closed,
    WorkerFailed,
    Timeout,
    DeliveryStalled,
    Disposition,
    NotFound,
    DestinationMismatch,
    IntegrityConflict,
    StaleDelivery,
}

impl AuditErrorKind {
    /// `aster_audit_outbox_error_t`; `None` for 0 (no code) and for a number this crate does
    /// not know.
    fn from_code(code: i32) -> Option<Self> {
        use AuditErrorKind::*;
        Some(match code {
            1 => InvalidConfig,
            2 => InvalidEvent,
            3 => EventTooLarge,
            4 => StorageFull,
            5 => Storage,
            6 => CommitUncertain,
            7 => QueueOverloaded,
            8 => Maintenance,
            9 => Closed,
            10 => WorkerFailed,
            11 => Timeout,
            12 => DeliveryStalled,
            13 => Disposition,
            14 => NotFound,
            15 => DestinationMismatch,
            16 => IntegrityConflict,
            17 => StaleDelivery,
            _ => return None,
        })
    }
}

/// An audit outbox failure. The text never contains an event body or a credential.
#[derive(Debug, Clone, thiserror::Error, Serialize, Deserialize)]
#[error("{code:?}: {message}")]
pub struct AuditError {
    pub code: AuditErrorKind,
    pub message: String,
}

impl AuditError {
    pub fn kind(&self) -> AuditErrorKind {
        self.code
    }

    fn new(code: AuditErrorKind, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
        }
    }
}

pub type Result<T> = std::result::Result<T, AuditError>;

/// Where the outbox delivers its events.
#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Destination {
    pub endpoint: String,
    #[serde(default)]
    pub receiver_identity: Option<String>,
    #[serde(default)]
    pub authorization: Option<String>,
}

impl std::fmt::Debug for Destination {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        // The authorization is a credential: nothing of the destination is printed.
        f.debug_struct("Destination").finish_non_exhaustive()
    }
}

/// An outbox's configuration: where its records live, where they go, and its limits.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OutboxConfig {
    pub directory: PathBuf,
    pub destination: Destination,
    #[serde(default = "default_retained")]
    pub max_retained_bytes: u64,
    #[serde(default = "default_event")]
    pub max_event_bytes: usize,
    /// Most acknowledgement-log entries retained; the oldest are pruned first. Zero disables
    /// the log.
    #[serde(default = "default_ack_entries")]
    pub acknowledgement_log_max_entries: u64,
    /// Entries acknowledged longer ago than this are pruned (zero: no age bound).
    #[serde(default = "default_ack_age")]
    pub acknowledgement_log_max_age_ms: u64,
}

fn default_ack_entries() -> u64 {
    DEFAULT_ACK_LOG_ENTRIES
}
fn default_ack_age() -> u64 {
    DEFAULT_ACK_LOG_AGE_MS
}
fn default_retained() -> u64 {
    DEFAULT_RETAINED_BYTES
}
fn default_event() -> usize {
    DEFAULT_EVENT_BYTES
}

impl OutboxConfig {
    /// A configuration with the default limits.
    pub fn new(directory: impl Into<PathBuf>, destination: Destination) -> Self {
        Self {
            directory: directory.into(),
            destination,
            max_retained_bytes: DEFAULT_RETAINED_BYTES,
            max_event_bytes: DEFAULT_EVENT_BYTES,
            acknowledgement_log_max_entries: DEFAULT_ACK_LOG_ENTRIES,
            acknowledgement_log_max_age_ms: DEFAULT_ACK_LOG_AGE_MS,
        }
    }
}

/// One event to record.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AuditEvent {
    pub timestamp_ms: u64,
    pub kind: String,
    pub payload: serde_json::Value,
}

/// The full content-bound ID of an accepted event, including identity and sequence. Never
/// deduplicate by sequence alone.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct EventId(String);

impl EventId {
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl std::fmt::Display for EventId {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.0.fmt(f)
    }
}

/// A durable audit outbox. Clones share one engine: closing any clone closes them all, and the
/// last one dropped lets the library stop its workers (without waiting; prefer
/// [`close`](Self::close) first when the directory is reopened at once).
#[derive(Clone)]
pub struct AuditOutbox {
    pub(crate) inner: Arc<Inner>,
}

/// The library handle and the runtime it belongs to (the handle is released first).
pub(crate) struct Inner {
    pub(crate) handle: AbiOutbox,
    pub(crate) rt: Arc<Rt>,
}

impl std::fmt::Debug for AuditOutbox {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AuditOutbox").finish_non_exhaustive()
    }
}

impl AuditOutbox {
    /// The library runtime this outbox lives on: the one a server built with it starts its node
    /// on, and the one a same-process library shares with it (see
    /// [`composition`](crate::composition)). SDK-only.
    pub fn runtime(&self) -> crate::composition::SharedRuntime {
        crate::composition::SharedRuntime::from_rt(self.inner.rt.clone())
    }

    /// Open the outbox at `config.directory`, recovering the records an earlier open left. A
    /// configuration or storage failure is reported here (`InvalidConfig`, `Storage`, ...).
    ///
    /// Starts a library runtime for it with the default options (see the module docs);
    /// [`open_on_runtime`](Self::open_on_runtime) opens it on a runtime the caller
    /// configured and shares. That runtime belongs to the outbox's holders, not to
    /// [`close`](Self::close), which leaves it open: it closes when the last
    /// clone of the outbox, and of a server built with it, is dropped, or at once with
    /// `outbox.runtime().close()`.
    pub async fn open(config: OutboxConfig) -> Result<Self> {
        let rt = Rt::new(0).map_err(from_sdk)?;
        Self::open_on(rt, config).await
    }

    /// Open the outbox on `runtime` instead of a runtime of its own, so the outbox, a server
    /// ([`on_runtime`](crate::rpc::AsterServerBuilder::on_runtime)) and a same-process library
    /// share one configured runtime ([`SharedRuntime::start_with`](crate::composition::SharedRuntime::start_with)).
    /// The runtime outlives the outbox: its owner closes it, last, after the
    /// outbox's [`close`](Self::close) and the server's shutdown (neither closes it). Each
    /// operation of the outbox holds one slot of the runtime's operation budget while it is in
    /// flight; `OPERATION_LIMIT` is reported as [`AuditErrorKind::QueueOverloaded`] (nothing
    /// started).
    pub async fn open_on_runtime(
        runtime: &crate::composition::SharedRuntime,
        config: OutboxConfig,
    ) -> Result<Self> {
        Self::open_on(runtime.rt.clone(), config).await
    }

    async fn open_on(rt: Arc<Rt>, config: OutboxConfig) -> Result<Self> {
        let json = serde_json::to_vec(&serde_json::json!({"version": 1, "config": config}))
            .map_err(|e| AuditError::new(AuditErrorKind::InvalidConfig, e.to_string()))?;
        let core = rt.core().clone();
        let cleanup: Box<dyn FnOnce(Completion) + Send> = Box::new(move |c| {
            // The future was dropped: a handle that arrived anyway is released.
            if c.kind == sys::ASTER_EVENT_AUDIT_OUTBOX_OPENED && c.handle != 0 {
                drop(AbiOutbox::from_raw(core, c.handle));
            }
        });
        let completion = rt
            .operation_raw(
                |runtime, user_data| runtime.audit_outbox_open(&json, user_data),
                Some(cleanup),
                Context::Start,
            )
            .await
            .map_err(|e| from_sdk_for(e, AuditErrorKind::InvalidConfig))?;
        let completion = expect(completion, sys::ASTER_EVENT_AUDIT_OUTBOX_OPENED)?;
        Ok(AuditOutbox {
            inner: Arc::new(Inner {
                handle: AbiOutbox::from_raw(rt.core().clone(), completion.handle),
                rt,
            }),
        })
    }

    /// Record `event`. Returns its [`EventId`] once the event is **durably committed** locally;
    /// that is not delivery.
    ///
    /// Dropping the future does not undo an accepted event (the library never deletes it); it
    /// only loses the id. A [`CommitUncertain`](AuditErrorKind::CommitUncertain) failure means
    /// the event may be stored: never retry it blindly.
    pub async fn submit(&self, event: AuditEvent) -> Result<EventId> {
        let json = serde_json::to_vec(&serde_json::json!({"version": 1, "event": event}))
            .map_err(|e| AuditError::new(AuditErrorKind::InvalidEvent, e.to_string()))?;
        let completion = self
            .inner
            .rt
            .operation_raw(
                |_, user_data| self.inner.handle.submit(&json, user_data),
                None,
                Context::Serve,
            )
            .await
            .map_err(|e| from_sdk_for(e, AuditErrorKind::InvalidEvent))?;
        let completion = expect(completion, sys::ASTER_EVENT_AUDIT_OUTBOX_SUBMITTED)?;
        let id = String::from_utf8(completion.data).map_err(|_| {
            AuditError::new(AuditErrorKind::WorkerFailed, "the event id is not UTF-8")
        })?;
        Ok(EventId(id))
    }

    /// Wait until every event committed before the call has been delivered, up to `timeout`.
    /// A timeout, or a delivery that cannot proceed, leaves the events pending (and is the
    /// error); a zero `timeout` is [`Timeout`](AuditErrorKind::Timeout) at once.
    pub async fn flush(&self, timeout: Duration) -> Result<()> {
        if timeout.is_zero() {
            return Err(AuditError::new(
                AuditErrorKind::Timeout,
                "audit flush timed out",
            ));
        }
        let ms = u64::try_from(timeout.as_millis()).unwrap_or(u64::MAX);
        self.unit(|handle, user_data| handle.flush(ms, user_data))
            .await
    }

    /// Stop the shared workers and release the storage, keeping pending records for the next
    /// open. Every clone becomes closed; later calls fail with `Closed`.
    ///
    /// Await this even when a [`flush`](Self::flush) failed or timed out: the records it could
    /// not deliver stay pending in the directory and are recovered by the next open. It does
    /// not close the runtime (a server's shutdown does not either; the runtime's owner does,
    /// last). It makes progress when the runtime's operation budget is spent: the library
    /// admits a close beyond the budget, and a close it still refuses for capacity
    /// (its reserve of closes is in use) is repeated until it is admitted. A refusal is never
    /// reported as a flush or as a close that happened.
    pub async fn close(&self) -> Result<()> {
        // A refusal for capacity is local and definite (nothing started), so it is repeated:
        // with the library's close reserve (ABI 9.31) it means sixteen other closes of the
        // runtime are in flight, and one of them completes without waiting on anything.
        let mut pause = Duration::from_millis(1);
        loop {
            let started = self
                .inner
                .rt
                .operation_raw(
                    |_, user_data| self.inner.handle.close(user_data),
                    None,
                    Context::Serve,
                )
                .await;
            match started {
                Err(e) if e.is_operation_limit() => {
                    self.inner.rt.note_close_refused();
                    tokio::time::sleep(pause).await;
                    pause = (pause * 2).min(Duration::from_millis(50));
                }
                other => {
                    let completion =
                        other.map_err(|e| from_sdk_for(e, AuditErrorKind::WorkerFailed))?;
                    return expect(completion, sys::ASTER_EVENT_UNIT_RESULT).map(|_| ());
                }
            }
        }
    }

    async fn unit(
        &self,
        start: impl FnOnce(
            &AbiOutbox,
            u64,
        )
            -> std::result::Result<crate::abi::core::Operation, crate::abi::core::Error>,
    ) -> Result<()> {
        let completion = self
            .inner
            .rt
            .operation_raw(
                |_, user_data| start(&self.inner.handle, user_data),
                None,
                Context::Serve,
            )
            .await
            .map_err(|e| from_sdk_for(e, AuditErrorKind::WorkerFailed))?;
        expect(completion, sys::ASTER_EVENT_UNIT_RESULT).map(|_| ())
    }
}

/// `completion` when it is the success event of kind `ok`; otherwise the failure it reports.
fn expect(completion: Completion, ok: u32) -> Result<Completion> {
    if completion.kind == ok && completion.status == 0 {
        return Ok(completion);
    }
    let message = String::from_utf8_lossy(&completion.data).into_owned();
    let kind = AuditErrorKind::from_code(completion.error_code).unwrap_or(
        // No audit code: the runtime closed under the operation, or the handle is gone.
        if message == "runtime closed" || matches!(completion.status, 2 | 3 | 9) {
            AuditErrorKind::Closed
        } else {
            AuditErrorKind::WorkerFailed
        },
    );
    Err(AuditError::new(kind, message))
}

fn from_sdk(e: SdkError) -> AuditError {
    from_sdk_for(e, AuditErrorKind::WorkerFailed)
}

/// An SDK error (a call refused before it started, or a runtime that is closing) as an audit
/// error: `Closed` for what is gone, `rejected` for an argument the library refused,
/// `QueueOverloaded` for `OPERATION_LIMIT` (nothing started).
fn from_sdk_for(e: SdkError, rejected: AuditErrorKind) -> AuditError {
    let message = e.to_string();
    if e.rpc_code() == Some(crate::rpc::StatusCode::Cancelled) {
        return AuditError::new(AuditErrorKind::Closed, message);
    }
    // The translator turns `INVALID_ARGUMENT` into this variant (no ABI failure kept).
    if matches!(e, SdkError::InvalidArgument(_)) {
        return AuditError::new(rejected, message);
    }
    match e.abi_failure().map(|f| f.status) {
        Some("ASTER_STATUS_NOT_FOUND" | "ASTER_STATUS_ALREADY_CLOSED") => {
            AuditError::new(AuditErrorKind::Closed, message)
        }
        Some("ASTER_STATUS_INVALID_ARGUMENT") => AuditError::new(rejected, message),
        // The runtime's operation budget is spent (brief decision 23): the library refused to
        // start the operation, so nothing was submitted or changed, and the caller may retry
        // once another operation finishes. `QueueOverloaded` is the facade's "not accepted,
        // retry later"; `WorkerFailed` would say the worker died, and a caller that must not
        // duplicate an event could not tell this refusal from an uncertain result.
        Some("ASTER_STATUS_OPERATION_LIMIT") => {
            AuditError::new(AuditErrorKind::QueueOverloaded, message)
        }
        _ => AuditError::new(AuditErrorKind::WorkerFailed, message),
    }
}

#[cfg(test)]
mod mapping_tests {
    use super::*;
    use crate::abi::core::{Error as AbiError, Status};
    use crate::error::{translate, Context};

    fn failure(raw: i32) -> SdkError {
        translate(
            AbiError {
                raw,
                status: Status::from_raw(raw),
                message: "the library's text".into(),
                required_len: None,
            },
            Context::Serve,
        )
    }

    /// `OPERATION_LIMIT` (brief decision 23) is the library refusing to start the operation
    /// because the runtime's budget is spent: nothing was submitted, the caller may retry once
    /// an operation finishes. It must reach the caller as that capacity refusal
    /// (`QueueOverloaded`, the facade's "not accepted, retry later"), not as `WorkerFailed`,
    /// which says the worker died and the outcome may be anything.
    #[test]
    fn an_operation_limit_refusal_is_a_capacity_error_not_a_worker_failure() {
        for rejected in [
            AuditErrorKind::InvalidEvent,
            AuditErrorKind::InvalidConfig,
            AuditErrorKind::WorkerFailed,
        ] {
            let e = from_sdk_for(failure(18), rejected);
            assert_eq!(e.kind(), AuditErrorKind::QueueOverloaded, "{e}");
            assert!(e.message.contains("the library's text"), "{e}");
        }
        // The neighbours keep their mapping.
        assert_eq!(
            from_sdk_for(failure(2), AuditErrorKind::InvalidEvent).kind(),
            AuditErrorKind::Closed
        );
        assert_eq!(
            from_sdk_for(failure(7), AuditErrorKind::InvalidEvent).kind(),
            AuditErrorKind::WorkerFailed
        );
    }

    /// A start the library refused as `INVALID_ARGUMENT` reaches the SDK as
    /// `Error::InvalidArgument` (the translator's `Start` and `Serve` contexts), which the module
    /// docs promise is `InvalidConfig` for `open` and `InvalidEvent` for `submit`, not
    /// `WorkerFailed`.
    #[test]
    fn a_refused_argument_is_the_rejected_kind_not_a_worker_failure() {
        for context in [Context::Start, Context::Serve] {
            let e = translate(
                AbiError {
                    raw: 1,
                    status: Status::from_raw(1),
                    message: "bad config".into(),
                    required_len: None,
                },
                context,
            );
            assert_eq!(
                from_sdk_for(e, AuditErrorKind::InvalidConfig).kind(),
                AuditErrorKind::InvalidConfig
            );
        }
    }
}
