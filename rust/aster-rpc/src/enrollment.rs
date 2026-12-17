//! Enrollment, as far as the SDK carries it: the declarative path (`[trust]` / `[enrollment]`
//! through [`AsterConfig`](crate::AsterConfig), installed by the library when a server or client
//! starts), the decision a refused node gets ([`AdmissionError`]), and and the issuing half.
//!
//! No enrollment engine lives in this crate : chains, policy,
//! revocation and renewal run in the library, and the engine's types are not exposed.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::abi::generated as abi;
use crate::bridge::pool::Spec;
use crate::docs::Doc;
use crate::error::{Context, Error};
use crate::id::{PublicKey, SecretKey};

mod live;
mod operations;
mod promotion;

pub use promotion::{
    Decision, DeferralReason, IncompletePolicy, PassAbort, PendingEntry, PolicyState,
    PromoteRegistrations, PromotionCounts, PromotionDestination, PromotionReport, RefusalReason,
    SubjectDecision,
};

pub use live::{
    ClockSynchronization, DenialReason, Enrollment, EnrollmentReadiness, EnrollmentRevoked,
    EvidenceSource, PolicySynchronization, Revocations,
};

pub use operations::{
    verify_credential_offline, AdmissionEvidence, CredentialReplacement, DelegationRefusal,
    DelegationRefusalCode, DelegationReplacement, EnrollmentOutcome, EnrollmentSide,
    EnrollmentStatus, LocalPrincipalAdmission, OfflineVerification, OfflineVerified,
    OfflineVerifyError, OwnCredential, RenewalOutcome, ReplaceDelegationError, RootState, Standing,
    UnreachedPeer,
};

pub use crate::invites::{
    CreatedInvite, Invite, InviteRecord, InviteRedemption, InviteRedemptionRecord,
    InviteRedemptions, RecvError, ReplicaAttachment, TryRecvError,
};

/// The ALPN of the enrollment handshake (`aster.enrollment/1`).
pub const ENROLLMENT_ALPN: &[u8] = b"aster.enrollment/1";

/// Why a peer is not admitted, as an enrollment attempt reports it. An admission failure of
/// `AsterClient::connect` is an [`Error::Transport`] whose source
/// downcasts to this. Only [`Denied`](AdmissionError::Denied) revokes.
///
/// The library reports the decision as a kind and a diagnostic, not as a typed denial reason or
/// a clock offset, so the payloads are the library's text.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AdmissionError {
    /// No admission session exists, or enrollment found no registration or credential: the peer
    /// must enroll with valid admission evidence.
    NotAdmitted,
    /// Root policy, signed validity or the consumer policy denies the peer (or this node
    /// refused the server).
    Denied {
        /// The library's account of the denial.
        message: String,
        /// Why, where the library says (C ABI 9.37; `None` from an older library, and from the
        /// blocking checks, which report a status only). When this node refused the server it is
        /// the full reason (`node_revoked` for a server whose registration the root revoked);
        /// when the server refused this node it is `refused_by_peer`, since a server tells a peer
        /// only the kind of its decision.
        reason: Option<DenialReason>,
    },
    /// A clock is outside the activation leeway. Not definite: synchronize clocks and retry.
    ClockSkew(String),
    /// Policy could not be evaluated now, so no admission decision was made. Retry later.
    ///
    /// It is also what `check_peer` and `check_local_principal` report when the library cannot
    /// serve the call at all (enrollment not installed, a closed runtime, an internal or ABI
    /// failure): there is no decision about the peer then, and retrying may not help.
    Unavailable(String),
}

impl AdmissionError {
    /// The decision a library status and `aster_enrollment_error_t` flag name, or `None` for a
    /// failure that is not an admission decision (an unreachable server, a protocol failure).
    ///
    /// `related` is the event's `related`: a denial's `aster_denial_reason_t`.
    pub(crate) fn from_flags(flags: u32, related: u64, message: &str) -> Option<Self> {
        use aster_sys as sys;
        match flags {
            f if f == sys::ASTER_ENROLLMENT_ERROR_NOT_ADMITTED => Some(Self::NotAdmitted),
            f if f == sys::ASTER_ENROLLMENT_ERROR_DENIED => Some(Self::Denied {
                message: message.into(),
                reason: DenialReason::from_abi(related),
            }),
            f if f == sys::ASTER_ENROLLMENT_ERROR_CLOCK_SKEW => {
                Some(Self::ClockSkew(message.into()))
            }
            f if f == sys::ASTER_ENROLLMENT_ERROR_UNAVAILABLE => {
                Some(Self::Unavailable(message.into()))
            }
            _ => None,
        }
    }
}

impl fmt::Display for AdmissionError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NotAdmitted => f.write_str(
                "peer not admitted; enrollment handshake with a valid registration or credential required",
            ),
            Self::Denied { message, .. } => write!(f, "peer denied: {message}"),
            Self::ClockSkew(why) => write!(f, "peer clock outside the activation leeway: {why}"),
            Self::Unavailable(why) => write!(f, "admission policy unavailable: {why}"),
        }
    }
}

impl std::error::Error for AdmissionError {}

// ------------------------------------------------------------------- issuing half --
//
// The pure authority records ax carries as JSON and the offline credential issue and verify
// functions. Their shapes are the native facade's (`aster::enrollment`); the signing and the
// checks run in the library (`aster_enrollment_credential_issue`,
// `aster_enrollment_credential_verify_offline`).

/// One JWT audience or the standard array representation.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(untagged)]
pub enum Audience {
    One(String),
    Many(Vec<String>),
}

/// Explicit type tags preserve the primitive vocabulary without coercion. Integers are signed
/// 64-bit; floats must be finite IEEE-754 doubles.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(
    tag = "type",
    content = "value",
    rename_all = "snake_case",
    deny_unknown_fields
)]
pub enum TypedAttribute {
    Bool(bool),
    Int(i64),
    Float(f64),
    String(String),
}

/// A complete set is `Some`, including `Some(empty)`; absent data is unknown.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct AdmissionClaims {
    pub scopes: Option<BTreeSet<String>>,
    pub tags: Option<BTreeSet<String>>,
    pub attributes: Option<BTreeMap<String, TypedAttribute>>,
}

impl AdmissionClaims {
    /// Parse an attribute file before authorized issuance: a JSON object of typed values
    /// (`{"aster.role": {"type": "string", "value": "admin"}}`). The library parses it, with the
    /// native rules: the input is bounded to one chain link, must be an object of strictly typed
    /// values, and may not contain duplicate keys at any depth. Issuance separately checks the
    /// size of the complete link, so a parsed map can still exceed that limit.
    ///
    /// A refused input is [`EnrollmentError::Invalid`], as is input that is not UTF-8.
    pub fn parse_attributes_json(
        bytes: &[u8],
    ) -> std::result::Result<BTreeMap<String, TypedAttribute>, EnrollmentError> {
        let text = std::str::from_utf8(bytes)
            .map_err(|_| EnrollmentError::Invalid("attributes JSON is not UTF-8".into()))?;
        let request = serde_json::to_vec(&serde_json::json!({
            "kind": "attributes_json",
            "record": { "json": text },
        }))
        .map_err(|e| EnrollmentError::Other(Error::Transport(e.into())))?;
        let reply = abi::root_record(&request).map_err(issue_failure)?;
        #[derive(Deserialize)]
        struct Reply {
            attributes: BTreeMap<String, TypedAttribute>,
        }
        serde_json::from_slice::<Reply>(&reply)
            .map(|r| r.attributes)
            .map_err(|_| unreadable("to attributes_json is not an attribute map"))
    }
}

/// What an enrolled node expects from its credential.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Registration {
    /// The credential is the node's whole authority for one job; it is never promoted.
    #[default]
    Ephemeral,
    /// The credential admits the node until the root promotes it to a registration record.
    Persistent,
}

/// What a credential is issued for.
#[derive(Debug, Clone, PartialEq)]
pub struct EnrollmentIssueRequest {
    pub subject: [u8; 32],
    pub audience: Audience,
    pub not_before: Option<u64>,
    pub expires_at: u64,
    pub claims: AdmissionClaims,
    pub registration: Registration,
}

impl EnrollmentIssueRequest {
    /// An ephemeral credential with no claims, valid until `expires_at`.
    pub fn new(subject: [u8; 32], audience: impl Into<String>, expires_at: u64) -> Self {
        Self {
            subject,
            audience: Audience::One(audience.into()),
            not_before: None,
            expires_at,
            claims: AdmissionClaims::default(),
            registration: Registration::Ephemeral,
        }
    }
}

/// The public signed chain and its leaf identifier, containing no secret.
#[derive(Debug, Clone)]
pub struct IssuedEnrollmentCredential {
    chain: String,
    credential_id: String,
}

impl IssuedEnrollmentCredential {
    /// The chain's text form, as presented in the enrollment handshake.
    pub fn chain(&self) -> &str {
        &self.chain
    }
    /// The leaf link's `jti`.
    pub fn credential_id(&self) -> &str {
        &self.credential_id
    }
    pub fn into_chain(self) -> String {
        self.chain
    }
}

/// Why an enrollment operation did not complete.
///
/// [`Invalid`](Self::Invalid) is the library's `INVALID_ARGUMENT` and nothing else: the request
/// was refused (a bad request, an unusable key, a credential beyond its issuer's grant).
/// [`Other`](Self::Other) is every other failure (an unusable library, an internal failure, an
/// unreadable reply) as the SDK's translated error, which says nothing about the request.
#[derive(Debug)]
#[non_exhaustive]
pub enum EnrollmentError {
    /// The library refused the request, with its diagnostic.
    Invalid(String),
    /// Any other failure; [`Error::abi_failure`] still reports the raw status.
    Other(Error),
}

impl fmt::Display for EnrollmentError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Invalid(why) => write!(f, "invalid argument: {why}"),
            Self::Other(error) => write!(f, "{error}"),
        }
    }
}

impl std::error::Error for EnrollmentError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Other(error) => Some(error),
            Self::Invalid(_) => None,
        }
    }
}

/// The library's failure of an issue call, by its status.
fn issue_failure(error: crate::abi::core::Error) -> EnrollmentError {
    match error.status {
        crate::abi::core::Status::InvalidArgument => EnrollmentError::Invalid(error.message),
        _ => EnrollmentError::Other(error.into()),
    }
}

fn unreadable(what: impl fmt::Display) -> EnrollmentError {
    EnrollmentError::Other(Error::Transport(anyhow::anyhow!(
        "the library's reply {what}"
    )))
}

/// Issue a one-link credential as the root.
pub fn issue_credential(
    root: &SecretKey,
    request: &EnrollmentIssueRequest,
    issued_at: u64,
) -> std::result::Result<IssuedEnrollmentCredential, EnrollmentError> {
    issue(root, None, request, issued_at)
}

/// Issue a credential as a delegated issuer: `issuer` signs the leaf link, and `delegation` is
/// the issuer's own delegation chain (the root's grant to `issuer`, as
/// [`issue_delegation`](crate::delegation::issue_delegation) returns it or a configured
/// `[enrollment.issuer] delegation_file` holds it), which the issued chain carries as its parent
/// links. This is the issuing half of `ax enroll`: the chain verifies against the root alone, and
/// only within what the delegation grants (audience, scopes, tags, attribute keys, lifetime,
/// `may_register`).
///
/// The library checks the request against the delegation at issue time: a chain the issuer's
/// grant does not allow, a delegation that is not for `issuer`, or an unparsable one is an
/// [`EnrollmentError`], and nothing is issued. Like [`issue_credential`] it is offline: it
/// consults no live revocation state, so a revoked issuer's chain is refused by admission, not
/// here. Native source: `aster::enrollment::issue_delegated_credential`, which the library's
/// `aster_enrollment_credential_issue` runs with a `parent` (`JwtEnrollmentIssuer::issue_delegated`).
pub fn issue_delegated_credential(
    issuer: &SecretKey,
    delegation: &str,
    request: &EnrollmentIssueRequest,
    issued_at: u64,
) -> std::result::Result<IssuedEnrollmentCredential, EnrollmentError> {
    issue(issuer, Some(delegation), request, issued_at)
}

fn issue(
    signer: &SecretKey,
    parent: Option<&str>,
    request: &EnrollmentIssueRequest,
    issued_at: u64,
) -> std::result::Result<IssuedEnrollmentCredential, EnrollmentError> {
    let body = serde_json::json!({
        "signer": hex::encode(signer.to_bytes()),
        "parent": parent,
        "subject": hex::encode(request.subject),
        "audience": request.audience,
        "issued_at": issued_at,
        "not_before": request.not_before,
        "expires_at": request.expires_at,
        "claims": request.claims,
        "registration": request.registration,
    });
    let out = abi::enrollment_credential_issue(
        &serde_json::to_vec(&body)
            .map_err(|e| EnrollmentError::Other(Error::Transport(e.into())))?,
    )
    .map_err(issue_failure)?;
    read_issued(&out)
}

fn read_issued(out: &[u8]) -> std::result::Result<IssuedEnrollmentCredential, EnrollmentError> {
    let issued: serde_json::Value =
        serde_json::from_slice(out).map_err(|e| unreadable(format!("is unreadable: {e}")))?;
    let text = |key: &str| {
        issued[key]
            .as_str()
            .map(str::to_owned)
            .ok_or_else(|| unreadable(format!("has no {key}")))
    };
    Ok(IssuedEnrollmentCredential {
        chain: text("chain")?,
        credential_id: text("credential_id")?,
    })
}

#[cfg(test)]
mod issue_tests {
    use super::*;
    use crate::abi::core::{Error as AbiError, Status};

    fn failure(status: Status, raw: i32) -> AbiError {
        AbiError {
            raw,
            status,
            message: "why".into(),
            required_len: None,
        }
    }

    #[test]
    fn an_issue_failure_is_invalid_only_for_invalid_argument() {
        assert!(matches!(
            issue_failure(failure(Status::InvalidArgument, 1)),
            EnrollmentError::Invalid(m) if m == "why"
        ));
        for (status, raw, name) in [
            (Status::AbiMismatch, 12, "ASTER_STATUS_ABI_MISMATCH"),
            (Status::Internal, 7, "ASTER_STATUS_INTERNAL"),
            (
                Status::PermissionDenied,
                15,
                "ASTER_STATUS_PERMISSION_DENIED",
            ),
        ] {
            match issue_failure(failure(status, raw)) {
                EnrollmentError::Other(error) => {
                    assert_eq!(error.abi_failure().map(|f| f.status), Some(name));
                }
                other => panic!("{status:?} became {other:?}"),
            }
        }
    }

    #[test]
    fn an_unreadable_issue_reply_is_other() {
        assert!(read_issued(br#"{"chain":"c","credential_id":"i"}"#).is_ok());
        for body in [
            &b"nope"[..],
            br#"{"chain":"c"}"#,
            br#"{"credential_id":"i"}"#,
        ] {
            assert!(matches!(read_issued(body), Err(EnrollmentError::Other(_))));
        }
    }
}

/// What to mint an edge token for (`aster_enrollment_mint_user_token`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct MintUserToken {
    /// The user's stable subject.
    pub sub: String,
    /// The roles the token carries; each must be within the issuer delegation.
    pub roles: Vec<String>,
    /// How the user signed in; at least one entry.
    pub amr: Vec<String>,
    /// The token's lifetime, 1 to 300 seconds.
    pub ttl_secs: u64,
}

/// The delegated issuer a server enrollment is configured with.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
pub struct IssuerInfo {
    /// The issuer's public key (hex).
    pub public_key: String,
    pub delegation_expires_at: u64,
}

impl crate::node::Node {
    /// Mint an edge token for a user: signed with this node's key, bounded by the issuer
    /// delegation (`aster.identity.issuable_roles`) in the credential the enrollment holds
    /// now. Attach it to calls as the `aster-on-behalf-of` metadata entry; the node needs
    /// `aster.gateway`. A role outside the delegation or a bad lifetime is `InvalidArgument`; a
    /// node without enrollment is too.
    pub fn mint_user_token(&self, request: &MintUserToken) -> Result<String, Error> {
        let enrollment = self.require_enrollment("mint_user_token")?;
        let body = serde_json::to_vec(request).map_err(|e| Error::Transport(e.into()))?;
        let token = enrollment.mint_user_token(&body)?;
        String::from_utf8(token).map_err(|e| Error::Transport(e.into()))
    }

    /// The delegated issuer of this node's server enrollment
    /// (`[enrollment.issuer] delegation_file`), or `None` when none is configured.
    pub fn issuer_info(&self) -> Result<Option<IssuerInfo>, Error> {
        let enrollment = self.require_enrollment("issuer_info")?;
        match enrollment.issuer_info() {
            Ok(json) => serde_json::from_slice(&json)
                .map(Some)
                .map_err(|e| Error::Transport(e.into())),
            Err(e) if e.status == crate::abi::core::Status::NotFound => Ok(None),
            Err(e) => Err(e.into()),
        }
    }

    fn require_enrollment(&self, what: &str) -> Result<&abi::Enrollment, Error> {
        self.inner.enrollment.as_ref().ok_or_else(|| {
            Error::InvalidArgument(format!(
                "{what} needs a node with enrollment ([trust] / [enrollment])"
            ))
        })
    }
}

/// What a policy inspection does (`aster_enrollment_policy_inspect`, request `kind`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PolicyInspectKind {
    /// The accepted records of the fleet and membership documents, and the selection for
    /// [`PolicyInspect::evaluate_subject`].
    Snapshot,
    /// As a snapshot, plus a review of the observations document: `accepted` (the newest
    /// in-scope observation per subject that passed judgement, with its `credential_id`),
    /// `deferred` (subjects with an in-scope observation whose content has not synced; a
    /// delay any writer can cause, never an acceptance) and `ignored`. With a `promote`
    /// proposal, scope is its `auto_issuers` and `subjects`. `uncertain` covers only the
    /// membership documents supplied.
    Review,
}

/// A request to inspect or review policy documents against the owning enrollment's **live**
/// policy stores, sticky denials included. The library holds the policy engine: this builds the
/// request, and the result is its JSON. Trust pins and denial state come
/// only from the node's enrollment, never from the caller.
///
/// The request holds the documents themselves, owned: they, and through them their node and
/// runtime, stay alive until [`Node::inspect_policy`](crate::Node::inspect_policy) completes, whatever the caller does with
/// its own handles meanwhile. No raw handle crosses this API.
#[derive(Clone)]
pub struct PolicyInspect {
    kind: PolicyInspectKind,
    fleet: Doc,
    membership: Vec<Doc>,
    observations: Option<Doc>,
    evaluate_subject: Option<PublicKey>,
    now: Option<u64>,
    promote: Option<Value>,
}

impl PolicyInspect {
    /// A request over the fleet policy document (the one [`Node::policy_document`](crate::Node::policy_document) returns, or
    /// the enrollment's fleet namespace opened by id).
    pub fn new(kind: PolicyInspectKind, fleet: Doc) -> Self {
        Self {
            kind,
            fleet,
            membership: Vec::new(),
            observations: None,
            evaluate_subject: None,
            now: None,
            promote: None,
        }
    }

    /// Membership documents to refresh and report (those bound by the fleet).
    pub fn membership(mut self, documents: impl IntoIterator<Item = Doc>) -> Self {
        self.membership = documents.into_iter().collect();
        self
    }

    /// The observations document a [`Review`](PolicyInspectKind::Review) reads.
    pub fn observations(mut self, document: Doc) -> Self {
        self.observations = Some(document);
        self
    }

    /// Report the selection for this subject.
    pub fn evaluate_subject(mut self, subject: PublicKey) -> Self {
        self.evaluate_subject = Some(subject);
        self
    }

    /// The time to evaluate at (UTC seconds); the library's clock when unset.
    pub fn now(mut self, seconds: u64) -> Self {
        self.now = Some(seconds);
        self
    }

    /// A promotion proposal, as the library's `promote` JSON object reads it. It is a
    /// proposal only: the caller authorizes and publishes any resulting record as the root.
    pub fn promote(mut self, proposal: Value) -> Self {
        self.promote = Some(proposal);
        self
    }

    /// Every document of the request lives in the node's runtime: the library resolves the
    /// handles in its own registry.
    fn check_runtime(&self, runtime: u64) -> Result<(), Error> {
        let documents = std::iter::once(&self.fleet)
            .chain(&self.membership)
            .chain(self.observations.as_ref());
        for document in documents {
            if document.runtime_id() != runtime {
                return Err(Error::InvalidArgument(
                    "a policy document belongs to another node's runtime".into(),
                ));
            }
        }
        Ok(())
    }

    fn to_json(&self) -> Value {
        let kind = match self.kind {
            PolicyInspectKind::Snapshot => "snapshot",
            PolicyInspectKind::Review => "review",
        };
        let mut request = serde_json::json!({
            "kind": kind,
            "fleet": self.fleet.raw_handle(),
            "membership": self.membership.iter().map(Doc::raw_handle).collect::<Vec<_>>(),
        });
        let map = request.as_object_mut().expect("an object");
        if let Some(observations) = &self.observations {
            map.insert("observations".into(), observations.raw_handle().into());
        }
        if let Some(subject) = &self.evaluate_subject {
            map.insert("evaluate_subject".into(), subject.to_hex().into());
        }
        if let Some(now) = self.now {
            map.insert("now".into(), now.into());
        }
        if let Some(promote) = &self.promote {
            map.insert("promote".into(), promote.clone());
        }
        request
    }
}

impl crate::node::Node {
    /// The enrollment's current fleet policy document (`aster_enrollment_policy_document`), or
    /// `None` when the node has no enrollment or the library holds no policy document yet.
    pub async fn policy_document(&self) -> Result<Option<Doc>, Error> {
        let Some(enrollment) = &self.inner.enrollment else {
            return Ok(None);
        };
        crate::docs::issue_doc(
            self,
            |user_data| enrollment.policy_document(user_data),
            aster_sys::ASTER_EVENT_DOC_OPENED,
        )
        .await
    }

    /// Inspect or review policy documents against this node's live enrollment
    /// (`aster_enrollment_policy_inspect`). The call blocks in the library, so it runs on the
    /// SDK's pool; the request's documents and this node are held until it returns, even if
    /// this future is dropped (the library call itself cannot be cancelled). A node without
    /// enrollment is `InvalidArgument`, as is a document of another runtime.
    pub async fn inspect_policy(&self, request: PolicyInspect) -> Result<Value, Error> {
        if self.inner.enrollment.is_none() {
            return Err(Error::InvalidArgument(
                "inspect_policy needs a node with enrollment ([trust] / [enrollment])".into(),
            ));
        }
        request.check_runtime(self.inner.rt.id())?;
        let body =
            serde_json::to_vec(&request.to_json()).map_err(|e| Error::Transport(e.into()))?;
        let node = self.clone();
        let out = self
            .inner
            .rt
            .blocking(Spec::call(0), Context::Other, move || {
                // `request` moved here: its documents outlive the library call.
                let _documents = &request;
                node.inner
                    .enrollment
                    .as_ref()
                    .expect("checked before the call")
                    .policy_inspect(&body)
            })
            .await?;
        serde_json::from_slice(&out).map_err(|e| Error::Transport(e.into()))
    }
}

/// A sealed identity-publisher namespace grant: the document key and the record bytes (hex).
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
pub struct PublisherGrantRecord {
    pub key: String,
    pub record_hex: String,
}

/// Seal an identity-publisher namespace grant as the root (`aster_publisher_grant_issue`). The
/// secret is copied into a zeroizing buffer in the library.
pub fn publisher_grant_issue(
    root: &SecretKey,
    root_public: [u8; 32],
    publisher: [u8; 32],
) -> Result<PublisherGrantRecord, Error> {
    let request = serde_json::json!({
        "root": hex::encode(root_public),
        "publisher": hex::encode(publisher),
    });
    let out = abi::publisher_grant_issue(
        &root.to_bytes(),
        &serde_json::to_vec(&request).map_err(|e| Error::Transport(e.into()))?,
    )?;
    serde_json::from_slice(&out).map_err(|e| Error::Transport(e.into()))
}

/// A signed enrollment observation: the document key and the token. It grants no admission or
/// promotion authority.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
pub struct ObservationRecord {
    pub key: String,
    pub token: String,
}

/// Sign an enrollment observation with a separate observer seed (`aster_observation_issue`).
/// `request` is `{subject, chain, kind, first_seen, last_seen, issued_at}`.
pub fn observation_issue(
    observer: &SecretKey,
    request: &serde_json::Value,
) -> Result<ObservationRecord, Error> {
    let out = abi::observation_issue(
        &observer.to_bytes(),
        &serde_json::to_vec(request).map_err(|e| Error::Transport(e.into()))?,
    )?;
    serde_json::from_slice(&out).map_err(|e| Error::Transport(e.into()))
}
