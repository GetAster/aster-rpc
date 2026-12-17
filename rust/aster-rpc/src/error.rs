//! The error type, and the one translator from the handle layer's errors.
//!
//! A failure that came through the C ABI keeps the raw status and the
//! library's diagnostic as the error's `source` ([`AbiFailure`]): the status is lossy (an
//! `INTERNAL` is a catch-all, `NOT_FOUND` an absent value, a stale handle or a missing
//! resource), so a caller that needs the exact status reads it there.

use std::fmt;

use crate::abi::core::{Error as AbiError, Status};
use crate::rpc::StatusCode;

/// Errors returned by the Aster API.
///
/// Most failures from the library surface as [`Error::Transport`]; the other variants exist so
/// callers can match on the common, recognisable failure modes without string-matching.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    /// The document entry has synced but its content is not complete locally.
    #[error(transparent)]
    ContentPending(#[from] crate::docs::ContentPending),

    /// A blob was not found locally (and could not be fetched).
    #[error("blob not found: {0}")]
    BlobNotFound(String),

    /// A document / namespace was not found in the local replica.
    #[error("doc not found: {0}")]
    DocNotFound(String),

    /// A connection-level failure (dial, accept, or admission rejection).
    #[error("connection error: {0}")]
    Connection(String),

    /// A ticket failed to parse or decode.
    #[error("ticket error: {0}")]
    Ticket(String),

    /// An invalid argument was supplied to the API (bad length, bad hex, ...).
    #[error("invalid argument: {0}")]
    InvalidArgument(String),

    /// An RPC call returned a non-OK status. `code` is the [`StatusCode`] value; `details` are
    /// the trailer's key/value pairs, as sent.
    #[error("rpc error [{code}]: {message}")]
    Rpc {
        code: i32,
        message: String,
        details: Vec<(String, String)>,
    },

    /// Any other failure propagated from the library.
    #[error(transparent)]
    Transport(#[from] anyhow::Error),
}

/// Result alias used throughout the crate.
pub type Result<T> = std::result::Result<T, Error>;

/// The key of the trailer detail that marks a server refusal made before dispatch.
pub const NOT_DISPATCHED_DETAIL_KEY: &str = "aster.not_dispatched";

/// The key of the trailer detail a server that was stopped explicitly puts on the calls it held
/// (`CANCELLED` "server closed").
pub const SERVER_CLOSED_DETAIL_KEY: &str = "aster.server_closed";

/// The key of the trailer detail that marks a draining server's answer.
pub const DRAINING_DETAIL_KEY: &str = "aster.draining";

impl Error {
    /// An [`Error::Rpc`] with `code` and `message` and no details.
    pub fn rpc(code: StatusCode, message: impl Into<String>) -> Self {
        Error::Rpc {
            code: code.as_i32(),
            message: message.into(),
            details: Vec::new(),
        }
    }

    /// Whether this is a dial that missed its own deadline
    /// ([`Node::rpc_connect_within`](crate::Node::rpc_connect_within)): an
    /// [`Error::Connection`] whose reason starts with
    /// [`DIAL_DEADLINE_REASON`](crate::DIAL_DEADLINE_REASON).
    pub fn is_dial_deadline(&self) -> bool {
        matches!(self, Error::Connection(reason) if reason.starts_with(crate::DIAL_DEADLINE_REASON))
    }

    /// Whether this is a draining server's answer: `UNAVAILABLE` with the `aster.draining`
    /// detail, for a call it refused before dispatch (also [`is_not_dispatched`](Self::is_not_dispatched))
    /// or a connection it closed after the request was sent (the handler may have run: not
    /// `is_not_dispatched`). Retrying on the same connection cannot succeed; reconnect to another
    /// replica.
    pub fn is_draining(&self) -> bool {
        match self {
            Error::Rpc { code, details, .. } => {
                *code == StatusCode::Unavailable.as_i32()
                    && details.iter().any(|(k, _)| k == DRAINING_DETAIL_KEY)
            }
            _ => false,
        }
    }

    /// Whether this is the answer of a server that was stopped explicitly (`shutdown`, the C
    /// ABI's `aster_server_destroy`) while it held the call: `CANCELLED` with the
    /// `aster.server_closed` detail. The handler may have run, so only an idempotent call may
    /// be tried again, on another node. A `CANCELLED` without the detail (a local cancel, a
    /// closed runtime) is not this.
    pub fn is_server_closed(&self) -> bool {
        match self {
            Error::Rpc { code, details, .. } => {
                *code == StatusCode::Cancelled.as_i32()
                    && details
                        .iter()
                        .any(|(k, v)| k == SERVER_CLOSED_DETAIL_KEY && v == "true")
            }
            _ => false,
        }
    }

    /// Whether the server explicitly refused this attempt before dispatch.
    ///
    /// Through the C ABI the library reports it as the `aster.not_dispatched=true` trailer
    /// detail, and only when the underlying error is positively a refusal: never inferred from a
    /// generic reset, a local cancel, a disconnect or a plain `UNAVAILABLE`.
    ///
    /// `aster.draining` alone does not imply it: a draining server's refusal carries both details,
    /// but a connection it closed after the request was sent (grace expiry) carries only
    /// `aster.draining`, because the handler may have run.
    pub fn is_not_dispatched(&self) -> bool {
        match self {
            Error::Rpc { details, .. } => details
                .iter()
                .any(|(key, value)| key == NOT_DISPATCHED_DETAIL_KEY && value == "true"),
            _ => false,
        }
    }

    /// The status code of an [`Error::Rpc`] (unrecognised codes map to `Unknown`); `None` for
    /// every other variant.
    pub fn rpc_code(&self) -> Option<StatusCode> {
        match self {
            Error::Rpc { code, .. } => Some(StatusCode::from_i32(*code)),
            _ => None,
        }
    }

    /// Whether the library refused to start an operation because the runtime's operation budget
    /// was spent (`ASTER_STATUS_OPERATION_LIMIT`): a local refusal before anything started, so
    /// the call may be repeated once capacity frees (see
    /// [`RuntimeOptions`](crate::composition::RuntimeOptions)).
    pub fn is_operation_limit(&self) -> bool {
        self.abi_failure()
            .is_some_and(|f| f.status == "ASTER_STATUS_OPERATION_LIMIT")
    }

    /// The raw ABI failure underneath this error, when it came through the C ABI.
    pub fn abi_failure(&self) -> Option<&AbiFailure> {
        match self {
            Error::Transport(e) => e.downcast_ref::<AbiFailure>(),
            _ => None,
        }
    }
}

/// A failed ABI call, kept as the source of the [`Error`] it became: the raw status number,
/// its name and the library's diagnostic text.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AbiFailure {
    /// The `aster_status_t` number.
    pub raw: i32,
    /// The library's name of the status (`ASTER_STATUS_INVALID_ARGUMENT`, ...).
    pub status: &'static str,
    /// The library's diagnostic for the failing call.
    pub message: String,
}

impl fmt::Display for AbiFailure {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} ({}): {}", self.status, self.raw, self.message)
    }
}

impl std::error::Error for AbiFailure {}

impl From<&AbiError> for AbiFailure {
    fn from(e: &AbiError) -> Self {
        AbiFailure {
            raw: e.raw,
            status: e.status.name(),
            message: e.message.clone(),
        }
    }
}

/// What the failing call was, for the translator: the same status means different things
/// to different calls (decision 2 of the step 2 review).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Context {
    /// Starting a node or building its configuration.
    Start,
    /// Dialing a peer, or reading its address.
    Connect,
    /// A dial with its own deadline (`aster_connect_within`): its `TIMEOUT` is that
    /// deadline's expiry and nothing else.
    DialWithin,
    /// A call's channel, before or after its trailer.
    Call,
    /// Serving: the dispatch side.
    Serve,
    /// Decoding or encoding a ticket: the native facade reports every ticket failure as
    /// `Transport`, so a malformed ticket does too.
    Ticket,
    /// Anything else.
    Other,
}

/// The one translator: an ABI failure in `context` becomes an [`Error`]. A row no native
/// scenario pins maps to `Transport` carrying the structured failure (`INFO_NEEDED` in
/// CONTRACTS.md, "Errors"); it never implies a retry or a clean end of stream.
pub(crate) fn translate(error: AbiError, context: Context) -> Error {
    let failure = AbiFailure::from(&error);
    let transport = |failure: AbiFailure| Error::Transport(anyhow::Error::new(failure));
    match error.status {
        _ if context == Context::Ticket => transport(failure),
        Status::InvalidArgument => Error::InvalidArgument(error.message),
        // `NOT_FOUND` on a call or a dispatch is a call that is over (or a stale handle); the
        // raw status stays in the source.
        Status::NotFound | Status::AlreadyClosed => transport(failure),
        // The library's own refusal of a blocking call on a runtime thread is an SDK defect.
        Status::Unsupported => transport(failure),
        Status::Cancelled if context == Context::Call => Error::Rpc {
            code: StatusCode::Cancelled.as_i32(),
            message: error.message,
            details: Vec::new(),
        },
        // A dial that missed its own deadline (`aster_connect_within`, which completes only
        // that expiry with `TIMEOUT`): no exchange started, so a connection error carrying the
        // library's "dial deadline" reason, not an RPC `DEADLINE_EXCEEDED`, as the native facade.
        Status::Timeout if context == Context::DialWithin => Error::Connection(error.message),
        // An unreachable server or a lost connection while dialing.
        Status::Unavailable | Status::ConnectionRefused | Status::StreamReset
            if matches!(context, Context::Connect) =>
        {
            Error::Connection(error.message)
        }
        _ => transport(failure),
    }
}

impl From<AbiError> for Error {
    fn from(error: AbiError) -> Self {
        translate(error, Context::Other)
    }
}

/// The outcome of a call of a runtime that closed: `CANCELLED`, "runtime closed" (CONTRACTS.md,
/// "Runtime close").
pub(crate) fn runtime_closed() -> Error {
    Error::rpc(StatusCode::Cancelled, "runtime closed")
}

/// Wrap a failure from within the SDK that has no ABI status.
pub(crate) fn sdk_failure(message: impl Into<String>) -> Error {
    Error::Transport(anyhow::anyhow!(message.into()))
}

// These read the status names from the library, so they run only where one is linked.
#[cfg(all(test, aster_sdk_linked))]
mod tests {
    use super::*;

    fn abi(raw: i32, message: &str) -> AbiError {
        AbiError {
            raw,
            status: Status::from_raw(raw),
            message: message.to_string(),
            required_len: None,
        }
    }

    /// Only the deadline dial's own `TIMEOUT` is a dial-deadline connection error; the same
    /// status and text in any other context stays a structured transport failure.
    #[test]
    fn a_timeout_is_a_dial_deadline_only_from_the_deadline_dial() {
        let timeout = || abi(8, "dial deadline: no connection to abc within 500ms");
        let dial = translate(timeout(), Context::DialWithin);
        assert!(matches!(&dial, Error::Connection(_)), "{dial:?}");
        assert!(dial.is_dial_deadline());
        for context in [Context::Other, Context::Connect, Context::Call] {
            let other = translate(timeout(), context);
            assert!(
                matches!(other, Error::Transport(_)),
                "{context:?}: {other:?}"
            );
            assert!(!other.is_dial_deadline());
        }
    }

    #[test]
    fn a_refusal_is_a_refusal_only_by_its_detail() {
        let detail = |value: &str| Error::Rpc {
            code: StatusCode::Unavailable.as_i32(),
            message: "no".into(),
            details: vec![(NOT_DISPATCHED_DETAIL_KEY.into(), value.into())],
        };
        assert!(detail("true").is_not_dispatched());
        assert!(!detail("false").is_not_dispatched());
        assert!(!Error::rpc(StatusCode::Unavailable, "gone").is_not_dispatched());
        assert!(!Error::Connection("reset".into()).is_not_dispatched());
        let drain = Error::Rpc {
            code: StatusCode::Unavailable.as_i32(),
            message: "draining".into(),
            details: vec![(DRAINING_DETAIL_KEY.into(), "true".into())],
        };
        assert!(
            drain.is_draining() && !drain.is_not_dispatched(),
            "draining alone: the handler may have run"
        );
        let refusal = Error::Rpc {
            code: StatusCode::Unavailable.as_i32(),
            message: "draining".into(),
            details: vec![
                (DRAINING_DETAIL_KEY.into(), "true".into()),
                (NOT_DISPATCHED_DETAIL_KEY.into(), "true".into()),
            ],
        };
        assert!(refusal.is_draining() && refusal.is_not_dispatched());
    }

    #[test]
    fn a_failure_keeps_the_raw_status_as_its_source() {
        let e = translate(abi(7, "boom"), Context::Other);
        assert!(matches!(e, Error::Transport(_)));
        let failure = e.abi_failure().expect("the ABI failure is the source");
        assert_eq!((failure.raw, failure.status), (7, "ASTER_STATUS_INTERNAL"));
        assert!(failure.message.contains("boom"));
    }

    #[test]
    fn the_translator_follows_the_calls_context() {
        assert!(matches!(
            translate(abi(1, "bad"), Context::Start),
            Error::InvalidArgument(m) if m == "bad"
        ));
        assert!(matches!(
            translate(abi(19, "unreachable"), Context::Connect),
            Error::Connection(m) if m == "unreachable"
        ));
        // The same status on a call is not a connection error: it stays structured.
        assert!(matches!(
            translate(abi(19, "unreachable"), Context::Call),
            Error::Transport(_)
        ));
        assert_eq!(
            translate(abi(9, "runtime closed"), Context::Call).rpc_code(),
            Some(StatusCode::Cancelled)
        );
        // Never retryable or a clean end by default.
        assert!(translate(abi(2, "gone"), Context::Serve)
            .abi_failure()
            .is_some());
    }
}
