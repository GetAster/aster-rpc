//! Delegation chains: issuing, parsing without verification, and verifying, kept as three
//! distinct operations behind the library.
//!
//! * [`issue_delegation`] signs a chain (`aster_delegation_issue`).
//! * [`parse_unverified`] checks size and framing and returns the links (`aster_delegation_parse_unverified`).
//!   Its result is an [`UnverifiedChain`]: nothing in it establishes signature validity,
//!   admission or authority, and there is no conversion from it to a [`VerifiedAuthority`].
//! * [`Node::verify_delegation`](crate::Node::verify_delegation) verifies a chain against the
//!   caller's anchors and time and the enrollment's **live** delegate revocations
//!   (`aster_delegation_verify`). Only it returns a [`VerifiedAuthority`].
//!
//! There are no typed grants or a typed chain in this release: the grant of each link is a JSON
//! object in the library's format.

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::abi::generated as abi;
use crate::enrollment::Audience;
use crate::error::{Error, Result};
use crate::id::SecretKey;
use crate::node::Node;

/// The kind of a delegation link.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LinkKind {
    Delegation,
    Enrollment,
    Action,
    Locality,
}

/// A chain to sign. `grant` is the kind's grant as a JSON object in the library's format.
#[derive(Clone, Debug)]
pub struct DelegationRequest {
    pub kind: LinkKind,
    /// The signer's secret seed. For a child link it must be the parent's leaf subject.
    pub signer: SecretKey,
    /// The parent chain's text; `None` signs directly as an anchor.
    pub parent: Option<String>,
    pub subject: [u8; 32],
    pub audience: Audience,
    pub grant: Value,
    pub issued_at: u64,
    pub not_before: Option<u64>,
    pub expires_at: u64,
}

/// A signed chain.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
pub struct IssuedDelegation {
    /// The chain's text (`aster-chain-v1~…`).
    pub chain: String,
    /// Its digest (hex).
    pub digest: String,
}

/// Sign a chain with the library (`aster_delegation_issue`). The library runs the issuance
/// self-checks and refuses a child that exceeds its parent's limits.
pub fn issue_delegation(request: &DelegationRequest) -> Result<IssuedDelegation> {
    let body = json!({
        "kind": request.kind,
        "signer": hex::encode(request.signer.to_bytes()),
        "parent": request.parent,
        "subject": hex::encode(request.subject),
        "audience": request.audience,
        "grant": request.grant,
        "issued_at": request.issued_at,
        "not_before": request.not_before,
        "expires_at": request.expires_at,
    });
    let out =
        abi::delegation_issue(&serde_json::to_vec(&body).map_err(|e| Error::Transport(e.into()))?)?;
    serde_json::from_slice(&out).map_err(|e| Error::Transport(e.into()))
}

/// What parsing a chain without verifying it reports: framing only. **Not** evidence of a
/// valid signature, an admission or any authority.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UnverifiedChain {
    pub chain: String,
    pub digest: String,
    /// The compact JWT of each link, leaf first.
    pub links: Vec<String>,
    /// The extracted locality chain's text, if the chain carries one.
    pub locality: Option<String>,
}

/// Check a chain's size and framing (`aster_delegation_parse_unverified`).
pub fn parse_unverified(chain: &str) -> Result<UnverifiedChain> {
    let out = abi::delegation_parse_unverified(
        &serde_json::to_vec(&json!({ "chain": chain })).map_err(|e| Error::Transport(e.into()))?,
    )?;
    let v: Value = serde_json::from_slice(&out).map_err(|e| Error::Transport(e.into()))?;
    // The reply names itself `verified:false`; a reply that says otherwise is not trusted.
    if v["verified"].as_bool() != Some(false) {
        return Err(Error::Transport(anyhow::anyhow!(
            "the library's parse reply did not say verified:false"
        )));
    }
    let text = |k: &str| v[k].as_str().unwrap_or_default().to_owned();
    Ok(UnverifiedChain {
        chain: text("chain"),
        digest: text("digest"),
        links: v["links"]
            .as_array()
            .map(|a| {
                a.iter()
                    .filter_map(|l| l.as_str().map(str::to_owned))
                    .collect()
            })
            .unwrap_or_default(),
        locality: v["locality"].as_str().map(str::to_owned),
    })
}

/// What to verify a chain against. The caller chooses the trusted anchors, the trusted time and
/// the restrictions it implements.
#[derive(Clone, Debug)]
pub struct VerifyRequest {
    pub chain: String,
    /// `Action`, `Enrollment` or `Locality`.
    pub kind: LinkKind,
    /// The authenticated actor's public key.
    pub subject: [u8; 32],
    /// The trusted anchors (public keys); must not be empty. For an action on behalf of a
    /// principal, exactly that principal.
    pub anchors: Vec<[u8; 32]>,
    pub audience: String,
    /// Trusted UTC seconds.
    pub now: u64,
    /// The mandatory restrictions the caller enforces.
    pub supported_restrictions: Vec<String>,
}

/// The result of runtime verification: a snapshot, not a durable permission. Recheck live
/// admission and revocations when later authorizing work.
#[derive(Clone, Debug, PartialEq, Deserialize)]
pub struct VerifiedAuthority {
    pub anchor: String,
    /// The issuers, leaf first.
    pub issuers: Vec<String>,
    pub subject: String,
    pub audience: Value,
    pub kind: LinkKind,
    /// The grant of the verified kind, as the ABI reports it.
    pub claims: Value,
    pub mandatory: Vec<String>,
    pub issued_at: u64,
    pub not_before: Option<u64>,
    /// The earliest expiry in the chain.
    pub not_after: u64,
    pub jtis: Vec<String>,
    pub digest: String,
}

impl Node {
    /// Verify a delegation chain against explicit anchors and the enrollment's **live** delegate
    /// revocations (`aster_delegation_verify`). Needs a node started with `[trust]` /
    /// `[enrollment]` (`InvalidArgument` otherwise). A chain the library rejects (bad
    /// signature, expiry, revoked delegate, wrong anchor, an unsupported mandatory restriction)
    /// is an error, never a lesser result.
    pub fn verify_delegation(&self, request: &VerifyRequest) -> Result<VerifiedAuthority> {
        let Some(enrollment) = &self.inner.enrollment else {
            return Err(Error::InvalidArgument(
                "verify_delegation needs a node with enrollment ([trust] / [enrollment])".into(),
            ));
        };
        let body = json!({
            "chain": request.chain,
            "kind": request.kind,
            "subject": hex::encode(request.subject),
            "anchors": request.anchors.iter().map(hex::encode).collect::<Vec<_>>(),
            "audience": request.audience,
            "now": request.now,
            "supported_restrictions": request.supported_restrictions,
        });
        let out = enrollment.delegation_verify(
            &serde_json::to_vec(&body).map_err(|e| Error::Transport(e.into()))?,
        )?;
        let v: Value = serde_json::from_slice(&out).map_err(|e| Error::Transport(e.into()))?;
        if v["verified"].as_bool() != Some(true) {
            return Err(Error::Transport(anyhow::anyhow!(
                "the library's verify reply did not say verified:true"
            )));
        }
        serde_json::from_value(v).map_err(|e| Error::Transport(e.into()))
    }
}
