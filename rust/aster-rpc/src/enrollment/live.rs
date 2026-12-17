//! The live half of enrollment on a running server: the revocation stream
//! ([`Enrollment::revocations`]) and the recheck of an admitted peer ([`Enrollment::check_peer`]).
//! Reached through [`AsterServer::enrollment`](crate::rpc::AsterServer::enrollment).
//!
//! * [`DenialReason`] is the library's `{code, definite, detail}`;
//!   [`EnrollmentReadiness`] carries the library's readiness JSON as typed fields.
//! * [`Revocations`] reports a missed revocation as `Err(RecvError::Lagged(n))`.
//! * Each receiver from `revocations()` sees every revocation sent after it subscribes. The
//!   first call starts this crate's single reader (the library serializes reads on one
//!   enrollment), so the first receiver also sees revocations buffered since the server started.
//!
//! The other enrollment operations (`peer_claims`, `check_local_principal`, `status`,
//! `credential`, `replace_credential`, `enroll`) live in [`operations`](super::operations); this
//! handle forwards to them.

use std::sync::{Arc, Mutex};

use serde_json::Value;
use tokio::sync::broadcast;

use super::{AdmissionError, RecvError, TryRecvError};
use crate::error::{Context, Error, Result};
use crate::node::Node;
use aster_sys as sys;

/// Why the library revoked a peer, with its kind and detail kept.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DenialReason {
    /// The reason's name in snake case: `node_revoked`, `registration_superseded`,
    /// `credential_revoked`, `issuer_revoked`, `root_rotated`, `clock_skew`, ...
    pub code: String,
    /// A definite denial (as opposed to one that depends on the clock or on policy that could not
    /// be evaluated).
    pub definite: bool,
    /// The reason's detail where it has one (a clock offset, a policy error), else `None`.
    pub detail: Option<String>,
}

impl DenialReason {
    /// The reason an `aster_denial_reason_t` names (C ABI 9.37), or `None` for
    /// `ASTER_DENIAL_REASON_UNSPECIFIED` and for a code this SDK does not know. It carries no
    /// detail: the event's message has the library's account.
    pub(crate) fn from_abi(code: u64) -> Option<Self> {
        // (name, definite), in the library's order; `definite` as the library classifies the
        // reason (a denial that justifies revoking an admitted session).
        const REASONS: [(&str, bool); 15] = [
            ("node_revoked", true),
            ("registration_superseded", true),
            ("registration_rejected", true),
            ("policy_state_unavailable", false),
            ("credential_revoked", true),
            ("issuer_revoked", true),
            ("invalid_validity", true),
            ("root_rotated", true),
            ("clock_skew", false),
            ("policy_did_not_match", true),
            ("missing_evidence", false),
            ("policy_error", false),
            ("policy_timeout", false),
            ("consumer", true),
            ("refused_by_peer", true),
        ];
        let index = usize::try_from(code).ok()?.checked_sub(1)?;
        let (name, definite) = REASONS.get(index)?;
        Some(DenialReason {
            code: (*name).to_owned(),
            definite: *definite,
            detail: None,
        })
    }

    /// `{"code", "definite", "detail"}`, the shape of a revocation and of a standing's denial.
    pub(crate) fn from_value(reason: &Value) -> Result<Self> {
        Ok(DenialReason {
            code: reason["code"]
                .as_str()
                .ok_or_else(|| Error::Transport(anyhow::anyhow!("a denial reason has no code")))?
                .to_owned(),
            definite: reason["definite"].as_bool().unwrap_or(false),
            detail: match &reason["detail"] {
                Value::Null => None,
                Value::String(text) => Some(text.clone()),
                other => Some(other.to_string()),
            },
        })
    }
}

/// A formerly admitted peer the library revoked: every connection of it is already closed and its
/// roles are gone from the next call. Cancel its jobs and output access.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EnrollmentRevoked {
    /// The peer's node id (32 bytes).
    pub peer: [u8; 32],
    pub reason: DenialReason,
}

/// What a reader of the library's revocation queue gets: a revocation, or a count of missed ones.
#[derive(Clone, Debug)]
pub(crate) enum Event {
    Revoked(EnrollmentRevoked),
    Lagged(u64),
}

impl Event {
    /// `{"peer": "<hex32>", "reason": {"code", "definite", "detail"}}` or `{"lagged": n}`.
    pub(crate) fn from_json(body: &[u8]) -> Result<Event> {
        let malformed = |what: &str| Error::Transport(anyhow::anyhow!("a revocation {what}"));
        let value: Value = serde_json::from_slice(body).map_err(|e| Error::Transport(e.into()))?;
        if let Some(missed) = value["lagged"].as_u64() {
            return Ok(Event::Lagged(missed));
        }
        let peer = value["peer"]
            .as_str()
            .and_then(|hex| hex::decode(hex).ok())
            .and_then(|bytes| <[u8; 32]>::try_from(bytes).ok())
            .ok_or_else(|| malformed("has no peer"))?;
        let reason = DenialReason::from_value(&value["reason"])
            .map_err(|_| malformed("has no reason code"))?;
        Ok(Event::Revoked(EnrollmentRevoked { peer, reason }))
    }
}

/// How many revocations a receiver holds before it lags (native's channel holds at least 128;
/// this is the SDK queue behind the library's).
pub(crate) const REVOCATION_CAPACITY: usize = 128;

/// Revocations of formerly admitted peers (see [`Enrollment::revocations`]).
pub struct Revocations {
    rx: broadcast::Receiver<Event>,
}

impl Revocations {
    pub(crate) fn new(rx: broadcast::Receiver<Event>) -> Self {
        Self { rx }
    }

    /// The next revocation. `Err(Lagged(n))` says `n` were missed (dropped by the library's queue
    /// or by this receiver falling behind): recheck every peer relied on. `Err(Closed)` when
    /// the server has stopped or its enrollment was released. Cancel-safe: a dropped call
    /// consumes nothing.
    pub async fn recv(&mut self) -> std::result::Result<EnrollmentRevoked, RecvError> {
        match self.rx.recv().await? {
            Event::Revoked(revoked) => Ok(revoked),
            Event::Lagged(missed) => Err(RecvError::Lagged(missed)),
        }
    }

    /// The next revocation if one is queued.
    pub fn try_recv(&mut self) -> std::result::Result<EnrollmentRevoked, TryRecvError> {
        match self.rx.try_recv()? {
            Event::Revoked(revoked) => Ok(revoked),
            Event::Lagged(missed) => Err(TryRecvError::Lagged(missed)),
        }
    }
}

/// Where a peer's admission evidence came from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EvidenceSource {
    /// A credential chain the peer presented.
    Chain,
    /// A registration the root published.
    Registration,
}

/// This node's clock status when enrollment was installed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ClockSynchronization {
    Synchronized,
    Unsynchronized,
    NotChecked,
}

/// The policy synchronization an admission rests on.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PolicySynchronization {
    pub completed_at: u64,
    /// `"root"`, or the replica's hex node id.
    pub source: String,
    pub observed_revision: Option<u64>,
}

/// A peer's membership as of the check, never operation permission.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EnrollmentReadiness {
    pub peer: [u8; 32],
    pub source: EvidenceSource,
    pub policy_sync: Option<PolicySynchronization>,
    /// The direct address the peer was observed at, when the selected path is direct.
    pub observed_source: Option<String>,
    pub local_clock: ClockSynchronization,
}

impl EnrollmentReadiness {
    fn from_json(body: &[u8]) -> Result<Self> {
        Self::from_value(&serde_json::from_slice(body).map_err(|e| Error::Transport(e.into()))?)
    }

    /// The library's readiness object (`aster_enrollment_enroll`'s `readiness`).
    pub(crate) fn from_value(v: &Value) -> Result<Self> {
        let bad = |what: &str| Error::Transport(anyhow::anyhow!("readiness {what}"));
        let peer = v["peer"]
            .as_str()
            .and_then(|hex| hex::decode(hex).ok())
            .and_then(|bytes| <[u8; 32]>::try_from(bytes).ok())
            .ok_or_else(|| bad("has no peer"))?;
        let source = match v["source"].as_str() {
            Some("chain") => EvidenceSource::Chain,
            Some("registration") => EvidenceSource::Registration,
            _ => return Err(bad("has an unknown source")),
        };
        let local_clock = match v["local_clock"].as_str() {
            Some("synchronized") => ClockSynchronization::Synchronized,
            Some("unsynchronized") => ClockSynchronization::Unsynchronized,
            _ => ClockSynchronization::NotChecked,
        };
        let sync = &v["policy_sync"];
        let policy_sync = sync.is_object().then(|| PolicySynchronization {
            completed_at: sync["completed_at"].as_u64().unwrap_or(0),
            source: sync["source"].as_str().unwrap_or_default().to_owned(),
            observed_revision: sync["observed_revision"].as_u64(),
        });
        Ok(Self {
            peer,
            source,
            policy_sync,
            observed_source: v["observed_source"].as_str().map(str::to_owned),
            local_clock,
        })
    }
}

/// The pump's state. The reader task owns the only strong sender; this holds a weak one, so a
/// task that is dropped (its Tokio runtime went away) without reaching its tail ends the stream
/// anyway, and nothing here keeps it open.
enum Pump {
    NotStarted,
    Running(broadcast::WeakSender<Event>),
}

struct Inner {
    node: Node,
    handle: tokio::runtime::Handle,
    /// Set when the server's stop has completed.
    stopped: Arc<crate::bridge::Latch>,
    pump: Mutex<Pump>,
}

/// A running server's enrollment.
/// Cheap to clone.
#[derive(Clone)]
pub struct Enrollment {
    inner: Arc<Inner>,
}

impl Enrollment {
    /// The node this enrollment is installed on.
    pub(crate) fn node(&self) -> &Node {
        &self.inner.node
    }

    pub(crate) fn new(
        node: Node,
        handle: tokio::runtime::Handle,
        stopped: Arc<crate::bridge::Latch>,
    ) -> Option<Self> {
        node.inner.enrollment.as_ref()?;
        Some(Self {
            inner: Arc::new(Inner {
                node,
                handle,
                stopped,
                pump: Mutex::new(Pump::NotStarted),
            }),
        })
    }

    /// Revocations of formerly admitted peers. The first call starts the
    /// one task that reads the library's queue (`aster_enrollment_next_revocation`, buffered
    /// since the server started and serialized per enrollment) and feeds a broadcast. The task
    /// owns the only strong sender: it ends when the server stops, the library says the
    /// enrollment is released, or its Tokio runtime is dropped, and the receivers then see
    /// `Closed`; a later call after that returns a closed receiver. A refusal for operation
    /// capacity (`OPERATION_LIMIT`) is not an end: the reader waits and arms again.
    ///
    /// **What a receiver sees.** The reader republishes what the library buffered since the
    /// server started, so every receiver subscribed before it does (the first call's receiver,
    /// and a second taken at once) can see a revocation that happened before it subscribed, and
    /// the first can lag over a large backlog. These are historical notifications, delivered by
    /// the SDK's reader, not the current standing: a consumer that needs the current standing
    /// calls [`check_peer`](Self::check_peer). `Lagged(n)` is a recheck-all signal from either
    /// buffer (the library's queue or this broadcast); `n` is not an exact end-to-end count,
    /// since a library lag marker is itself one item the broadcast can evict.
    pub fn revocations(&self) -> Revocations {
        let mut pump = self.inner.pump.lock().unwrap_or_else(|e| e.into_inner());
        if let Pump::Running(weak) = &*pump {
            return match weak.upgrade() {
                Some(sender) => Revocations::new(sender.subscribe()),
                // The reader is gone: a receiver that starts closed.
                None => Revocations::new(broadcast::channel(1).1),
            };
        }
        let (sender, rx) = broadcast::channel(REVOCATION_CAPACITY);
        *pump = Pump::Running(sender.downgrade());
        let inner = self.inner.clone();
        self.inner.handle.spawn(async move {
            let stopped = inner.stopped.clone();
            crate::bridge::either(read_revocations(&inner.node, sender), stopped.wait()).await;
        });
        Revocations::new(rx)
    }

    /// Recheck an admitted peer against current policy: the call to make before a sensitive
    /// operation. `Err(AdmissionError::Denied)` is a definite denial (the
    /// only kind that revokes a session), `NotAdmitted` that the peer has no session and must
    /// enroll, `Unavailable` that policy could not be evaluated now (retry; also a library or
    /// runtime failure), `ClockSkew` a clock outside
    /// the leeway.
    pub async fn check_peer(
        &self,
        peer: &[u8; 32],
    ) -> std::result::Result<EnrollmentReadiness, AdmissionError> {
        let node = &self.inner.node;
        let unavailable = |why: String| AdmissionError::Unavailable(why);
        let Some(enrollment) = &node.inner.enrollment else {
            return Err(unavailable("enrollment is not installed".into()));
        };
        // The library takes the peer as its 64-character hex node id.
        let peer_hex = hex::encode(peer);
        let completion = node
            .inner
            .rt
            .operation_raw(
                |_runtime, user_data| enrollment.check_peer(peer_hex.as_bytes(), user_data),
                None,
                Context::Other,
            )
            .await
            .map_err(|e| unavailable(e.to_string()))?;
        if completion.kind == sys::ASTER_EVENT_ENROLLMENT_RESULT && completion.status == 0 {
            return EnrollmentReadiness::from_json(&completion.data)
                .map_err(|e| unavailable(e.to_string()));
        }
        let message = String::from_utf8_lossy(&completion.data).into_owned();
        Err(
            AdmissionError::from_flags(completion.flags, completion.related, &message)
                .unwrap_or(unavailable(message)),
        )
    }
}

/// How long the reader waits before it arms again after a refusal for operation capacity.
const CAPACITY_RETRY_INITIAL: std::time::Duration = std::time::Duration::from_millis(10);
const CAPACITY_RETRY_MAX: std::time::Duration = std::time::Duration::from_millis(250);

/// The reader: arm one `next_revocation` at a time and republish what completes. The caller
/// races it against the server's stop (which also cancels a wait for capacity). Dropping the
/// future drops `feed`, the only strong sender, which closes every receiver.
async fn read_revocations(node: &Node, feed: broadcast::Sender<Event>) {
    let rt = node.inner.rt.clone();
    let mut backoff = CAPACITY_RETRY_INITIAL;
    loop {
        let Some(enrollment) = &node.inner.enrollment else {
            return;
        };
        let done = rt
            .operation(
                |_runtime, user_data| enrollment.next_revocation(user_data),
                sys::ASTER_EVENT_ENROLLMENT_RESULT,
                None,
                Context::Other,
            )
            .await;
        let done = match done {
            Ok(done) => {
                backoff = CAPACITY_RETRY_INITIAL;
                done
            }
            // The runtime's operation budget is spent for now (the library started nothing):
            // wait for capacity and arm again, keeping the one reader.
            Err(e) if e.is_operation_limit() => {
                tokio::time::sleep(backoff).await;
                backoff = (backoff * 2).min(CAPACITY_RETRY_MAX);
                continue;
            }
            Err(e) => {
                if is_known_end(&e) {
                    tracing::debug!(error = %e, "the revocation stream ends");
                } else {
                    tracing::warn!(error = %e, "the revocation reader failed; the revocation stream ends");
                }
                return;
            }
        };
        match Event::from_json(&done.data) {
            Ok(event) => {
                // No receiver is not an error, as native's broadcast.
                let _ = feed.send(event);
            }
            Err(e) => {
                tracing::error!(error = %e, "malformed revocation; the revocation stream ends");
                return;
            }
        }
    }
}

/// The ways a read ends that are a stop or a release, not a failure: the enrollment was released
/// (`ALREADY_CLOSED`, `NOT_FOUND`), or the runtime is closing.
fn is_known_end(error: &Error) -> bool {
    matches!(
        error.abi_failure().map(|f| f.status),
        Some("ASTER_STATUS_ALREADY_CLOSED" | "ASTER_STATUS_NOT_FOUND" | "ASTER_STATUS_CANCELLED")
    ) || error.rpc_code() == Some(crate::rpc::StatusCode::Cancelled)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn revoked(peer: u8) -> Event {
        Event::Revoked(EnrollmentRevoked {
            peer: [peer; 32],
            reason: DenialReason {
                code: "node_revoked".into(),
                definite: true,
                detail: None,
            },
        })
    }

    #[test]
    fn a_revocation_keeps_its_peer_and_reason_and_a_lag_is_a_count() {
        let body = format!(
            r#"{{"peer":"{}","reason":{{"code":"clock_skew","definite":false,"detail":-7}}}}"#,
            hex::encode([9u8; 32])
        );
        match Event::from_json(body.as_bytes()).unwrap() {
            Event::Revoked(r) => {
                assert_eq!(r.peer, [9; 32]);
                assert_eq!(r.reason.code, "clock_skew");
                assert!(!r.reason.definite);
                assert_eq!(r.reason.detail.as_deref(), Some("-7"));
            }
            other => panic!("{other:?}"),
        }
        assert!(matches!(
            Event::from_json(br#"{"lagged":3}"#).unwrap(),
            Event::Lagged(3)
        ));
        assert!(Event::from_json(br#"{"peer":"zz","reason":{}}"#).is_err());
        assert!(Event::from_json(b"not json").is_err());
    }

    #[tokio::test]
    async fn a_receiver_that_falls_behind_is_told_how_many_it_missed_and_then_catches_up() {
        let (tx, rx) = broadcast::channel(4);
        let mut revocations = Revocations::new(rx);
        for i in 0..10u8 {
            tx.send(revoked(i)).unwrap();
        }
        match revocations.recv().await {
            Err(RecvError::Lagged(n)) => assert_eq!(n, 6),
            other => panic!("{other:?}"),
        }
        assert_eq!(revocations.recv().await.unwrap().peer, [6; 32]);
        // The library's own `lagged` is the same variant.
        tx.send(Event::Lagged(2)).unwrap();
        for _ in 0..3 {
            let _ = revocations.recv().await;
        }
        assert!(matches!(
            revocations.recv().await,
            Err(RecvError::Lagged(2))
        ));
    }

    #[tokio::test]
    async fn the_end_of_the_stream_is_closed_and_a_dropped_recv_consumes_nothing() {
        let (tx, rx) = broadcast::channel(4);
        let mut revocations = Revocations::new(rx);
        // A recv that is dropped while waiting takes nothing.
        let waiting =
            tokio::time::timeout(std::time::Duration::from_millis(20), revocations.recv()).await;
        assert!(waiting.is_err());
        tx.send(revoked(1)).unwrap();
        assert_eq!(revocations.recv().await.unwrap().peer, [1; 32]);
        assert!(matches!(revocations.try_recv(), Err(TryRecvError::Empty)));
        drop(tx);
        assert!(matches!(revocations.recv().await, Err(RecvError::Closed)));
    }
}

#[cfg(test)]
mod denial_reason_tests {
    use super::DenialReason;
    use aster_sys as sys;

    /// The table follows the library's numbering: every named constant maps to its own code.
    #[test]
    fn each_abi_reason_maps_to_its_code() {
        let cases = [
            (sys::ASTER_DENIAL_REASON_NODE_REVOKED, "node_revoked", true),
            (
                sys::ASTER_DENIAL_REASON_REGISTRATION_SUPERSEDED,
                "registration_superseded",
                true,
            ),
            (
                sys::ASTER_DENIAL_REASON_REGISTRATION_REJECTED,
                "registration_rejected",
                true,
            ),
            (
                sys::ASTER_DENIAL_REASON_POLICY_STATE_UNAVAILABLE,
                "policy_state_unavailable",
                false,
            ),
            (
                sys::ASTER_DENIAL_REASON_CREDENTIAL_REVOKED,
                "credential_revoked",
                true,
            ),
            (
                sys::ASTER_DENIAL_REASON_ISSUER_REVOKED,
                "issuer_revoked",
                true,
            ),
            (
                sys::ASTER_DENIAL_REASON_INVALID_VALIDITY,
                "invalid_validity",
                true,
            ),
            (sys::ASTER_DENIAL_REASON_ROOT_ROTATED, "root_rotated", true),
            (sys::ASTER_DENIAL_REASON_CLOCK_SKEW, "clock_skew", false),
            (
                sys::ASTER_DENIAL_REASON_POLICY_DID_NOT_MATCH,
                "policy_did_not_match",
                true,
            ),
            (
                sys::ASTER_DENIAL_REASON_MISSING_EVIDENCE,
                "missing_evidence",
                false,
            ),
            (sys::ASTER_DENIAL_REASON_POLICY_ERROR, "policy_error", false),
            (
                sys::ASTER_DENIAL_REASON_POLICY_TIMEOUT,
                "policy_timeout",
                false,
            ),
            (sys::ASTER_DENIAL_REASON_CONSUMER, "consumer", true),
            (
                sys::ASTER_DENIAL_REASON_REFUSED_BY_PEER,
                "refused_by_peer",
                true,
            ),
        ];
        for (code, name, definite) in cases {
            let reason = DenialReason::from_abi(u64::from(code)).expect(name);
            assert_eq!((reason.code.as_str(), reason.definite), (name, definite));
        }
        assert_eq!(
            DenialReason::from_abi(u64::from(sys::ASTER_DENIAL_REASON_UNSPECIFIED)),
            None
        );
        assert_eq!(DenialReason::from_abi(16), None);
    }
}
