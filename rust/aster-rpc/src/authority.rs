//! Root-authored policy records and root rotation, typed over the library's authority
//! operations.
//!
//! **Records.** The root publishes four kinds of signed policy record in the fleet document:
//! [`NodeRegistrationV1`], [`CredentialStatusV1`], [`IssuerStatusV1`] and
//! [`NamespaceBindingV1`]. Each type has its own pair: `to_root_record` turns a record into the
//! document key and the exact bytes to store, and `from_root_record` checks stored bytes and
//! reads the record back. The key derivation and the schema are the library's
//! (`aster_root_record`); the bytes are the record's JSON in field order, the encoding ax
//! persists today (the native types' own serialisation).
//!
//! What "signed" means here: a record carries no signature of its own. It is signed by being
//! written, as the root's document author, into the pinned fleet namespace; the reader
//! ([`RootRecordReader`](crate::RootRecordReader)) accepts only that author's entries. So
//! `to_root_record` neither signs nor publishes: write the bytes with
//! [`Doc::set_bytes_durable`](crate::Doc::set_bytes_durable) under the root's author. Policy
//! checks that depend on the verifier (the pinned root, the audience, the version, the monotonic
//! revision chain against stored state) run in the library's enrollment store, not here; the
//! revision rules themselves are [`check_root_revision`] and [`should_record_rejection`].
//!
//! **Rotation.** The root commits to its successor key ([`next_root_commitment`]); only that key
//! can sign the statement that replaces the root ([`issue_root_rotation`]); a verifier pins a
//! [`RootState`] and accepts the next statement with [`verify_root_rotation`], or checks a
//! statement already applied with [`verify_applied_rotation`]. Nothing here stores the pin.
//!
//! The names and shapes follow the native facade (`aster::enrollment`, `aster::delegation`).

use std::collections::BTreeSet;
use std::fmt;

use serde::{Deserialize, Deserializer, Serialize};
use serde_json::{json, Value};

use crate::abi::generated as abi;
use crate::enrollment::{AdmissionClaims, Audience, ClockSynchronization, PublisherGrantRecord};
use crate::error::{Error, Result};
use crate::id::{NamespaceId, PublicKey, SecretKey};

/// The fleet document key prefix every policy record lives under (`aster/enrollment/v1/`).
pub const POLICY_RECORD_PREFIX: &str = "aster/enrollment/v1/";

/// The version every policy record of this release carries.
pub const POLICY_RECORD_VERSION: u32 = 1;

/// A record ready to store: the document key and the record's bytes. Write it as the root's
/// author; a record written by anyone else is ignored by every reader.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RootRecord {
    /// The exact document key (UTF-8).
    pub key: Vec<u8>,
    /// The record: JSON with its fields in declaration order.
    pub bytes: Vec<u8>,
}

/// Why stored bytes are not a root record of the expected kind. The causes stay apart because
/// they mean different things to a reader: a record to skip, a record of another kind, a record
/// the library refuses, a library that could not be asked.
#[derive(Debug, thiserror::Error)]
pub enum RecordError {
    /// Not JSON, not UTF-8, or an object with a duplicate key
    /// ([`validate_root_record_json`]).
    #[error("root record is not valid unique-key JSON")]
    InvalidJson,
    /// Valid JSON that is not this kind's record: a missing, unknown or mistyped field, or the
    /// record of another kind (every record type refuses unknown fields).
    #[error("root record does not match the expected schema: {0}")]
    Schema(String),
    /// A record of the right shape the library refuses to key, such as a subject that is not 32
    /// bytes of hex.
    #[error("root record refused: {0}")]
    Refused(String),
    /// The library could not be asked, or answered something this crate does not understand.
    #[error(transparent)]
    Other(Error),
}

fn bad_reply(what: &str) -> Error {
    Error::Transport(anyhow::anyhow!("the library's reply {what}"))
}

fn json_bytes(value: &Value) -> Result<Vec<u8>> {
    serde_json::to_vec(value).map_err(|e| Error::Transport(e.into()))
}

fn parse_reply(bytes: &[u8]) -> Result<Value> {
    serde_json::from_slice(bytes).map_err(|e| Error::Transport(e.into()))
}

/// One `aster_root_record` request.
fn root_record_call(kind: &str, record: Value) -> Result<Value> {
    let request = json_bytes(&json!({ "kind": kind, "record": record }))?;
    parse_reply(&abi::root_record(&request)?)
}

fn key_of(reply: &Value) -> Result<Vec<u8>> {
    reply["key"]
        .as_str()
        .map(|k| k.as_bytes().to_vec())
        .ok_or_else(|| bad_reply("has no key"))
}

/// Normalise `record` in the library and derive its key. The library re-serialises the record
/// it parsed; a record it would store differently than this crate does is refused instead of
/// stored, so the two schemas cannot drift apart silently.
fn to_root_record<T: Serialize>(kind: &str, record: &T) -> Result<RootRecord> {
    let value = serde_json::to_value(record).map_err(|e| Error::Transport(e.into()))?;
    let reply = root_record_call(kind, value.clone())?;
    if reply["record"] != value {
        return Err(bad_reply(
            "normalised the record differently than it was given",
        ));
    }
    Ok(RootRecord {
        key: key_of(&reply)?,
        // The record itself, not the `Value`: a `Value` sorts its keys, and what is stored is
        // the fields in declaration order, as the native types serialise.
        bytes: serde_json::to_vec(record).map_err(|e| Error::Transport(e.into()))?,
    })
}

/// Check `bytes` and read them as `T`, then have the library derive the record's key (which
/// also refuses malformed identities).
fn from_root_record<T: for<'de> Deserialize<'de> + Serialize>(
    kind: &str,
    bytes: &[u8],
) -> std::result::Result<(T, Vec<u8>), RecordError> {
    validate_root_record_json(bytes).map_err(|e| match e {
        RecordError::Other(e) => RecordError::Other(e),
        _ => RecordError::InvalidJson,
    })?;
    let record: T =
        serde_json::from_slice(bytes).map_err(|e| RecordError::Schema(e.to_string()))?;
    let value = serde_json::to_value(&record)
        .map_err(|e| RecordError::Other(Error::Transport(e.into())))?;
    match root_record_call(kind, value) {
        Ok(reply) => Ok((record, key_of(&reply).map_err(RecordError::Other)?)),
        Err(Error::InvalidArgument(why)) => Err(RecordError::Refused(why)),
        Err(other) => Err(RecordError::Other(other)),
    }
}

/// Whether `bytes` are a JSON document with no duplicate object keys (`aster_root_record`,
/// kind `validate_json`; the native `validate_root_record_json`). Not valid UTF-8 is not valid.
/// Readers run this before parsing, because a parser that keeps the last duplicate lets two
/// replicas read different records.
pub fn validate_root_record_json(bytes: &[u8]) -> std::result::Result<(), RecordError> {
    let Ok(text) = std::str::from_utf8(bytes) else {
        return Err(RecordError::InvalidJson);
    };
    let reply =
        root_record_call("validate_json", json!({ "json": text })).map_err(RecordError::Other)?;
    match reply["valid"].as_bool() {
        Some(true) => Ok(()),
        Some(false) => Err(RecordError::InvalidJson),
        None => Err(RecordError::Other(bad_reply("has no verdict"))),
    }
}

fn optional_date<'de, D: Deserializer<'de>>(d: D) -> std::result::Result<Option<u64>, D::Error> {
    u64::deserialize(d).map(Some)
}

// ------------------------------------------------------------------------------ records --

/// The state of a node registration.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum NodeRegistrationStatus {
    /// The node is admitted.
    Active,
    /// The node is denied.
    Revoked,
    /// A newer registration replaced this one.
    Superseded,
}

/// The root's registration of one node (`NodeRegistrationV1`): its lifetime and claims replace
/// credential evidence, and never extend a credential's signed validity. Stored at
/// [`node_registration_key`].
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct NodeRegistrationV1 {
    /// Schema version, [`POLICY_RECORD_VERSION`].
    pub version: u32,
    /// The root's public key (hex).
    pub issuer: String,
    /// The node's public key (hex).
    pub subject: String,
    /// The fleet audience.
    pub audience: Audience,
    /// Monotonic revision, at least 1.
    pub revision: u64,
    /// UTC seconds the record was issued.
    pub issued_at: u64,
    /// UTC seconds before which the registration is not valid. An absent field, not a null.
    #[serde(
        default,
        deserialize_with = "optional_date",
        skip_serializing_if = "Option::is_none"
    )]
    pub not_before: Option<u64>,
    /// UTC seconds the registration expires. An absent field, not a null.
    #[serde(
        default,
        deserialize_with = "optional_date",
        skip_serializing_if = "Option::is_none"
    )]
    pub expires_at: Option<u64>,
    /// Active, revoked or superseded.
    pub status: NodeRegistrationStatus,
    /// What the registration grants.
    pub claims: AdmissionClaims,
    /// Restrictions a consumer must implement to honour the registration.
    pub mandatory: Vec<String>,
    /// A newer active registration must name the exact prior denied revision.
    pub reauthorizes_revision: Option<u64>,
    /// An operator note, typically why a node was revoked. It confers and withholds nothing.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

impl NodeRegistrationV1 {
    /// The key and bytes to store (`aster_root_record`, kind `registration`).
    pub fn to_root_record(&self) -> Result<RootRecord> {
        to_root_record("registration", self)
    }

    /// Check stored bytes and read the registration, with the key it belongs at.
    pub fn from_root_record(bytes: &[u8]) -> std::result::Result<(Self, Vec<u8>), RecordError> {
        from_root_record("registration", bytes)
    }
}

/// The root's statement about one credential (`CredentialStatusV1`), stored at
/// [`credential_status_key`].
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct CredentialStatusV1 {
    /// Schema version, [`POLICY_RECORD_VERSION`].
    pub version: u32,
    /// The root's public key (hex).
    pub issuer: String,
    /// The credential's id (`jti`).
    pub credential_id: String,
    /// Monotonic revision, at least 1.
    pub revision: u64,
    /// UTC seconds the record was issued.
    pub issued_at: u64,
    /// Whether the credential is revoked.
    pub revoked: bool,
    /// Reinstating a revoked credential must name the exact revoked revision.
    pub reauthorizes_revision: Option<u64>,
}

impl CredentialStatusV1 {
    /// The key and bytes to store (`aster_root_record`, kind `credential_status`).
    pub fn to_root_record(&self) -> Result<RootRecord> {
        to_root_record("credential_status", self)
    }

    /// Check stored bytes and read the status, with the key it belongs at.
    pub fn from_root_record(bytes: &[u8]) -> std::result::Result<(Self, Vec<u8>), RecordError> {
        from_root_record("credential_status", bytes)
    }
}

/// The state of an issuer.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum IssuerStatus {
    /// The delegate may issue.
    Active,
    /// Chains through the delegate stop admitting once a verifier has synced this record.
    Revoked,
}

/// The root's statement about one delegate key (`IssuerStatusV1`). Only revocation matters for
/// admission. Stored at [`issuer_status_key`].
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct IssuerStatusV1 {
    /// Schema version, [`POLICY_RECORD_VERSION`].
    pub version: u32,
    /// The root's public key (hex).
    pub issuer: String,
    /// The delegate key (hex).
    pub subject: String,
    /// The fleet audience.
    pub audience: Audience,
    /// Monotonic revision, at least 1.
    pub revision: u64,
    /// UTC seconds the record was issued.
    pub issued_at: u64,
    /// Active or revoked.
    pub status: IssuerStatus,
    /// Reactivating a revoked issuer must name the exact revoked revision.
    pub reauthorizes_revision: Option<u64>,
}

impl IssuerStatusV1 {
    /// The key and bytes to store (`aster_root_record`, kind `issuer_status`).
    pub fn to_root_record(&self) -> Result<RootRecord> {
        to_root_record("issuer_status", self)
    }

    /// Check stored bytes and read the status, with the key it belongs at.
    pub fn from_root_record(bytes: &[u8]) -> std::result::Result<(Self, Vec<u8>), RecordError> {
        from_root_record("issuer_status", bytes)
    }
}

/// What a bound namespace is for.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, PartialOrd, Ord)]
#[serde(rename_all = "snake_case")]
pub enum NamespacePurpose {
    /// Node registrations for one role group.
    Membership,
    /// Exec grants for one role.
    ExecGrants,
    /// Observer-written admission observations, read by the root.
    Observations,
    /// A namespace an application binds, such as a synchronised tree.
    Application,
}

/// Whether a namespace binding is in force.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum BindingStatus {
    /// The binding is in force.
    Active,
    /// The binding is withdrawn.
    Retired,
}

/// A root-authored record that binds another namespace to the fleet (`NamespaceBindingV1`):
/// only bound namespaces confer authority. Stored at [`namespace_binding_key`].
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct NamespaceBindingV1 {
    /// Schema version, [`POLICY_RECORD_VERSION`].
    pub version: u32,
    /// The root's public key (hex).
    pub issuer: String,
    /// The bound namespace id (lowercase hex).
    pub namespace: String,
    /// What the namespace is for.
    pub purpose: NamespacePurpose,
    /// Scopes that may read it.
    pub read_scopes: BTreeSet<String>,
    /// Observer scopes that may write it; valid only for the observations and application
    /// purposes.
    pub write_scopes: BTreeSet<String>,
    /// Monotonic revision, at least 1.
    pub revision: u64,
    /// Active or retired.
    pub status: BindingStatus,
}

impl NamespaceBindingV1 {
    /// The key and bytes to store (`aster_root_record`, kind `namespace_binding`).
    pub fn to_root_record(&self) -> Result<RootRecord> {
        to_root_record("namespace_binding", self)
    }

    /// Check stored bytes and read the binding, with the key it belongs at.
    pub fn from_root_record(bytes: &[u8]) -> std::result::Result<(Self, Vec<u8>), RecordError> {
        from_root_record("namespace_binding", bytes)
    }
}

fn record_key(record_kind: &str, fields: Value) -> Result<Vec<u8>> {
    let mut record = fields;
    record["record_kind"] = json!(record_kind);
    key_of(&root_record_call("key", record)?)
}

fn hex32(bytes: &[u8; 32]) -> String {
    hex::encode(bytes)
}

/// The key of a node's registration, `aster/enrollment/v1/nodes/<subject hex>`.
pub fn node_registration_key(subject: &[u8; 32]) -> Result<Vec<u8>> {
    record_key("registration", json!({ "subject": hex32(subject) }))
}

/// The key of an issuer's status, `aster/enrollment/v1/issuers/<delegate hex>`.
pub fn issuer_status_key(delegate: &[u8; 32]) -> Result<Vec<u8>> {
    record_key("issuer_status", json!({ "subject": hex32(delegate) }))
}

/// The key of a namespace binding, `aster/enrollment/v1/namespaces/<namespace hex>`.
pub fn namespace_binding_key(namespace: &[u8; 32]) -> Result<Vec<u8>> {
    record_key(
        "namespace_binding",
        json!({ "namespace": hex32(namespace) }),
    )
}

/// The key of a credential's status, `aster/enrollment/v1/credentials/<BLAKE3 of the id>`.
pub fn credential_status_key(credential_id: &str) -> Result<Vec<u8>> {
    record_key(
        "credential_status",
        json!({ "credential_id": credential_id }),
    )
}

/// The key of an observation, written by the observer in the observations namespace.
pub fn observation_key(observer: &[u8; 32], subject: &[u8; 32]) -> Result<Vec<u8>> {
    record_key(
        "observation",
        json!({ "observer": hex32(observer), "subject": hex32(subject) }),
    )
}

/// A withdrawal of an identity publisher's sealed grant: the key and the record bytes (hex),
/// to be written by the root in place of the grant (`aster_root_record`, kind
/// `publisher_grant_withdrawal`).
pub fn publisher_grant_withdrawal(
    publisher: &[u8; 32],
    reason: &str,
) -> Result<PublisherGrantRecord> {
    let reply = root_record_call(
        "publisher_grant_withdrawal",
        json!({ "publisher": hex32(publisher), "reason": reason }),
    )?;
    serde_json::from_value(reply).map_err(|e| Error::Transport(e.into()))
}

// -------------------------------------------------------------------------- revision rules --

/// What a root-authored leaf's incoming revision means against what a verifier already holds.
/// The four refusals keep their native meanings (`RootRevisionError`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RevisionDecision {
    /// Newer: apply it.
    Changed,
    /// The same revision with the same content: nothing to do.
    Unchanged,
    /// Older than what is held, or at or below the denial watermark: ignore it.
    Stale,
    /// The same revision with different content: a conflict.
    Conflict,
    /// It must name the exact denied revision it reopens, and does not.
    ReauthorizationRequired,
}

/// The monotonic revision and denial-barrier rule for a root-authored leaf
/// (`aster_root_record`, kind `revision_check`; the native `check_root_revision`).
/// `same_content` matters only at equal revisions; `required_predecessor` is the denied revision
/// a new positive record must name in `reauthorizes_revision`.
pub fn check_root_revision(
    previous_revision: Option<u64>,
    denial_watermark: Option<u64>,
    incoming_revision: u64,
    same_content: bool,
    required_predecessor: Option<u64>,
    reauthorizes_revision: Option<u64>,
) -> Result<RevisionDecision> {
    let reply = root_record_call(
        "revision_check",
        json!({
            "previous_revision": previous_revision,
            "denial_watermark": denial_watermark,
            "incoming_revision": incoming_revision,
            "same_content": same_content,
            "required_predecessor": required_predecessor,
            "reauthorizes_revision": reauthorizes_revision,
        }),
    )?;
    match reply["decision"].as_str() {
        Some("changed") => Ok(RevisionDecision::Changed),
        Some("unchanged") => Ok(RevisionDecision::Unchanged),
        Some("stale") => Ok(RevisionDecision::Stale),
        Some("conflict") => Ok(RevisionDecision::Conflict),
        Some("reauthorization_required") => Ok(RevisionDecision::ReauthorizationRequired),
        _ => Err(bad_reply("has an unknown revision decision")),
    }
}

/// Whether a rejected revision raises the denial watermark (`aster_root_record`, kind
/// `rejection_check`; the native `should_record_rejection`).
pub fn should_record_rejection(
    previous_revision: Option<u64>,
    denial_watermark: Option<u64>,
    rejected_revision: u64,
) -> Result<bool> {
    let reply = root_record_call(
        "rejection_check",
        json!({
            "previous_revision": previous_revision,
            "denial_watermark": denial_watermark,
            "rejected_revision": rejected_revision,
        }),
    )?;
    reply["record_rejection"]
        .as_bool()
        .ok_or_else(|| bad_reply("has no rejection verdict"))
}

// ------------------------------------------------------------------------ host inspection --

/// This host's clock status, as enrollment judges credentials against it
/// (`aster_root_record`, kind `local_clock`).
pub fn local_clock_synchronization() -> Result<ClockSynchronization> {
    let reply = root_record_call("local_clock", json!({}))?;
    match reply["status"].as_str() {
        Some("synchronized") => Ok(ClockSynchronization::Synchronized),
        Some("unsynchronized") => Ok(ClockSynchronization::Unsynchronized),
        Some("unknown") => Ok(ClockSynchronization::NotChecked),
        _ => Err(bad_reply("has an unknown clock status")),
    }
}

/// What a document ticket names.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DocTicketInfo {
    /// The namespace the ticket opens.
    pub namespace: NamespaceId,
    /// Whether the ticket grants read access only.
    pub read_only: bool,
}

/// Read a document ticket's namespace and access without joining it
/// (`aster_root_record`, kind `document_ticket`).
pub fn inspect_doc_ticket(ticket: &str) -> Result<DocTicketInfo> {
    let reply = root_record_call("document_ticket", json!({ "ticket": ticket }))?;
    let namespace = reply["namespace"]
        .as_str()
        .ok_or_else(|| bad_reply("has no namespace"))?;
    Ok(DocTicketInfo {
        namespace: NamespaceId::from_hex(namespace)?,
        read_only: reply["read_only"]
            .as_bool()
            .ok_or_else(|| bad_reply("has no access"))?,
    })
}

// ------------------------------------------------------------------------------- rotation --

/// What a verifier pins about its root: the active root, a commitment to the next one, and the
/// number of rotations applied.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RootState {
    /// The active root's public key.
    pub root: [u8; 32],
    /// [`next_root_commitment`] of the key allowed to replace it.
    pub next_commitment: [u8; 32],
    /// 0 until the first rotation.
    pub seq: u64,
}

/// Why the root rotated.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RotationReason {
    /// A planned replacement.
    Routine,
    /// The old root is believed compromised.
    Compromise,
}

/// A rotation statement the library verified. Apply it with [`RootRotation::apply`] and store the
/// result atomically with any namespace re-targeting.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RootRotation {
    /// The new root's public key.
    pub new_root: [u8; 32],
    /// The root it replaces.
    pub previous_root: [u8; 32],
    /// Commitment to the root after this one.
    pub next_commitment: [u8; 32],
    /// This rotation's sequence number.
    pub seq: u64,
    /// The new root's fleet namespaces.
    pub namespaces: Vec<[u8; 32]>,
    /// UTC seconds the statement was issued.
    pub issued_at: u64,
    /// Why the root rotated.
    pub reason: RotationReason,
    /// The statement as received, for onward delivery.
    pub statement: String,
}

impl RootRotation {
    /// The pinned state after this rotation: the new root alone, and its commitment.
    pub fn apply(&self) -> RootState {
        RootState {
            root: self.new_root,
            next_commitment: self.next_commitment,
            seq: self.seq,
        }
    }
}

/// Why the library refused a rotation statement or its issuance, one variant per native
/// `ChainError`. The library reports them all as one status with the variant's name in its
/// diagnostic; this type reads the name back so callers can tell an expired statement from a
/// forged one.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum RotationRefusal {
    /// The trust context is outside the documented caps, or has no anchor.
    Configuration,
    /// Too large.
    Size,
    /// Not a well-formed statement.
    Malformed,
    /// A header that is not exactly `alg` and `typ`, or the wrong `typ`.
    Header,
    /// Wrong leaf kind, or a non-delegation link above the leaf.
    Grammar,
    /// `iat` is later than `now` plus the leeway.
    NotYetValid,
    /// `now` is at or past the expiry.
    Expired,
    /// An expiry not after issuance, or a lifetime above the limit.
    Lifetime,
    /// The statement does not continue the pinned root.
    Bridge,
    /// The leaf does not name the authenticated key.
    LeafMismatch,
    /// The signer is not the key the pinned commitment names.
    UntrustedAnchor,
    /// An audience mismatch.
    Audience,
    /// A child exceeds its parent's bounds.
    Attenuation,
    /// A delegate key is revoked.
    Revoked,
    /// A mandatory restriction the consumer does not implement.
    UnsupportedRestriction,
    /// The signature does not verify.
    Signature,
    /// The sequence is not exactly the next one.
    Sequence,
    /// Issuance could not sign or draw randomness.
    Issuance,
}

impl RotationRefusal {
    fn from_name(name: &str) -> Option<Self> {
        Some(match name {
            "Configuration" => Self::Configuration,
            "Size" => Self::Size,
            "Malformed" => Self::Malformed,
            "Header" => Self::Header,
            "Grammar" => Self::Grammar,
            "NotYetValid" => Self::NotYetValid,
            "Expired" => Self::Expired,
            "Lifetime" => Self::Lifetime,
            "Bridge" => Self::Bridge,
            "LeafMismatch" => Self::LeafMismatch,
            "UntrustedAnchor" => Self::UntrustedAnchor,
            "Audience" => Self::Audience,
            "Attenuation" => Self::Attenuation,
            "Revoked" => Self::Revoked,
            "UnsupportedRestriction" => Self::UnsupportedRestriction,
            "Signature" => Self::Signature,
            "Sequence" => Self::Sequence,
            "Issuance" => Self::Issuance,
            _ => return None,
        })
    }
}

impl fmt::Display for RotationRefusal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "root rotation rejected: {self:?}")
    }
}

impl std::error::Error for RotationRefusal {}

/// A failed rotation operation: the library's refusal of the statement, or anything else.
#[derive(Debug, thiserror::Error)]
pub enum RotationError {
    /// The library refused the statement (or its issuance) for this reason.
    #[error(transparent)]
    Refused(RotationRefusal),
    /// Anything that is not a refusal of the statement: a malformed argument, a library that
    /// could not be asked.
    #[error(transparent)]
    Other(Error),
}

/// The text the library puts in front of a native `ChainError`'s name
/// (`ChainError`'s `Display`, `core/src/delegation/mod.rs`).
const CHAIN_REJECTED: &str = "delegation chain rejected: ";

fn rotation_error(error: Error) -> RotationError {
    if let Error::InvalidArgument(message) = &error {
        if let Some(refusal) = message
            .strip_prefix(CHAIN_REJECTED)
            .and_then(RotationRefusal::from_name)
        {
            return RotationError::Refused(refusal);
        }
    }
    RotationError::Other(error)
}

fn rotation_call(request: Value) -> std::result::Result<Value, RotationError> {
    let body = json_bytes(&request).map_err(RotationError::Other)?;
    let reply = abi::root_rotation(&body).map_err(|e| rotation_error(e.into()))?;
    parse_reply(&reply).map_err(RotationError::Other)
}

/// The commitment to a next root key, `BLAKE3("aster.root.next.v1\0" || key)`
/// (`aster_root_rotation`, operation `commitment`).
pub fn next_root_commitment(next_root: &PublicKey) -> Result<[u8; 32]> {
    let reply = rotation_call(json!({
        "operation": "commitment",
        "public_key": next_root.to_hex(),
    }))
    .map_err(into_error)?;
    hex_field(&reply, "next_commitment").map_err(into_error)
}

/// A rotation failure as a plain [`Error`], for the operations that cannot be refused as a
/// statement (a commitment has no statement to refuse).
fn into_error(error: RotationError) -> Error {
    match error {
        RotationError::Other(e) => e,
        RotationError::Refused(r) => Error::InvalidArgument(r.to_string()),
    }
}

fn hex_field(value: &Value, name: &str) -> std::result::Result<[u8; 32], RotationError> {
    value[name]
        .as_str()
        .and_then(|h| hex::decode(h).ok())
        .and_then(|b| <[u8; 32]>::try_from(b).ok())
        .ok_or_else(|| RotationError::Other(bad_reply(&format!("has no {name}"))))
}

/// Sign a rotation with the committed next root's secret key (`aster_root_rotation`, operation
/// `issue`). `seq` is the number of this rotation (at least 1); `namespaces` are the new root's
/// fleet namespaces (one to sixteen); `following_commitment` commits to the root after this one.
/// A refusal (`seq` 0, no namespaces, too many) is [`RotationError::Refused`].
pub fn issue_root_rotation(
    next_root: &SecretKey,
    previous_root: &PublicKey,
    seq: u64,
    following_commitment: &[u8; 32],
    namespaces: &[[u8; 32]],
    issued_at: u64,
    reason: RotationReason,
) -> std::result::Result<String, RotationError> {
    let reply = rotation_call(json!({
        "operation": "issue",
        "signer": next_root.to_hex(),
        "previous_root": previous_root.to_hex(),
        "seq": seq,
        "following_commitment": hex32(following_commitment),
        "namespaces": namespaces.iter().map(hex::encode).collect::<Vec<_>>(),
        "issued_at": issued_at,
        "reason": reason,
    }))?;
    reply["statement"]
        .as_str()
        .map(str::to_owned)
        .ok_or_else(|| RotationError::Other(bad_reply("has no statement")))
}

fn verify_rotation(
    statement: &str,
    state: &RootState,
    now: u64,
    leeway: u64,
    applied: bool,
) -> std::result::Result<RootRotation, RotationError> {
    let reply = rotation_call(json!({
        "operation": "verify",
        "statement": statement,
        "root": hex32(&state.root),
        "next_commitment": hex32(&state.next_commitment),
        "seq": state.seq,
        "now": now,
        "leeway": leeway,
        "applied": applied,
    }))?;
    if reply["verified"].as_bool() != Some(true) {
        return Err(RotationError::Other(bad_reply("did not say verified:true")));
    }
    let number = |name: &str| {
        reply[name]
            .as_u64()
            .ok_or_else(|| RotationError::Other(bad_reply(&format!("has no {name}"))))
    };
    let namespaces = reply["namespaces"]
        .as_array()
        .ok_or_else(|| RotationError::Other(bad_reply("has no namespaces")))?
        .iter()
        .map(|n| hex_field(&json!({ "n": n }), "n"))
        .collect::<std::result::Result<Vec<_>, _>>()?;
    let reason = serde_json::from_value(reply["reason"].clone())
        .map_err(|_| RotationError::Other(bad_reply("has an unknown reason")))?;
    Ok(RootRotation {
        new_root: hex_field(&reply, "root")?,
        previous_root: hex_field(&reply, "previous_root")?,
        next_commitment: hex_field(&reply, "next_commitment")?,
        seq: number("seq")?,
        namespaces,
        issued_at: number("issued_at")?,
        reason,
        statement: reply["statement"]
            .as_str()
            .ok_or_else(|| RotationError::Other(bad_reply("has no statement")))?
            .to_owned(),
    })
}

/// Accept a rotation only if the key matching the pinned commitment signed it, it names the
/// pinned root as `prev` and is exactly the next sequence number (`aster_root_rotation`,
/// operation `verify`). A statement signed by the current root never matches
/// ([`RotationRefusal::UntrustedAnchor`]). `leeway` is the tolerated clock lead in seconds.
/// Verification does not store or advance the pin.
pub fn verify_root_rotation(
    statement: &str,
    current: &RootState,
    now: u64,
    leeway: u64,
) -> std::result::Result<RootRotation, RotationError> {
    verify_rotation(statement, current, now, leeway, false)
}

/// Check that `statement` is the rotation that produced `after`: verified against the state it
/// claims to continue, it must yield exactly `after` (`aster_root_rotation`, operation `verify`
/// with `applied`). A node that applied a rotation out of band uses this to relay its history
/// without trusting the statements.
pub fn verify_applied_rotation(
    statement: &str,
    after: &RootState,
    now: u64,
    leeway: u64,
) -> std::result::Result<RootRotation, RotationError> {
    verify_rotation(statement, after, now, leeway, true)
}
