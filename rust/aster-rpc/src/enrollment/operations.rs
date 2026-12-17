//! Enrollment operations over an enrolled node, typed over the library's existing entry points:
//!
//! * offline verification of a credential chain ([`verify_credential_offline`]), which never
//!   yields live authority;
//! * the admitted peer's evidence ([`Node::peer_claims`]) and the local principal's admission
//!   ([`Node::check_local_principal`]);
//! * this node's own credential and status ([`Node::credential`], [`Node::enrollment_status`]),
//!   and the hot swap of the credential ([`Node::replace_credential`]);
//! * a running issuer's delegation, replaced without a restart ([`Node::replace_issuer_delegation`]);
//! * enrolling with a given address ([`Node::enroll`]).
//!
//! Each is on [`Node`] (reached from [`AsterServer::node`](crate::rpc::AsterServer::node) and
//! [`AsterClient::node`](crate::rpc::AsterClient::node)) and forwarded by
//! [`Enrollment`](super::Enrollment). A node without enrollment (`[trust]` / `[enrollment]` configured)
//! refuses each with the error its entry documents.
//!
//! Every shape is the library's JSON read as typed fields: an unreadable reply is
//! [`Error::Transport`], never a default.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

use serde::Deserialize;
use serde_json::Value;

use super::{
    AdmissionError, DenialReason, EnrollmentReadiness, EvidenceSource, Registration, TypedAttribute,
};
use crate::abi::core::{Error as AbiError, Status};
use crate::abi::generated as abi;
use crate::bridge::pool::Spec;
use crate::error::{Context, Error, Result};
use crate::id::NodeAddr;
use crate::node::Node;
use aster_sys as sys;

fn transport(what: impl fmt::Display) -> Error {
    Error::Transport(anyhow::anyhow!("{what}"))
}

fn hex32(value: &str, what: &str) -> Result<[u8; 32]> {
    hex::decode(value)
        .ok()
        .and_then(|bytes| <[u8; 32]>::try_from(bytes).ok())
        .ok_or_else(|| transport(format!("the library's {what} is not 64 hex characters")))
}

fn optional_hex32(value: Option<&str>, what: &str) -> Result<Option<[u8; 32]>> {
    value.map(|v| hex32(v, what)).transpose()
}

// ----------------------------------------------------------------- the evidence --

/// The verified evidence an admission, a credential or an offline verification rests on
/// (the library's evidence object, `aster_enrollment_peer_claims`).
///
/// An unknown `scopes`, `tags` or `attributes` is `None`, not empty: a complete set that happens
/// to be empty is `Some(empty)`.
#[derive(Clone, Debug, PartialEq)]
pub struct AdmissionEvidence {
    /// The node the evidence is about.
    pub subject: [u8; 32],
    /// The root the evidence verifies against.
    pub root: [u8; 32],
    /// The key that signed the leaf: a delegated issuer, or the root itself (and for a
    /// registration, the root).
    pub issuer: [u8; 32],
    /// The signing keys from the leaf signer up to and including the root. Empty for a
    /// registration.
    pub issuers: Vec<[u8; 32]>,
    /// Whether the evidence is a presented chain or the root's registration.
    pub source: EvidenceSource,
    /// The chain's digest, for [`EvidenceSource::Chain`].
    pub chain_digest: Option<[u8; 32]>,
    /// The registration document's id, for [`EvidenceSource::Registration`].
    pub document_id: Option<[u8; 32]>,
    /// The registration's revision, for [`EvidenceSource::Registration`].
    pub revision: Option<u64>,
    /// The credential's leaf `jti`, where the evidence has one.
    pub credential_id: Option<String>,
    /// The audience values the evidence is for.
    pub audience: Vec<String>,
    /// The scopes it grants, `None` when unknown.
    pub scopes: Option<BTreeSet<String>>,
    /// The tags it grants, `None` when unknown.
    pub tags: Option<BTreeSet<String>>,
    /// The typed attributes it grants, `None` when unknown.
    pub attributes: Option<BTreeMap<String, TypedAttribute>>,
    /// When it was issued (UTC seconds).
    pub issued_at: u64,
    /// The earliest time it is valid.
    pub not_before: Option<u64>,
    /// When it expires; `None` for no expiry.
    pub expires_at: Option<u64>,
    /// Whether the credential is ephemeral or persistent, where it says.
    pub registration: Option<Registration>,
}

#[derive(Deserialize)]
struct RawEvidence {
    subject: String,
    root: String,
    issuer: String,
    #[serde(default)]
    issuers: Vec<String>,
    source: String,
    chain_digest: Option<String>,
    document_id: Option<String>,
    revision: Option<u64>,
    credential_id: Option<String>,
    #[serde(default)]
    audience: Vec<String>,
    scopes: Option<BTreeSet<String>>,
    tags: Option<BTreeSet<String>>,
    attributes: Option<BTreeMap<String, TypedAttribute>>,
    issued_at: u64,
    not_before: Option<u64>,
    expires_at: Option<u64>,
    registration: Option<Registration>,
}

impl AdmissionEvidence {
    pub(crate) fn from_value(value: &Value) -> Result<Self> {
        let raw = RawEvidence::deserialize(value)
            .map_err(|e| transport(format!("the library's evidence is unreadable: {e}")))?;
        Ok(Self {
            subject: hex32(&raw.subject, "evidence subject")?,
            root: hex32(&raw.root, "evidence root")?,
            issuer: hex32(&raw.issuer, "evidence issuer")?,
            issuers: raw
                .issuers
                .iter()
                .map(|i| hex32(i, "evidence issuer"))
                .collect::<Result<_>>()?,
            source: match raw.source.as_str() {
                "chain" => EvidenceSource::Chain,
                "registration" => EvidenceSource::Registration,
                other => return Err(transport(format!("evidence has an unknown source {other}"))),
            },
            chain_digest: optional_hex32(raw.chain_digest.as_deref(), "evidence chain digest")?,
            document_id: optional_hex32(raw.document_id.as_deref(), "evidence document id")?,
            revision: raw.revision,
            credential_id: raw.credential_id,
            audience: raw.audience,
            scopes: raw.scopes,
            tags: raw.tags,
            attributes: raw.attributes,
            issued_at: raw.issued_at,
            not_before: raw.not_before,
            expires_at: raw.expires_at,
            registration: raw.registration,
        })
    }

    fn optional(value: &Value) -> Result<Option<Self>> {
        match value {
            Value::Null => Ok(None),
            value => Self::from_value(value).map(Some),
        }
    }
}

// ----------------------------------------------------------- offline verification --

/// What to verify offline: a chain for a subject against one pinned root and audience.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OfflineVerification<'a> {
    /// The one root the chain must verify against.
    pub root: [u8; 32],
    /// The audience the chain must be for.
    pub audience: &'a str,
    /// The chain, as [`IssuedEnrollmentCredential::chain`](super::IssuedEnrollmentCredential::chain)
    /// returns it.
    pub chain: &'a str,
    /// The node the chain must be issued to. For network use this must be the
    /// transport-authenticated peer, never a claimed one.
    pub subject: [u8; 32],
    /// The trusted current time (UTC seconds). Activation has a 60 second leeway; expiry none.
    pub now: u64,
}

/// A chain that verified **offline**: its signatures, audience, validity and issuer grants hold
/// against the pinned root.
///
/// It is not admission and carries no live authority. Nothing was checked against delegate
/// revocations, registrations or policy (the library reports `revocations_checked: false`, and
/// this type has no way to say otherwise), and no session exists for the subject. Do not
/// substitute it for [`Enrollment::check_peer`](super::Enrollment::check_peer) or for admission.
#[derive(Clone, Debug, PartialEq)]
pub struct OfflineVerified {
    evidence: AdmissionEvidence,
}

impl OfflineVerified {
    /// What the chain's signed content says.
    pub fn evidence(&self) -> &AdmissionEvidence {
        &self.evidence
    }

    /// The evidence, by value.
    pub fn into_evidence(self) -> AdmissionEvidence {
        self.evidence
    }
}

/// Why an offline verification did not verify. The decisions stay different: a caller fixes
/// the request after [`Invalid`](Self::Invalid), treats [`Rejected`](Self::Rejected) as a
/// refusal of the chain, and reads [`Other`](Self::Other) as "the library could not serve the
/// call", which says nothing about the request or the chain.
#[derive(Debug)]
#[non_exhaustive]
pub enum OfflineVerifyError {
    /// The request itself is unusable (a malformed key or audience, an unparsable chain
    /// envelope): the library's `INVALID_ARGUMENT` and nothing else. The chain was not judged.
    Invalid(String),
    /// The chain was judged and rejected (wrong subject, audience or root, expired, not yet
    /// active, a link outside its issuer's grant): the library's `PERMISSION_DENIED` and nothing
    /// else.
    Rejected(String),
    /// Any other failure: an unusable library (`ABI_MISMATCH`), an internal failure, a closed
    /// runtime, or a reply this crate cannot read. It is the SDK's translated error, so
    /// [`Error::abi_failure`] still reports the raw status.
    Other(Error),
}

impl fmt::Display for OfflineVerifyError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Invalid(why) => write!(f, "the verification request is invalid: {why}"),
            Self::Rejected(why) => write!(f, "the chain was rejected: {why}"),
            Self::Other(error) => write!(f, "the verification could not be served: {error}"),
        }
    }
}

impl std::error::Error for OfflineVerifyError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Other(error) => Some(error),
            _ => None,
        }
    }
}

/// The library's failure of the verify call, by its status: `PERMISSION_DENIED` is a rejection,
/// `INVALID_ARGUMENT` an invalid request, and everything else the SDK's translated error.
fn verify_failure(error: AbiError) -> OfflineVerifyError {
    match error.status {
        Status::PermissionDenied => OfflineVerifyError::Rejected(error.message),
        Status::InvalidArgument => OfflineVerifyError::Invalid(error.message),
        _ => OfflineVerifyError::Other(error.into()),
    }
}

/// The library's verify reply as an [`OfflineVerified`]. A reply that is not exactly an offline
/// verification is [`OfflineVerifyError::Other`].
fn read_verified(out: &[u8]) -> std::result::Result<OfflineVerified, OfflineVerifyError> {
    let unreadable =
        |what: String| OfflineVerifyError::Other(transport(format!("the library's reply {what}")));
    let reply: Value = serde_json::from_slice(out).map_err(|e| unreadable(e.to_string()))?;
    // The reply says what it did not check; a library that claimed more would be a different
    // contract, and this type promises offline authority only.
    if reply["verified"] != Value::Bool(true) || reply["revocations_checked"] != Value::Bool(false)
    {
        return Err(unreadable("is not an offline verification".into()));
    }
    let evidence =
        AdmissionEvidence::from_value(&reply["evidence"]).map_err(|e| unreadable(e.to_string()))?;
    Ok(OfflineVerified { evidence })
}

/// Verify an enrollment credential **offline** against one pinned root and audience
/// (`aster_enrollment_credential_verify_offline`; native
/// `JwtEnrollmentVerifier::verify`). It needs no node and starts nothing.
///
/// A success is [`OfflineVerified`]: signed chain authority only, with no live revocation,
/// registration or policy check and no admission session. A chain the library judged and rejected
/// (`PERMISSION_DENIED`) is [`OfflineVerifyError::Rejected`]; a request it could not use
/// (`INVALID_ARGUMENT`) is [`OfflineVerifyError::Invalid`]; every other failure, including an
/// unusable library and an unreadable reply, is [`OfflineVerifyError::Other`].
pub fn verify_credential_offline(
    request: &OfflineVerification<'_>,
) -> std::result::Result<OfflineVerified, OfflineVerifyError> {
    let body = serde_json::json!({
        "root": hex::encode(request.root),
        "audience": request.audience,
        "chain": request.chain,
        "subject": hex::encode(request.subject),
        "now": request.now,
    });
    let body = serde_json::to_vec(&body)
        .map_err(|e| OfflineVerifyError::Other(Error::Transport(e.into())))?;
    let out = abi::enrollment_credential_verify_offline(&body).map_err(verify_failure)?;
    read_verified(&out)
}

// ------------------------------------------------------------------ peer evidence --

/// A local principal's admission (see [`Node::check_local_principal`]).
#[derive(Clone, Debug, PartialEq)]
pub struct LocalPrincipalAdmission {
    /// `true` when the principal is this node's own identity and no peer session exists: the
    /// evidence is this node's own credential. `false` when the principal holds an admission
    /// session (it was admitted as a peer).
    pub local_credential: bool,
    /// The evidence the admission rests on.
    pub evidence: AdmissionEvidence,
}

// --------------------------------------------------------------------- the status --

/// Which side of enrollment a node runs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EnrollmentSide {
    /// A server: it admits peers.
    Server,
    /// A client: it enrolls with servers.
    Client,
}

/// A node's own registration standing as the root's records give it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Standing {
    /// An active registration.
    Registered,
    /// No registration.
    Unregistered,
    /// The root denied the node.
    Denied(DenialReason),
    /// The standing could not be read now.
    Unknown(String),
}

/// How the library's renewal of this node's credential last ended.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RenewalOutcome {
    /// The node was promoted to a registration.
    Registered,
    /// The credential expired without a renewal.
    Expired,
    /// The node holds no credential to renew.
    NoCredential,
    /// The issuer refused the renewal.
    Refused {
        /// The issuer's refusal code.
        code: String,
        /// The issuer's message.
        message: String,
        /// Whether trying again can succeed.
        retryable: bool,
    },
}

/// The root the node trusts now, with its next-root commitment and rotation count (set only
/// where root rotation is configured). Read-only: rotating a root is not part of this surface.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RootState {
    /// The root the node trusts now.
    pub root: [u8; 32],
    /// The commitment the next root must satisfy.
    pub next_commitment: [u8; 32],
    /// How many rotations have been applied.
    pub seq: u64,
}

/// A node's own credential and enrollment status (`aster_enrollment_status`).
#[derive(Clone, Debug, PartialEq)]
pub struct EnrollmentStatus {
    /// The side the node runs.
    pub side: EnrollmentSide,
    /// The root the node trusts now; it moves on after an accepted root rotation.
    pub trusted_root: [u8; 32],
    /// The fleet namespace pinned to [`trusted_root`](Self::trusted_root).
    pub fleet_namespace: [u8; 32],
    /// The fleet audience.
    pub audience: String,
    /// The evidence of the credential the node holds now; it follows renewals and
    /// [`Node::replace_credential`]. `None` without a credential.
    pub credential: Option<AdmissionEvidence>,
    /// What admission would rest on for this node's own identity, without creating a session.
    pub local_evidence: Option<AdmissionEvidence>,
    /// This node's registration standing.
    pub local_standing: Option<Standing>,
    /// The trusted root's rotation state, where rotation is configured.
    pub root_state: Option<RootState>,
    /// The root rotation statements applied, oldest first.
    pub root_rotations: Vec<String>,
    /// Whether a renewal owner was installed.
    pub renewing: bool,
    /// How renewal last ended; `None` while no outcome exists.
    pub renewal_outcome: Option<RenewalOutcome>,
    /// The delegated issuer's public key, when the node serves as an issuer.
    pub issuer: Option<[u8; 32]>,
    /// The currently held documents the node's binding policy selected, each binding as the
    /// library reports it (purpose, namespace and revision).
    pub bound_policy_documents: Vec<Value>,
}

impl EnrollmentStatus {
    fn from_json(body: &[u8]) -> Result<Self> {
        let v: Value = serde_json::from_slice(body).map_err(|e| Error::Transport(e.into()))?;
        let text = |key: &str| {
            v[key]
                .as_str()
                .ok_or_else(|| transport(format!("the library's status has no {key}")))
        };
        let side = match text("side")? {
            "server" => EnrollmentSide::Server,
            "client" => EnrollmentSide::Client,
            other => return Err(transport(format!("the library's status has side {other}"))),
        };
        let local_standing = match &v["local_standing"] {
            Value::Null => None,
            standing => Some(match standing["state"].as_str() {
                Some("registered") => Standing::Registered,
                Some("unregistered") => Standing::Unregistered,
                Some("denied") => Standing::Denied(DenialReason::from_value(&standing["reason"])?),
                Some("unknown") => {
                    Standing::Unknown(standing["error"].as_str().unwrap_or_default().to_owned())
                }
                other => return Err(transport(format!("a standing is {other:?}"))),
            }),
        };
        let root_state = match &v["root_state"] {
            Value::Null => None,
            root => Some(RootState {
                root: hex32(root["root"].as_str().unwrap_or_default(), "root state root")?,
                next_commitment: hex32(
                    root["next_commitment"].as_str().unwrap_or_default(),
                    "root state commitment",
                )?,
                seq: root["seq"]
                    .as_u64()
                    .ok_or_else(|| transport("the root state has no seq"))?,
            }),
        };
        let renewal_outcome = match &v["renewal_outcome"] {
            Value::Null => None,
            outcome => Some(match outcome["state"].as_str() {
                Some("registered") => RenewalOutcome::Registered,
                Some("expired") => RenewalOutcome::Expired,
                Some("no_credential") => RenewalOutcome::NoCredential,
                Some("refused") => {
                    let reason = &outcome["reason"];
                    RenewalOutcome::Refused {
                        code: reason["code"].as_str().unwrap_or_default().to_owned(),
                        message: reason["message"].as_str().unwrap_or_default().to_owned(),
                        retryable: reason["retryable"].as_bool().unwrap_or(false),
                    }
                }
                other => return Err(transport(format!("a renewal outcome is {other:?}"))),
            }),
        };
        Ok(Self {
            side,
            trusted_root: hex32(text("trusted_root")?, "trusted root")?,
            fleet_namespace: hex32(text("fleet_namespace")?, "fleet namespace")?,
            audience: text("audience")?.to_owned(),
            credential: AdmissionEvidence::optional(&v["credential"])?,
            local_evidence: AdmissionEvidence::optional(&v["local_evidence"])?,
            local_standing,
            root_state,
            root_rotations: v["root_rotations"]
                .as_array()
                .map(|all| {
                    all.iter()
                        .filter_map(|s| s.as_str().map(str::to_owned))
                        .collect()
                })
                .unwrap_or_default(),
            renewing: v["renewing"].as_bool().unwrap_or(false),
            renewal_outcome,
            issuer: optional_hex32(v["issuer"].as_str(), "issuer")?,
            bound_policy_documents: v["bound_policy_documents"]
                .as_array()
                .cloned()
                .unwrap_or_default(),
        })
    }
}

/// The credential a node holds: its chain and the evidence the library verified from it.
///
/// The chain is the node's authority to present to servers: treat it as sensitive. Its `Debug`
/// form does not print it.
#[derive(Clone, PartialEq)]
pub struct OwnCredential {
    chain: String,
    evidence: AdmissionEvidence,
}

impl OwnCredential {
    /// The chain's text form, as presented in the enrollment handshake.
    pub fn chain(&self) -> &str {
        &self.chain
    }

    /// What the library verified from the chain.
    pub fn evidence(&self) -> &AdmissionEvidence {
        &self.evidence
    }
}

impl fmt::Debug for OwnCredential {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("OwnCredential")
            .field("chain", &"<redacted>")
            .field("evidence", &self.evidence)
            .finish()
    }
}

// ----------------------------------------------------------- the credential swap --

/// A peer that could not be sent the replaced credential.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UnreachedPeer {
    /// The peer's node id.
    pub peer: [u8; 32],
    /// Why it could not be reached or refused the presentation.
    pub error: String,
}

/// The result of [`Node::replace_credential`]: the credential is installed; some peers might not
/// have been told.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CredentialReplacement {
    /// The peers holding a session with this node that did not take the new credential. Their
    /// sessions lapse with the old chain's expiry unless the peer enrolls again.
    pub unreached: Vec<UnreachedPeer>,
}

// ------------------------------------------------------------------- enrolling --

/// The result of [`Node::enroll`].
#[derive(Clone, Debug, PartialEq)]
pub struct EnrollmentOutcome {
    /// The peer's membership as of the handshake. `None` when a `[[foreign.servers]]` entry
    /// admitted this node as foreign, which has no readiness of its own.
    pub readiness: Option<EnrollmentReadiness>,
    /// Whether the library is renewing this node's credential. Always `false` for a server node.
    pub renewing: bool,
    /// Whether a configured invite was redeemed by this enrollment. Always `false` for a server
    /// node.
    pub redeemed: bool,
    /// Why the identity-publisher (`[identity.publisher]`) did not start, when it did not. The
    /// enrollment itself succeeded.
    pub publisher_error: Option<String>,
    /// The foreign admission's answer, as the library reports it, when one applied.
    pub foreign: Option<Value>,
}

impl EnrollmentOutcome {
    fn from_json(body: &[u8]) -> Result<Self> {
        let v: Value = serde_json::from_slice(body).map_err(|e| Error::Transport(e.into()))?;
        Ok(Self {
            readiness: match &v["readiness"] {
                Value::Null => None,
                readiness => Some(EnrollmentReadiness::from_value(readiness)?),
            },
            renewing: v["renewing"].as_bool().unwrap_or(false),
            redeemed: v["redeemed"].as_bool().unwrap_or(false),
            publisher_error: v["publisher_error"].as_str().map(str::to_owned),
            foreign: match &v["foreign"] {
                Value::Null => None,
                foreign => Some(foreign.clone()),
            },
        })
    }
}

// ------------------------------------------------------- replacing the issuer's delegation --

/// Why the library refused a delegation as the replacement of the running issuer's
/// (`aster_enrollment_issuer_replace_delegation`; native `DelegationRefusal`). Every code is a
/// different decision, and every refusal leaves the running delegation as it was.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DelegationRefusalCode {
    /// Not a delegation chain: too large, unparseable, an unknown header or wrong link kinds.
    Malformed,
    /// The chain names another key than this node's.
    ForeignSubject,
    /// The chain ends at a key this node does not trust as its root.
    ForeignRoot,
    /// A link does not carry this node's audience.
    ForeignAudience,
    /// A signature does not verify.
    BadSignature,
    /// The chain, or one of its links, has expired.
    Expired,
    /// The chain, or one of its links, is not valid yet.
    NotYetValid,
    /// A delegate above this node is revoked by the root.
    DelegateRevoked,
    /// The root has revoked this node as an issuer.
    IssuerRevoked,
    /// The root's policy cannot be read now, so revocation cannot be ruled out. Retryable.
    PolicyUnavailable,
    /// Another chain gate failed: lifetime, attenuation, bridge, unsupported restriction.
    Invalid,
    /// The chain is valid but grants something other than the running delegation does. A
    /// different grant is a redeploy, not a replacement.
    GrantChanged,
    /// The chain does not expire strictly later than the running one.
    NotLater,
    /// Another replacement is in progress on this issuer. Retryable.
    ReplacementBusy,
}

impl DelegationRefusalCode {
    fn from_code(code: &str) -> Option<Self> {
        Some(match code {
            "malformed" => Self::Malformed,
            "foreign_subject" => Self::ForeignSubject,
            "foreign_root" => Self::ForeignRoot,
            "foreign_audience" => Self::ForeignAudience,
            "bad_signature" => Self::BadSignature,
            "expired" => Self::Expired,
            "not_yet_valid" => Self::NotYetValid,
            "delegate_revoked" => Self::DelegateRevoked,
            "issuer_revoked" => Self::IssuerRevoked,
            "policy_unavailable" => Self::PolicyUnavailable,
            "invalid" => Self::Invalid,
            "grant_changed" => Self::GrantChanged,
            "not_later" => Self::NotLater,
            "replacement_busy" => Self::ReplacementBusy,
            _ => return None,
        })
    }
}

/// A refused replacement: the library's decision, its code, its text and whether a later attempt
/// can succeed without a change of policy.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DelegationRefusal {
    pub code: DelegationRefusalCode,
    pub message: String,
    pub retryable: bool,
}

impl fmt::Display for DelegationRefusal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "delegation refused ({:?}): {}", self.code, self.message)
    }
}

/// What a successful [`Node::replace_issuer_delegation`] did.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DelegationReplacement {
    /// The new delegation is live for issuance, invite redemption and renewal.
    Replaced {
        previous_expires_at: u64,
        expires_at: u64,
    },
    /// The chain is the running one: nothing changed and the commit hook was not called.
    Unchanged { expires_at: u64 },
}

/// Why [`Node::replace_issuer_delegation`] did not replace the delegation. Whichever it is, the
/// running delegation is the one that was running.
#[derive(Debug)]
pub enum ReplaceDelegationError<E> {
    /// The library refused the chain; nothing was committed.
    Refused(DelegationRefusal),
    /// The commit hook failed; the chain was verified but not activated.
    Commit(E),
    /// The library failed (no issuer, no enrollment, an unreadable reply), as opposed to refusing
    /// the chain.
    Library(Error),
}

impl<E: fmt::Display> fmt::Display for ReplaceDelegationError<E> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Refused(refusal) => write!(f, "{refusal}"),
            Self::Commit(error) => write!(f, "the delegation commit failed: {error}"),
            Self::Library(error) => write!(f, "{error}"),
        }
    }
}

impl<E: fmt::Debug + fmt::Display> std::error::Error for ReplaceDelegationError<E> {}

/// Abandons a verified replacement on drop, so a commit hook that fails, panics or is cancelled
/// frees the library's replacement lock. Disarmed once the replacement is activated.
struct AbandonOnDrop<'a> {
    node: &'a Node,
    armed: bool,
}

impl Drop for AbandonOnDrop<'_> {
    fn drop(&mut self) {
        if self.armed {
            let _ = self
                .node
                .replacement_step(&serde_json::json!({ "step": "abort" }));
        }
    }
}

fn expiry_of(answer: &Value, key: &str) -> Result<u64> {
    answer[key]
        .as_u64()
        .ok_or_else(|| transport(format!("the library's replacement answer has no {key}")))
}

// ------------------------------------------------------------------- the node --

/// The refusal of an enrollment operation on a node that has none.
fn no_enrollment(what: &str) -> Error {
    Error::InvalidArgument(format!(
        "{what} needs a node with enrollment ([trust] / [enrollment])"
    ))
}

/// The decision a failed admission call carries in its status, for the calls whose failure has no
/// event `flags` (the blocking ones). `UNAUTHENTICATED` is not admitted, `PERMISSION_DENIED` a
/// denial, `UNAVAILABLE` retryable.
///
/// The library tells `CLOCK_SKEW` from `UNAVAILABLE` in the `flags` of an event only; a blocking
/// call has the status and a message, so a clock outside the leeway is
/// [`AdmissionError::Unavailable`] here (the message names it). `Unavailable` is also where
/// every status that is not an admission decision lands (`ABI_MISMATCH`, `INTERNAL`, a closed
/// runtime): it means "no decision was made", never a refusal of the peer.
fn admission_of(error: &AbiError) -> AdmissionError {
    match error.status {
        Status::Unauthenticated => AdmissionError::NotAdmitted,
        Status::PermissionDenied => AdmissionError::Denied {
            message: error.message.clone(),
            reason: None,
        },
        _ => AdmissionError::Unavailable(error.message.clone()),
    }
}

impl Node {
    /// The verified evidence of an admitted peer: the credential chain or registration its
    /// current admission session rests on (root, issuers, claims, validity), for audit and
    /// diagnostics (`aster_enrollment_peer_claims`; native `Enrollment::peer_evidence`).
    ///
    /// `Ok(None)` means the peer has no session: it never enrolled, was revoked, or was evicted
    /// (the library's `NOT_FOUND`). The evidence reflects the last admission or check; call
    /// [`Enrollment::check_peer`](super::Enrollment::check_peer) first to re-evaluate. A server
    /// already maps this evidence to roles on every call, so do not copy it into peer attributes.
    /// A node without enrollment is `InvalidArgument`.
    pub fn peer_claims(&self, peer: &[u8; 32]) -> Result<Option<AdmissionEvidence>> {
        let enrollment = self
            .inner
            .enrollment
            .as_ref()
            .ok_or_else(|| no_enrollment("peer_claims"))?;
        match enrollment.peer_claims(hex::encode(peer).as_bytes()) {
            Ok(body) => {
                let value: Value =
                    serde_json::from_slice(&body).map_err(|e| Error::Transport(e.into()))?;
                AdmissionEvidence::from_value(&value).map(Some)
            }
            Err(e) if e.status == Status::NotFound => Ok(None),
            Err(e) => Err(e.into()),
        }
    }

    /// Admit a principal on this host that has no peer session
    /// (`aster_enrollment_check_local_principal`; native `check_peer` and
    /// `Enrollment::evidence_for` composed in the library).
    ///
    /// The principal is checked against current admission policy as a peer is. Only when it is
    /// **this node's own identity** and it has no session
    /// ([`AdmissionError::NotAdmitted`]) does the check fall back to this node's own credential,
    /// reported as [`LocalPrincipalAdmission::local_credential`]; a definite denial never falls
    /// back, and any other principal without a session is refused. The same refusals as
    /// [`Enrollment::check_peer`](super::Enrollment::check_peer), kept apart:
    ///
    /// * [`AdmissionError::NotAdmitted`]: no session, and no own-credential evidence;
    /// * [`AdmissionError::Denied`]: policy denies the principal;
    /// * [`AdmissionError::Unavailable`]: policy could not be evaluated now, or the node has no
    ///   enrollment, or the library failed. A clock outside the leeway is reported here too:
    ///   unlike the event of [`check_peer`](super::Enrollment::check_peer), this blocking entry
    ///   carries a status and a message and not the clock-skew flag.
    ///
    /// The call blocks in the library, so it runs on the SDK's pool, held until it returns even
    /// if this future is dropped.
    pub async fn check_local_principal(
        &self,
        caller: &[u8; 32],
    ) -> std::result::Result<LocalPrincipalAdmission, AdmissionError> {
        if self.inner.enrollment.is_none() {
            return Err(AdmissionError::Unavailable(
                "enrollment is not installed".into(),
            ));
        }
        let body = serde_json::to_vec(&serde_json::json!({ "caller": hex::encode(caller) }))
            .map_err(|e| AdmissionError::Unavailable(e.to_string()))?;
        let node = self.clone();
        // The closure returns the library's own failure as a value, so its status is read here
        // and not translated into an `Error` first.
        let outcome = self
            .inner
            .rt
            .blocking(Spec::call(0), Context::Other, move || {
                Ok(node
                    .inner
                    .enrollment
                    .as_ref()
                    .expect("checked before the call")
                    .check_local_principal(&body))
            })
            .await
            .map_err(|e| AdmissionError::Unavailable(e.to_string()))?;
        let reply = outcome.map_err(|e| admission_of(&e))?;
        let value: Value = serde_json::from_slice(&reply)
            .map_err(|e| AdmissionError::Unavailable(e.to_string()))?;
        let evidence = AdmissionEvidence::from_value(&value["evidence"])
            .map_err(|e| AdmissionError::Unavailable(e.to_string()))?;
        Ok(LocalPrincipalAdmission {
            local_credential: value["local_credential"].as_bool().unwrap_or(false),
            evidence,
        })
    }

    /// The credential this node holds now (`aster_enrollment_credential`; native
    /// `Enrollment::credential`), or `None` when it holds none. It follows renewals and
    /// [`replace_credential`](Self::replace_credential). A node without enrollment is
    /// `InvalidArgument`.
    pub fn credential(&self) -> Result<Option<OwnCredential>> {
        let enrollment = self
            .inner
            .enrollment
            .as_ref()
            .ok_or_else(|| no_enrollment("credential"))?;
        let body = enrollment.credential()?;
        let value: Value = serde_json::from_slice(&body).map_err(|e| Error::Transport(e.into()))?;
        if value.is_null() {
            return Ok(None);
        }
        let chain = value["chain"]
            .as_str()
            .ok_or_else(|| transport("the library's credential has no chain"))?
            .to_owned();
        Ok(Some(OwnCredential {
            chain,
            evidence: AdmissionEvidence::from_value(&value["evidence"])?,
        }))
    }

    /// This node's enrollment status, typed (`aster_enrollment_status`): the trusted root and
    /// fleet namespace, the credential and its evidence, the registration standing, and
    /// renewal. It reads current state and starts nothing. A node without enrollment is
    /// `InvalidArgument`.
    pub fn enrollment_status(&self) -> Result<EnrollmentStatus> {
        let enrollment = self
            .inner
            .enrollment
            .as_ref()
            .ok_or_else(|| no_enrollment("enrollment_status"))?;
        EnrollmentStatus::from_json(&enrollment.status()?)
    }

    /// Replace this node's credential without a restart, then present it again to every peer
    /// the node holds a session with (`aster_enrollment_replace_credential`; native
    /// `Enrollment::replace_credential`).
    ///
    /// **What happens, step by step.**
    ///
    /// 1. The chain is verified *for this node* the way admission would verify its own
    ///    credential: the trusted root and audience, signed validity and the root's delegate
    ///    revocations. A chain that does not verify (another subject, audience or root, expired,
    ///    a revoked issuer, unreadable) is an `Err`, and **nothing changes**: the old credential
    ///    stays installed.
    /// 2. The new credential is installed. From this point [`credential`](Self::credential) and
    ///    [`enrollment_status`](Self::enrollment_status) report it, even while step 3 is still
    ///    running.
    /// 3. For each peer that holds a session with this node, the node runs the reciprocal
    ///    enrollment handshake with it again (by node id: the library resolves its address),
    ///    so the peer's session rests on the new chain before the old one expires.
    ///
    /// **Connections and admission across the swap.** No connection is closed by the swap, and no
    /// session of this node's peers is ended by it. Calls in flight and open connections carry
    /// on; what changes is the evidence this node *presents* on the next handshake. A peer that
    /// is reached re-admits this node on the new chain (new roles and expiry take effect there).
    /// A peer that is not reached keeps its session, which rests on the old chain and **lapses
    /// when that chain expires** unless the peer enrolls this node again; those peers are
    /// [`CredentialReplacement::unreached`] with the library's reason each, and the call is
    /// still a success. A new chain that grants fewer roles takes effect at a peer only when the
    /// peer re-admits; until then the peer's session keeps the old evidence.
    ///
    /// **Cancel safety.** Installation (step 2) is not undone by dropping this future, nor is a
    /// presentation that already completed; the library keeps going and the result is lost.
    /// Check [`credential`](Self::credential) to learn whether the swap took effect. A caller
    /// that bounds the call with a timeout may find the credential installed and some peers
    /// not yet told.
    ///
    /// A node without enrollment is `InvalidArgument`.
    pub async fn replace_credential(&self, chain: &str) -> Result<CredentialReplacement> {
        let enrollment = self
            .inner
            .enrollment
            .as_ref()
            .ok_or_else(|| no_enrollment("replace_credential"))?;
        let done = self
            .inner
            .rt
            .operation(
                |_runtime, user_data| enrollment.replace_credential(chain.as_bytes(), user_data),
                sys::ASTER_EVENT_ENROLLMENT_RESULT,
                None,
                Context::Other,
            )
            .await?;
        let value: Value =
            serde_json::from_slice(&done.data).map_err(|e| Error::Transport(e.into()))?;
        if value["installed"] != Value::Bool(true) {
            return Err(transport(
                "the library did not report the credential installed",
            ));
        }
        let unreached = value["unreached"]
            .as_array()
            .map(|all| {
                all.iter()
                    .map(|entry| {
                        Ok(UnreachedPeer {
                            peer: hex32(entry["peer"].as_str().unwrap_or_default(), "peer")?,
                            error: entry["error"].as_str().unwrap_or_default().to_owned(),
                        })
                    })
                    .collect::<Result<Vec<_>>>()
            })
            .transpose()?
            .unwrap_or_default();
        Ok(CredentialReplacement { unreached })
    }

    /// One step of `aster_enrollment_issuer_replace_delegation`. A failure of the call is the
    /// library's own error; a refusal is an answer and comes back in the value.
    fn replacement_step(&self, request: &Value) -> Result<Value> {
        let enrollment = self
            .inner
            .enrollment
            .as_ref()
            .ok_or_else(|| no_enrollment("replace_issuer_delegation"))?;
        let body = serde_json::to_vec(request).map_err(|e| Error::Transport(e.into()))?;
        let reply = enrollment.issuer_replace_delegation(&body)?;
        serde_json::from_slice(&reply).map_err(|e| Error::Transport(e.into()))
    }

    /// Replace the delegation this node's running issuer signs under, without a restart
    /// (`aster_enrollment_issuer_replace_delegation`; native `Issuer::replace_delegation`). The
    /// root signs a new delegation of the **same grant** with a **strictly later expiry**; the
    /// library makes it the one issuance, invite redemption and renewal read.
    ///
    /// **Steps.** The library verifies the whole chain first, itself: signatures, the trusted
    /// root, this node's key, the audience, the root's current records (a revoked delegate above
    /// this node, this node revoked as an issuer, policy that cannot be read), the same grant and
    /// a later expiry. Only then `commit` is called with the verified chain text, so the caller
    /// can make it durable (for example write it beside the state directory). The new delegation
    /// is published only when `commit` returns `Ok`: a failing, panicking or cancelled `commit`
    /// leaves the old delegation active and frees the replacement lock. Verification, commit and
    /// activation hold one lock per issuer, so a second replacement meanwhile is refused
    /// [`ReplacementBusy`](DelegationRefusalCode::ReplacementBusy). An identical chain is
    /// [`DelegationReplacement::Unchanged`] and `commit` is not called. `commit` may run again
    /// for the same chain after a restart, so make it idempotent.
    ///
    /// **Errors, kept apart.** [`ReplaceDelegationError::Refused`] is the library's decision with
    /// its code (a different grant, an earlier or equal expiry, another subject, root or
    /// audience, a revoked delegate or issuer, a bad signature, an expired chain); narrowing and
    /// revocation are not replacements. [`Commit`](ReplaceDelegationError::Commit) is the hook's
    /// own failure. [`Library`](ReplaceDelegationError::Library) is a failure of the call: the
    /// node has no issuer or no enrollment.
    ///
    /// Invites created before keep the deadline they were issued with, and redemption still
    /// checks current policy. A credential issued after the replacement ends no later than the
    /// new delegation does.
    pub async fn replace_issuer_delegation<E, Fut>(
        &self,
        chain: &str,
        commit: impl FnOnce(String) -> Fut,
    ) -> std::result::Result<DelegationReplacement, ReplaceDelegationError<E>>
    where
        Fut: std::future::Future<Output = std::result::Result<(), E>>,
    {
        use ReplaceDelegationError as Failure;
        let library = Failure::Library;
        let answer = self
            .replacement_step(&serde_json::json!({ "step": "verify", "chain": chain }))
            .map_err(library)?;
        let unreadable = |what: &str| {
            Failure::Library(transport(format!(
                "the library's replacement answer {what}"
            )))
        };
        match answer["outcome"].as_str() {
            Some("unchanged") => Ok(DelegationReplacement::Unchanged {
                expires_at: expiry_of(&answer, "expires_at").map_err(Failure::Library)?,
            }),
            Some("refused") => {
                let code = answer["code"].as_str().unwrap_or_default();
                let code = DelegationRefusalCode::from_code(code)
                    .ok_or_else(|| unreadable(&format!("has the unknown refusal code {code:?}")))?;
                Err(Failure::Refused(DelegationRefusal {
                    code,
                    message: answer["message"].as_str().unwrap_or_default().to_owned(),
                    retryable: answer["retryable"].as_bool().unwrap_or(false),
                }))
            }
            Some("ready") => {
                // From here the library holds the replacement lock: whatever ends this call
                // other than a completed activation abandons the replacement.
                let mut guard = AbandonOnDrop {
                    node: self,
                    armed: true,
                };
                let verified = answer["chain"]
                    .as_str()
                    .ok_or_else(|| unreadable("has no chain"))?
                    .to_owned();
                commit(verified.clone()).await.map_err(Failure::Commit)?;
                let done = self
                    .replacement_step(&serde_json::json!({ "step": "activate", "chain": verified }))
                    .map_err(Failure::Library)?;
                if done["outcome"].as_str() != Some("replaced") {
                    return Err(unreadable("did not report the delegation replaced"));
                }
                guard.armed = false;
                Ok(DelegationReplacement::Replaced {
                    previous_expires_at: expiry_of(&done, "previous_expires_at")
                        .map_err(Failure::Library)?,
                    expires_at: expiry_of(&done, "expires_at").map_err(Failure::Library)?,
                })
            }
            _ => Err(unreadable("has no known outcome")),
        }
    }

    /// Enroll with the node at `server`, now, over the reciprocal handshake
    /// (`aster_enrollment_enroll`; native `Enrollment::connect`, with the client sequence of
    /// `AsterClient::connect` on a client node). It is the typed address entry the broker needs
    /// to enroll a runner selected after the node started, and the bounded handshake of a
    /// deploy: neither can be expressed as the start-up `replicas`, which cover policy replicas
    /// known when the node starts (see
    /// [`AsterServer::replace_policy_replicas`](crate::rpc::AsterServer::replace_policy_replicas)
    /// for the replica list).
    ///
    /// * On a **client** node: the server verifies this node's credential and this node the
    ///   server's, the fleet namespace the server offers is synchronized (unless
    ///   `synchronize = false`), and renewal starts (unless `renew = false`; at most one renewal
    ///   per node). Call it before the first connection to the server, or again after a refused
    ///   call to re-enroll. The reciprocal handshake is bounded by `limits.sync_timeout_ms`.
    /// * On a **server** node: the existing reciprocal peer connect only, with no client
    ///   provisioning, policy bootstrap, renewal or publisher setup. It can refresh an
    ///   admission while an RPC session is open; the outcome has `renewing` and `redeemed`
    ///   `false`.
    ///
    /// Errors keep the library's distinct meanings. An admission decision of either side is an
    /// [`Error::Transport`] whose source downcasts to [`AdmissionError`] (`Denied`: the server
    /// refused this node or this node refused the server; `NotAdmitted`; `ClockSkew` and
    /// `Unavailable`, both retryable). A server that could not be reached or did not finish
    /// the handshake is [`Error::Connection`]. A node without enrollment is
    /// `InvalidArgument`.
    ///
    /// The call has no deadline of its own beyond the library's handshake bound: wrap it in a
    /// timeout to bound it further. Dropping the future cancels the library's operation.
    pub async fn enroll(&self, server: &NodeAddr) -> Result<EnrollmentOutcome> {
        if self.inner.enrollment.is_none() {
            return Err(no_enrollment("enroll"));
        }
        let done = self.enroll_raw(server).await?;
        EnrollmentOutcome::from_json(&done)
    }
}

impl super::Enrollment {
    /// [`Node::peer_claims`] on this server's node.
    pub fn peer_claims(&self, peer: &[u8; 32]) -> Result<Option<AdmissionEvidence>> {
        self.node().peer_claims(peer)
    }

    /// [`Node::check_local_principal`] on this server's node.
    pub async fn check_local_principal(
        &self,
        caller: &[u8; 32],
    ) -> std::result::Result<LocalPrincipalAdmission, AdmissionError> {
        self.node().check_local_principal(caller).await
    }

    /// [`Node::credential`] on this server's node.
    pub fn credential(&self) -> Result<Option<OwnCredential>> {
        self.node().credential()
    }

    /// [`Node::enrollment_status`] on this server's node.
    pub fn status(&self) -> Result<EnrollmentStatus> {
        self.node().enrollment_status()
    }

    /// [`Node::replace_credential`] on this server's node.
    pub async fn replace_credential(&self, chain: &str) -> Result<CredentialReplacement> {
        self.node().replace_credential(chain).await
    }

    /// [`Node::replace_issuer_delegation`] on this server's node.
    pub async fn replace_issuer_delegation<E, Fut>(
        &self,
        chain: &str,
        commit: impl FnOnce(String) -> Fut,
    ) -> std::result::Result<DelegationReplacement, ReplaceDelegationError<E>>
    where
        Fut: std::future::Future<Output = std::result::Result<(), E>>,
    {
        self.node().replace_issuer_delegation(chain, commit).await
    }

    /// [`Node::enroll`] on this server's node.
    pub async fn enroll(&self, server: &NodeAddr) -> Result<EnrollmentOutcome> {
        self.node().enroll(server).await
    }

    /// Create an invite from explicit settings with this server's issuer (`[enrollment.issuer]
    /// delegation_file`). Hand [`CreatedInvite::ticket`](super::CreatedInvite::ticket) to the new
    /// node; it is a secret until the invite is used up or expires.
    ///
    /// Refusals keep the library's meaning apart. `InvalidArgument` is for no issuer (the
    /// library's `NOT_FOUND`) and for the library's own `INVALID_ARGUMENT` (a bad lifetime or use
    /// count, route-name settings the issuer cannot honour). Claims beyond the issuer's delegation
    /// (or from a revoked or expired issuer) are the library's `PERMISSION_DENIED`, and a failing
    /// record store its `INTERNAL`: each is a `Transport` error, as every other library status
    /// is, and [`Error::abi_failure`] reports the raw status. (Native's
    /// `AsterServer::create_invite` reports all of these but a store failure as
    /// `InvalidArgument`; this call does not.) A clone taken from a started server works from any
    /// task, and after the node is shut down (or its runtime closed) it refuses with the
    /// runtime's closed outcome (`CANCELLED` "runtime closed" for a private runtime), never a
    /// hang. (`aster_enrollment_invite_create`.)
    pub async fn create_invite(&self, invite: super::Invite) -> Result<super::CreatedInvite> {
        let node = self.node().clone();
        if node.inner.enrollment.is_none() {
            return Err(no_issuer());
        }
        let body = invite.to_json()?;
        let rt = node.inner.rt.clone();
        let reply = rt
            .blocking(Spec::call(0), Context::Other, move || {
                Ok(node
                    .inner
                    .enrollment
                    .as_ref()
                    .expect("checked before the call")
                    .invite_create(&body))
            })
            .await?;
        invite_reply(reply).and_then(|created| super::CreatedInvite::from_json(&created))
    }

    /// Every invite record this server's issuer holds, used up and expired ones included
    /// (`aster_enrollment_invites`; native `Issuer::invites`). A record carries the invite's id,
    /// profile, claims, lifetime, uses and each redemption, never the token or the ticket.
    /// Refuses as [`create_invite`](Self::create_invite) does without an issuer; a failing record
    /// store is the library's `INTERNAL` as a `Transport` error.
    pub async fn invites(&self) -> Result<Vec<super::InviteRecord>> {
        let node = self.node().clone();
        if node.inner.enrollment.is_none() {
            return Err(no_issuer());
        }
        let rt = node.inner.rt.clone();
        let reply = rt
            .blocking(Spec::call(0), Context::Other, move || {
                Ok(node
                    .inner
                    .enrollment
                    .as_ref()
                    .expect("checked before the call")
                    .invites())
            })
            .await?;
        invite_reply(reply).and_then(|list| super::InviteRecord::list_from_json(&list))
    }

    /// Replace the `[enrollment] replicas` while the server runs, for example to add a peer
    /// deployed after the server started: it enrolls with the new list, synchronizes the fleet
    /// namespace from the first replica that completes, and maintains the new list from then on
    /// (`aster_enrollment_replace_replicas`). `InvalidArgument` for an empty or invalid list;
    /// `Unavailable`-shaped failures keep the previous list. After the node is shut down it
    /// refuses as [`create_invite`](Self::create_invite) does.
    pub async fn replace_policy_replicas(
        &self,
        replicas: &[String],
    ) -> Result<super::ReplicaAttachment> {
        let node = self.node();
        let Some(enrollment) = &node.inner.enrollment else {
            return Err(Error::InvalidArgument(
                "enrollment is not configured on this server".into(),
            ));
        };
        let items: Vec<&[u8]> = replicas.iter().map(|r| r.as_bytes()).collect();
        let done = node
            .inner
            .rt
            .operation(
                |_runtime, user_data| enrollment.replace_replicas(&items, user_data),
                sys::ASTER_EVENT_ENROLLMENT_RESULT,
                None,
                Context::Other,
            )
            .await?;
        super::ReplicaAttachment::from_json(&done.data)
    }
}

/// The refusal of an issuer operation on a server without an issuer: native's text, and the
/// library's `NOT_FOUND`.
fn no_issuer() -> Error {
    Error::InvalidArgument("invites need an issuer: set [enrollment.issuer] delegation_file".into())
}

/// An issuer operation's library reply as the SDK reports it: `NOT_FOUND` is "no issuer";
/// `INVALID_ARGUMENT` is `InvalidArgument` with the library's text; every other status
/// (`PERMISSION_DENIED` for claims the issuer could never sign, `INTERNAL` for a failing store)
/// takes the ordinary translation, which keeps the raw status for `abi_failure()`.
fn invite_reply(reply: std::result::Result<Vec<u8>, AbiError>) -> Result<Vec<u8>> {
    reply.map_err(|e| match e.status {
        Status::NotFound => no_issuer(),
        _ => crate::error::translate(e, Context::Other),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn id(byte: u8) -> String {
        hex::encode([byte; 32])
    }

    fn evidence_json() -> Value {
        json!({
            "subject": id(1), "root": id(2), "issuer": id(3),
            "issuers": [id(3), id(2)], "source": "chain", "chain_digest": id(4),
            "document_id": null, "revision": null, "credential_id": "jti-1",
            "audience": ["fleet"], "scopes": ["a"], "tags": [],
            "attributes": {"k": {"type": "string", "value": "v"}},
            "issued_at": 10, "not_before": null, "expires_at": 20,
            "registration": "persistent",
        })
    }

    #[test]
    fn evidence_keeps_unknown_apart_from_empty_and_reads_every_field() {
        let evidence = AdmissionEvidence::from_value(&evidence_json()).unwrap();
        assert_eq!(evidence.subject, [1; 32]);
        assert_eq!(evidence.root, [2; 32]);
        assert_eq!(evidence.issuer, [3; 32]);
        assert_eq!(evidence.issuers, vec![[3; 32], [2; 32]]);
        assert_eq!(evidence.chain_digest, Some([4; 32]));
        assert_eq!(evidence.scopes, Some(["a".to_string()].into()));
        assert_eq!(
            evidence.tags,
            Some(BTreeSet::new()),
            "empty is a complete set"
        );
        assert_eq!(
            evidence.attributes.as_ref().unwrap()["k"],
            TypedAttribute::String("v".into())
        );
        assert_eq!(evidence.registration, Some(Registration::Persistent));
        assert_eq!(evidence.expires_at, Some(20));

        let mut unknown = evidence_json();
        unknown["scopes"] = Value::Null;
        unknown["tags"] = Value::Null;
        unknown["attributes"] = Value::Null;
        unknown["registration"] = Value::Null;
        let evidence = AdmissionEvidence::from_value(&unknown).unwrap();
        assert_eq!(evidence.scopes, None, "null is unknown, not empty");
        assert_eq!(evidence.tags, None);
        assert_eq!(evidence.attributes, None);
        assert_eq!(evidence.registration, None);
    }

    #[test]
    fn evidence_that_is_malformed_is_an_error_not_a_default() {
        for (field, bad) in [
            ("subject", json!("zz")),
            ("root", json!(id(1)[..10].to_string())),
            ("source", json!("elsewhere")),
            ("issuers", json!(["nope"])),
            ("issued_at", json!("yesterday")),
        ] {
            let mut value = evidence_json();
            value[field] = bad;
            assert!(
                matches!(
                    AdmissionEvidence::from_value(&value),
                    Err(Error::Transport(_))
                ),
                "{field}"
            );
        }
        assert!(AdmissionEvidence::from_value(&json!({})).is_err());
    }

    #[test]
    fn a_status_is_read_into_its_standing_and_renewal_outcome() {
        let mut body = json!({
            "side": "client", "trusted_root": id(5), "fleet_namespace": id(6),
            "audience": "fleet", "credential": evidence_json(),
            "local_evidence": null,
            "local_standing": {"state": "denied", "reason": {"code": "node_revoked", "definite": true, "detail": null}},
            "root_state": {"root": id(5), "next_commitment": id(7), "seq": 2},
            "root_rotations": ["r1"], "renewing": true,
            "renewal_outcome": {"state": "refused", "reason": {"code": "denied", "message": "no", "retryable": true}},
            "issuer": id(8), "bound_policy_documents": [{"purpose": "membership"}],
        });
        let status = EnrollmentStatus::from_json(body.to_string().as_bytes()).unwrap();
        assert_eq!(status.side, EnrollmentSide::Client);
        assert_eq!(status.trusted_root, [5; 32]);
        assert_eq!(status.fleet_namespace, [6; 32]);
        assert_eq!(status.credential.as_ref().unwrap().subject, [1; 32]);
        assert_eq!(status.local_evidence, None);
        assert_eq!(
            status.local_standing,
            Some(Standing::Denied(DenialReason {
                code: "node_revoked".into(),
                definite: true,
                detail: None
            }))
        );
        assert_eq!(
            status.root_state,
            Some(RootState {
                root: [5; 32],
                next_commitment: [7; 32],
                seq: 2
            })
        );
        assert_eq!(status.root_rotations, vec!["r1".to_string()]);
        assert!(status.renewing);
        assert_eq!(
            status.renewal_outcome,
            Some(RenewalOutcome::Refused {
                code: "denied".into(),
                message: "no".into(),
                retryable: true
            })
        );
        assert_eq!(status.issuer, Some([8; 32]));
        assert_eq!(status.bound_policy_documents.len(), 1);

        for (standing, expect) in [
            (json!({"state": "registered"}), Standing::Registered),
            (json!({"state": "unregistered"}), Standing::Unregistered),
            (
                json!({"state": "unknown", "error": "pending"}),
                Standing::Unknown("pending".into()),
            ),
        ] {
            body["local_standing"] = standing;
            let status = EnrollmentStatus::from_json(body.to_string().as_bytes()).unwrap();
            assert_eq!(status.local_standing, Some(expect));
        }
        for (outcome, expect) in [
            (json!({"state": "registered"}), RenewalOutcome::Registered),
            (json!({"state": "expired"}), RenewalOutcome::Expired),
            (
                json!({"state": "no_credential"}),
                RenewalOutcome::NoCredential,
            ),
        ] {
            body["renewal_outcome"] = outcome;
            let status = EnrollmentStatus::from_json(body.to_string().as_bytes()).unwrap();
            assert_eq!(status.renewal_outcome, Some(expect));
        }
        body["renewal_outcome"] = Value::Null;
        body["local_standing"] = json!({"state": "mystery"});
        assert!(EnrollmentStatus::from_json(body.to_string().as_bytes()).is_err());
        body["local_standing"] = Value::Null;
        body["side"] = json!("both");
        assert!(EnrollmentStatus::from_json(body.to_string().as_bytes()).is_err());
    }

    #[test]
    fn an_enrollment_outcome_reads_readiness_renewal_and_a_foreign_admission() {
        let readiness = json!({"peer": id(9), "source": "chain", "observed_source": "1.2.3.4:5",
            "policy_sync": null, "local_clock": "not_checked"});
        let body = json!({"readiness": readiness, "renewing": true, "redeemed": false,
            "publisher_error": "no key"});
        let outcome = EnrollmentOutcome::from_json(body.to_string().as_bytes()).unwrap();
        assert_eq!(outcome.readiness.as_ref().unwrap().peer, [9; 32]);
        assert!(outcome.renewing && !outcome.redeemed);
        assert_eq!(outcome.publisher_error.as_deref(), Some("no key"));
        assert_eq!(outcome.foreign, None);

        let foreign = json!({"readiness": null, "renewing": false, "redeemed": false,
            "foreign": {"answer": 1}});
        let outcome = EnrollmentOutcome::from_json(foreign.to_string().as_bytes()).unwrap();
        assert_eq!(
            outcome.readiness, None,
            "a foreign admission has no readiness"
        );
        assert_eq!(outcome.foreign, Some(json!({"answer": 1})));
        assert!(EnrollmentOutcome::from_json(b"{\"readiness\": {\"peer\": \"x\"}}").is_err());
    }

    #[test]
    fn a_blocking_failure_keeps_its_admission_decision_by_status() {
        let failure = |status| AbiError {
            raw: 0,
            status,
            message: "why".into(),
            required_len: None,
        };
        assert_eq!(
            admission_of(&failure(Status::Unauthenticated)),
            AdmissionError::NotAdmitted
        );
        assert_eq!(
            admission_of(&failure(Status::PermissionDenied)),
            AdmissionError::Denied {
                message: "why".into(),
                reason: None,
            }
        );
        assert_eq!(
            admission_of(&failure(Status::Unavailable)),
            AdmissionError::Unavailable("why".into())
        );
        assert_eq!(
            admission_of(&failure(Status::Internal)),
            AdmissionError::Unavailable("why".into())
        );
    }

    fn abi_failure_of(status: Status, raw: i32) -> AbiError {
        AbiError {
            raw,
            status,
            message: "why".into(),
            required_len: None,
        }
    }

    #[test]
    fn a_verify_failure_is_invalid_only_for_invalid_argument_and_rejected_only_for_denied() {
        assert!(matches!(
            verify_failure(abi_failure_of(Status::InvalidArgument, 1)),
            OfflineVerifyError::Invalid(m) if m == "why"
        ));
        assert!(matches!(
            verify_failure(abi_failure_of(Status::PermissionDenied, 15)),
            OfflineVerifyError::Rejected(m) if m == "why"
        ));
        for (status, raw, name) in [
            (Status::AbiMismatch, 12, "ASTER_STATUS_ABI_MISMATCH"),
            (Status::Internal, 7, "ASTER_STATUS_INTERNAL"),
            (Status::AlreadyClosed, 3, "ASTER_STATUS_ALREADY_CLOSED"),
            (Status::Unauthenticated, 14, "ASTER_STATUS_UNAUTHENTICATED"),
            (Status::Unavailable, 19, "ASTER_STATUS_UNAVAILABLE"),
        ] {
            match verify_failure(abi_failure_of(status, raw)) {
                OfflineVerifyError::Other(error) => {
                    assert_eq!(error.abi_failure().map(|f| f.status), Some(name));
                }
                other => panic!("{status:?} became {other:?}"),
            }
        }
    }

    #[test]
    fn an_unreadable_or_non_offline_verify_reply_is_other_not_invalid() {
        let good =
            json!({"verified": true, "revocations_checked": false, "evidence": evidence_json()});
        assert!(read_verified(good.to_string().as_bytes()).is_ok());
        let mut checked = good.clone();
        checked["revocations_checked"] = json!(true);
        let mut unverified = good.clone();
        unverified["verified"] = json!(false);
        let mut bad_evidence = good;
        bad_evidence["evidence"]["subject"] = json!("zz");
        for body in [
            checked.to_string(),
            unverified.to_string(),
            bad_evidence.to_string(),
            "not json".to_string(),
        ] {
            assert!(
                matches!(
                    read_verified(body.as_bytes()),
                    Err(OfflineVerifyError::Other(_))
                ),
                "{body}"
            );
        }
    }

    #[test]
    fn a_status_that_is_not_a_decision_is_unavailable_and_a_decision_keeps_its_kind() {
        for (status, raw) in [(Status::AbiMismatch, 12), (Status::AlreadyClosed, 3)] {
            assert_eq!(
                admission_of(&abi_failure_of(status, raw)),
                AdmissionError::Unavailable("why".into())
            );
        }
    }

    #[test]
    fn an_own_credential_does_not_print_its_chain() {
        let credential = OwnCredential {
            chain: "secret-chain-text".into(),
            evidence: AdmissionEvidence::from_value(&evidence_json()).unwrap(),
        };
        assert!(!format!("{credential:?}").contains("secret-chain-text"));
        assert_eq!(credential.chain(), "secret-chain-text");
    }
}
