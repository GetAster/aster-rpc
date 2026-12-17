//! The shared promotion operation (L8) through the library
//! (`aster_enrollment_promote_first_registrations`): [`Node::promote_first_registrations`].
//!
//! The operation reviews the observations namespace once and writes a revision-1 first
//! registration, as the root, for each node an eligible issuer enrolled whose chain still
//! verifies. It never infers a revocation and never replaces a record. This is the issuer-only
//! path: there is no subject list and no claims override, and the root secret is not in the
//! request (the caller holds a memory-only [`RootAuthor`]).
//!
//! # Contracts
//!
//! * **Local commit.** `committed` means durably written to this node's replica of the
//!   destination document; delivery to peers is the caller's own result. The report carries each
//!   committed entry's exact bytes, so delivery can be retried without a new revision.
//! * **The caller owns the transaction.** Hold the cross-process publisher lock for the whole
//!   call. Pass the lock's guard to [`PromoteRegistrations::holding`]: it is released only after
//!   the library call has returned (or, when the call is still queued and its future is
//!   dropped, when the queued job is removed), so a cancelled await cannot release the lock
//!   while a write is in flight. The work runs to completion even if the future is dropped.
//! * **One deadline.** The budget starts when the method is called and covers the time the call
//!   waits for a pool slot, the lock acquisition, the review and the reads. It is checked in
//!   the worker before the library is invoked and only the remaining budget is passed on. A
//!   call that expired in the queue never invoked the library: its report is
//!   [`PassAbort::ExpiredBeforeStart`] with no subjects and no writes. No write starts after the
//!   deadline; a durable write already in flight may finish after it.
//! * **Incomplete policy writes nothing.** [`PolicyState::Incomplete`] is a result, not an error.

use std::any::Any;
use std::collections::BTreeSet;
use std::time::{Duration, Instant};

use serde::{Deserialize, Deserializer};

use crate::abi::core::Error as AbiError;
use crate::bridge::pool::Spec;
use crate::docs::{Doc, RootAuthor};
use crate::error::{Context, Error};
use crate::id::PublicKey;

/// Where the registrations are written.
#[derive(Clone)]
pub enum PromotionDestination {
    /// The fleet document.
    Fleet,
    /// A membership document, one of the request's `membership` documents.
    Membership(Doc),
}

/// A promotion request. Build it with [`PromoteRegistrations::new`].
pub struct PromoteRegistrations {
    author: RootAuthor,
    fleet: Doc,
    observations: Doc,
    membership: Vec<Doc>,
    destination: PromotionDestination,
    issuers: BTreeSet<[u8; 32]>,
    now: u64,
    budget: Duration,
    hold: Option<Box<dyn Any + Send>>,
}

impl PromoteRegistrations {
    /// Promote the nodes `issuers` enrolled. `fleet` and `observations` are documents of the
    /// node the call is made on (the observations namespace must be an active binding of the
    /// fleet). `now` is trusted UTC seconds. `budget` covers the whole call from the moment
    /// the method is called, queue time included. `issuers` must not be empty.
    pub fn new(
        author: RootAuthor,
        fleet: Doc,
        observations: Doc,
        issuers: impl IntoIterator<Item = PublicKey>,
        now: u64,
        budget: Duration,
    ) -> Self {
        Self {
            author,
            fleet,
            observations,
            membership: Vec::new(),
            destination: PromotionDestination::Fleet,
            issuers: issuers.into_iter().map(|key| key.to_bytes()).collect(),
            now,
            budget,
            hold: None,
        }
    }

    /// Every active membership binding's document. A binding the fleet makes active without a
    /// document supplied here disables the pass ([`IncompletePolicy::MembershipDocumentMissing`]).
    pub fn membership(mut self, documents: impl IntoIterator<Item = Doc>) -> Self {
        self.membership = documents.into_iter().collect();
        self
    }

    /// Write into a membership document (one of [`Self::membership`]) instead of the fleet.
    pub fn destination(mut self, destination: PromotionDestination) -> Self {
        self.destination = destination;
        self
    }

    /// Keep `guard` (the caller's publisher lock) alive until the library call has settled.
    pub fn holding(mut self, guard: impl Any + Send) -> Self {
        self.hold = Some(Box::new(guard));
        self
    }

    fn check_runtime(&self, runtime: u64) -> Result<(), Error> {
        let mut documents = vec![&self.fleet, &self.observations];
        documents.extend(&self.membership);
        if let PromotionDestination::Membership(doc) = &self.destination {
            documents.push(doc);
        }
        if self.author.runtime_id() != runtime
            || documents.iter().any(|d| d.runtime_id() != runtime)
        {
            return Err(Error::InvalidArgument(
                "a promotion document or the root author belongs to another node's runtime".into(),
            ));
        }
        if self.issuers.is_empty() {
            return Err(Error::InvalidArgument(
                "promotion needs at least one issuer".into(),
            ));
        }
        if self.budget.is_zero() {
            return Err(Error::InvalidArgument(
                "the promotion budget must be positive".into(),
            ));
        }
        Ok(())
    }

    fn to_json(&self, remaining: Duration) -> serde_json::Value {
        let destination = match &self.destination {
            PromotionDestination::Fleet => serde_json::json!("fleet"),
            PromotionDestination::Membership(doc) => {
                serde_json::json!({ "membership": doc.raw_handle() })
            }
        };
        serde_json::json!({
            "author": self.author.raw_handle(),
            "fleet": self.fleet.raw_handle(),
            "membership": self.membership.iter().map(Doc::raw_handle).collect::<Vec<_>>(),
            "observations": self.observations.raw_handle(),
            "destination": destination,
            "issuers": self.issuers.iter().map(hex::encode).collect::<Vec<_>>(),
            "now": self.now,
            // Rounded up, never zero: the library refuses a zero budget.
            "deadline_ms": remaining.as_millis().max(1) as u64,
        })
    }
}

/// The closure the pool runs for a deadline-bound library call: it holds `hold` until it
/// returns, checks `deadline` before invoking the library, and passes only the remaining budget
/// on. `Ok(None)` means it expired in the queue and the library was never invoked.
pub(crate) fn deadline_job<T>(
    deadline: Instant,
    hold: Option<Box<dyn Any + Send>>,
    call: impl FnOnce(Duration) -> Result<T, AbiError> + Send + 'static,
) -> impl FnOnce() -> Result<Option<T>, AbiError> + Send + 'static
where
    T: Send + 'static,
{
    move || {
        let _hold = hold;
        match deadline.checked_duration_since(Instant::now()) {
            Some(remaining) if !remaining.is_zero() => call(remaining).map(Some),
            _ => Ok(None),
        }
    }
}

fn hex32<'de, D: Deserializer<'de>>(d: D) -> Result<[u8; 32], D::Error> {
    let text = String::deserialize(d)?;
    hex::decode(&text)
        .ok()
        .and_then(|bytes| bytes.try_into().ok())
        .ok_or_else(|| serde::de::Error::custom("expected 64 hex characters"))
}
fn hex32_opt<'de, D: Deserializer<'de>>(d: D) -> Result<Option<[u8; 32]>, D::Error> {
    match Option::<String>::deserialize(d)? {
        None => Ok(None),
        Some(text) => hex::decode(&text)
            .ok()
            .and_then(|bytes| bytes.try_into().ok())
            .map(Some)
            .ok_or_else(|| serde::de::Error::custom("expected 64 hex characters")),
    }
}
fn hex_bytes<'de, D: Deserializer<'de>>(d: D) -> Result<Vec<u8>, D::Error> {
    let text = String::deserialize(d)?;
    hex::decode(&text).map_err(|_| serde::de::Error::custom("expected hex"))
}

/// A policy entry whose content has not arrived, with its signed write time.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
pub struct PendingEntry {
    /// The namespace (32 bytes).
    #[serde(deserialize_with = "hex32")]
    pub namespace: [u8; 32],
    pub key: String,
    /// When the advertised entry was written (microseconds since the epoch), as its signature
    /// says. It measures how old the entry is, not how long this node has lacked its bytes. It
    /// informs an operator status only.
    pub entry_written_at_us: u64,
}

/// Whether the policy was complete enough to promote.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum PolicyState {
    Complete,
    /// The pass was disabled: no review, no write.
    Incomplete {
        reasons: Vec<IncompletePolicy>,
    },
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(tag = "code", rename_all = "snake_case")]
pub enum IncompletePolicy {
    /// An active membership binding without a supplied document.
    MembershipDocumentMissing {
        #[serde(deserialize_with = "hex32")]
        namespace: [u8; 32],
    },
    /// A policy refresh left content pending or rejected records.
    Uncertain {
        pending: Vec<PendingEntry>,
        rejected: usize,
    },
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(tag = "code", rename_all = "snake_case")]
pub enum DeferralReason {
    /// The subject's newest in-scope observation has no local content yet; the oldest
    /// pending in-scope entry's write time, for operator status.
    ObservationPending {
        observation_key: String,
        entry_written_at_us: u64,
    },
    /// A registration entry exists with no complete local content.
    RegistrationContentPending {
        #[serde(deserialize_with = "hex32")]
        namespace: [u8; 32],
        entry_written_at_us: u64,
    },
    /// The observer's registration standing cannot be read yet.
    ObserverStandingUnresolved {
        #[serde(deserialize_with = "hex32")]
        observer: [u8; 32],
    },
    DeadlineReached,
    PassAborted,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(tag = "code", rename_all = "snake_case")]
pub enum RefusalReason {
    Tombstone {
        #[serde(deserialize_with = "hex32")]
        namespace: [u8; 32],
    },
    RegistrationDenied {
        #[serde(deserialize_with = "hex32")]
        namespace: [u8; 32],
        revision: u64,
        status: String,
    },
    ExistingUnreadable {
        #[serde(deserialize_with = "hex32")]
        namespace: [u8; 32],
        detail: String,
    },
    DeniedByPolicy {
        reason: String,
    },
    ChainInvalid {
        detail: String,
    },
    Ephemeral,
    ObserverNotQualified,
    InvalidRegistration {
        detail: String,
    },
    NoObservation,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(tag = "decision", rename_all = "snake_case")]
pub enum Decision {
    /// Durably written to this node's replica of `namespace`.
    Committed {
        #[serde(deserialize_with = "hex32")]
        namespace: [u8; 32],
        key: String,
        content_hash: String,
        len: u64,
        revision: u64,
        /// The exact bytes written, for retrying delivery.
        #[serde(deserialize_with = "hex_bytes")]
        bytes: Vec<u8>,
    },
    /// An active registration exists; nothing was written. `claims_match` is present only when
    /// the observed chain was verified and its claims compared.
    Unchanged {
        active_revision: u64,
        claims_match: Option<bool>,
    },
    Deferred {
        reason: DeferralReason,
    },
    Refused {
        reason: RefusalReason,
    },
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
pub struct SubjectDecision {
    #[serde(deserialize_with = "hex32")]
    pub subject: [u8; 32],
    #[serde(default, deserialize_with = "hex32_opt")]
    pub issuer: Option<[u8; 32]>,
    #[serde(flatten)]
    pub decision: Decision,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize)]
pub struct PromotionCounts {
    pub committed: usize,
    pub unchanged: usize,
    pub deferred: usize,
    pub refused: usize,
}

/// Why the pass stopped before finishing.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(tag = "code", rename_all = "snake_case")]
pub enum PassAbort {
    /// The deadline passed before the review finished: nothing was written.
    DeadlineBeforeReview,
    StorageFailed {
        detail: String,
    },
    /// A durable write failed; `subject` was not committed.
    WriteFailed {
        #[serde(deserialize_with = "hex32")]
        subject: [u8; 32],
        detail: String,
    },
    /// The live policy view became incomplete after the review; nothing further was written.
    PolicyIncomplete,
    /// SDK only, never sent by the library: the request waited for a pool slot until its
    /// deadline passed, so the library was never invoked. No subjects, no writes.
    #[serde(skip)]
    ExpiredBeforeStart,
}

/// What a promotion pass did.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
pub struct PromotionReport {
    pub policy: PolicyState,
    /// Sorted by subject.
    pub subjects: Vec<SubjectDecision>,
    pub counts: PromotionCounts,
    /// Review entries not attributable to a subject, and reviewed subjects outside the
    /// eligibility.
    pub ignored: usize,
    pub aborted: Option<PassAbort>,
}

impl PromotionReport {
    fn expired_before_start() -> Self {
        Self {
            policy: PolicyState::Complete,
            subjects: Vec::new(),
            counts: PromotionCounts::default(),
            ignored: 0,
            aborted: Some(PassAbort::ExpiredBeforeStart),
        }
    }
}

impl crate::node::Node {
    /// Run the shared promotion operation against this node's live enrollment. See the module
    /// documentation for the contracts. A node without enrollment, or a document or author of
    /// another node, is `InvalidArgument`; a request the library refuses (the fleet does not
    /// bind the observations namespace, a destination that was not supplied) is its error.
    ///
    /// The call blocks in the library, so it runs on the SDK's pool, which the budget covers.
    /// The request's documents, author and lock guard are held until the library call returns,
    /// even if this future is dropped.
    pub async fn promote_first_registrations(
        &self,
        mut request: PromoteRegistrations,
    ) -> Result<PromotionReport, Error> {
        // One monotonic deadline, captured before the request is queued.
        let deadline = Instant::now() + request.budget;
        if self.inner.enrollment.is_none() {
            return Err(Error::InvalidArgument(
                "promote_first_registrations needs a node with enrollment ([trust] / [enrollment])"
                    .into(),
            ));
        }
        request.check_runtime(self.inner.rt.id())?;
        let hold = request.hold.take();
        let node = self.clone();
        let job = deadline_job(deadline, hold, move |remaining| {
            // `request` moved here: its documents and author outlive the library call.
            let body = serde_json::to_vec(&request.to_json(remaining))
                .map_err(|e| AbiError::invalid(e.to_string()))?;
            node.inner
                .enrollment
                .as_ref()
                .expect("checked before the call")
                .promote_first_registrations(&body)
        });
        let out = self
            .inner
            .rt
            .blocking(Spec::call(0), Context::Other, job)
            .await?;
        match out {
            None => Ok(PromotionReport::expired_before_start()),
            Some(out) => serde_json::from_slice(&out).map_err(|e| Error::Transport(e.into())),
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::{mpsc, Arc};

    use super::*;
    use crate::bridge::pool::pool;

    /// A runtime id no other test uses, so the pool's per-runtime slots are this test's own.
    const RUNTIME: u64 = 0x7072_6f6d;

    /// Fill every call slot of the runtime, then queue the job under test behind them.
    #[test]
    fn a_call_that_expires_in_the_queue_never_invokes_the_library() {
        // The pool is process-wide: this test sets its budget, so it holds the lock.
        let _serial = crate::bridge::pool::TEST_SERIAL
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let rt = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_time()
            .build()
            .unwrap();
        rt.block_on(async {
            let slots = 2;
            crate::configure_blocking_pool(crate::PoolConfig {
                call_slots: slots,
                max_calls: 8,
                ..crate::PoolConfig::default()
            })
            .unwrap();
            let (started_tx, started_rx) = mpsc::channel::<()>();
            let mut gates = Vec::new();
            let mut blockers = Vec::new();
            for _ in 0..slots {
                let (release_tx, release_rx) = mpsc::channel::<()>();
                let started = started_tx.clone();
                blockers.push(tokio::spawn(pool().run(Spec::call(RUNTIME), move || {
                    started.send(()).unwrap();
                    let _ = release_rx.recv();
                })));
                gates.push(release_tx);
            }
            for _ in 0..slots {
                started_rx.recv().unwrap();
            }
            // The library call: counts its invocations.
            let invoked = Arc::new(AtomicUsize::new(0));
            let count = invoked.clone();
            let guard = Arc::new(());
            let held = guard.clone();
            let deadline = Instant::now() + Duration::from_millis(150);
            let job = deadline_job(deadline, Some(Box::new(held)), move |remaining| {
                count.fetch_add(1, Ordering::SeqCst);
                assert!(remaining <= Duration::from_millis(150));
                Ok::<_, AbiError>(vec![1u8])
            });
            let queued = tokio::spawn(pool().run(Spec::call(RUNTIME), job));
            // Queued behind a full runtime: it cannot start. Let its deadline pass, then free
            // one slot.
            tokio::time::sleep_until(tokio::time::Instant::now() + Duration::from_millis(250))
                .await; // short-wait-ok: the deadline of the request under test must pass
            assert_eq!(invoked.load(Ordering::SeqCst), 0, "it ran while queued");
            assert_eq!(
                Arc::strong_count(&guard),
                2,
                "the guard is held while queued"
            );
            gates.remove(0).send(()).unwrap();
            let outcome = queued.await.unwrap().unwrap().unwrap();
            assert!(
                outcome.is_none(),
                "expired before start is a definite result"
            );
            assert_eq!(invoked.load(Ordering::SeqCst), 0, "the library was invoked");
            assert_eq!(
                Arc::strong_count(&guard),
                1,
                "the guard is released after the job"
            );
            for gate in gates {
                gate.send(()).unwrap();
            }
            for blocker in blockers {
                blocker.await.unwrap().unwrap();
            }
            crate::configure_blocking_pool(crate::PoolConfig::default()).unwrap();
        });
    }

    /// The lock guard outlives a cancelled await: dropping the future of a call that is already
    /// running does not release the guard until the library call has returned.
    #[test]
    fn a_dropped_future_keeps_the_lock_until_the_running_call_settles() {
        let rt = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_time()
            .build()
            .unwrap();
        rt.block_on(async {
            let (started_tx, started_rx) = mpsc::channel::<()>();
            let (release_tx, release_rx) = mpsc::channel::<()>();
            let (done_tx, done_rx) = mpsc::channel::<()>();
            let guard = Arc::new(());
            let job = deadline_job(
                Instant::now() + Duration::from_secs(60),
                Some(Box::new(guard.clone())),
                move |_| {
                    started_tx.send(()).unwrap();
                    let _ = release_rx.recv();
                    done_tx.send(()).unwrap();
                    Ok::<_, AbiError>(1u8)
                },
            );
            let task = tokio::spawn(pool().run(Spec::call(RUNTIME + 1), job));
            started_rx.recv().unwrap();
            // The caller cancels its await while the write is in flight.
            task.abort();
            let _ = task.await;
            assert_eq!(
                Arc::strong_count(&guard),
                2,
                "the lock was released while the call was still running"
            );
            release_tx.send(()).unwrap();
            done_rx.recv().unwrap();
            // The job releases the guard right after the call returns.
            while Arc::strong_count(&guard) != 1 {
                tokio::task::yield_now().await;
            }
        });
    }

    #[test]
    fn a_call_inside_its_deadline_is_invoked_once_with_the_remaining_budget() {
        let invoked = Arc::new(AtomicUsize::new(0));
        let count = invoked.clone();
        // The caller's lock guard is still held while the library call runs.
        let guard = Arc::new(());
        let seen = guard.clone();
        let job = deadline_job(
            Instant::now() + Duration::from_secs(60),
            Some(Box::new(guard.clone())),
            move |remaining| {
                count.fetch_add(1, Ordering::SeqCst);
                assert!(
                    remaining <= Duration::from_secs(60) && remaining > Duration::from_secs(50)
                );
                assert_eq!(
                    Arc::strong_count(&seen),
                    3,
                    "the guard is held during the call"
                );
                Ok::<_, AbiError>(7u8)
            },
        );
        assert_eq!(job().unwrap(), Some(7));
        assert_eq!(invoked.load(Ordering::SeqCst), 1);
        assert_eq!(
            Arc::strong_count(&guard),
            1,
            "released once the call returned"
        );
    }

    #[test]
    fn a_failure_after_start_is_the_librarys_and_not_an_expiry() {
        let job = deadline_job(Instant::now() + Duration::from_secs(60), None, |_| {
            Err::<u8, _>(AbiError::invalid("refused"))
        });
        assert!(job().is_err());
    }
}
