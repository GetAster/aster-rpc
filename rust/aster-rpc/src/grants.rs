//! Sealed namespace grants: per-recipient capability distribution over a replicated document.
//!
//! A root seals a [`NamespaceCapability`] to exactly one node ([`seal_namespace_grant`]), frames
//! the envelope in a [`GrantRecord`] and writes it at [`grant_key`]; the recipient reads the
//! record, decodes it and opens it with its identity secret ([`open_namespace_grant`]). A
//! [`GrantContext`] binds the application label, granter, recipient, resource, document path and
//! role into the sealed bytes, so a grant cannot be replayed at another node, resource, role or
//! path: opening needs an identical context.
//!
//! The seal, the open, the record framing and the key run in the library
//! (`aster_namespace_grant_seal`, `aster_grant_open`, `aster_namespace_capability_*`,
//! `aster_grant_record_*`, `aster_grant_key`); the names and shapes are the native facade's
//! (`aster::grants`). HPKE Base gives confidentiality, not sender authenticity: authenticity
//! comes from reading the record with [`RootRecordReader`](crate::RootRecordReader) (the root's
//! author, in the pinned namespace) and ignoring every other author.
//!
//! Revoke by writing [`GrantRecord::revoked`] at the key, never by deleting it: an absent key is
//! ambiguous with "not synced yet".
//!
//! Not in this release: the raw (non-namespace) seal and open, the explicit-recipient-key forms
//! and the reconcile decision (`aster_grant_reconcile`); a caller decodes the record and matches
//! on [`GrantRecord::state`] itself.

use std::fmt;

use aster_sys as sys;

use crate::abi::core::{bytes_of, Status};
use crate::abi::generated as abi;
use crate::error::{Error, Result};
use crate::id::{NamespaceId, NamespaceSecret, NodeId, SecretKey};

/// Everything a sealed grant is bound to. Sealing and opening must use an identical context: any
/// mismatch (recipient, resource, role, doc path, granter, app) makes the open fail.
#[derive(Clone, Debug)]
pub struct GrantContext<'a> {
    /// Versioned application label, e.g. `"portal-sync/tree-grant/v1"`.
    pub app: &'a str,
    /// The sealing authority's node id.
    pub granter: &'a NodeId,
    /// The one node the grant is addressed to; also the key it is sealed to.
    pub recipient: &'a NodeId,
    /// What the sealed capability unlocks: opaque bytes the caller chooses, not interpreted.
    pub resource: &'a [u8],
    /// The exact doc key the grant record is written at.
    pub path: &'a str,
    /// Grant role, `"read"` or `"write"` for a namespace capability (free-form otherwise).
    pub role: &'a str,
}

impl GrantContext<'_> {
    fn to_abi(&self) -> sys::aster_grant_context_t {
        sys::aster_grant_context_t {
            struct_size: std::mem::size_of::<sys::aster_grant_context_t>() as u32,
            reserved: 0,
            app: bytes_of(self.app.as_bytes()),
            granter: bytes_of(self.granter.as_str().as_bytes()),
            recipient: bytes_of(self.recipient.as_str().as_bytes()),
            resource: bytes_of(self.resource),
            path: bytes_of(self.path.as_bytes()),
            role: bytes_of(self.role.as_bytes()),
        }
    }

    /// The canonical associated data the library binds: the domain label and every field,
    /// length-prefixed (`aster_grant_context_aad`).
    pub fn aad(&self) -> Result<Vec<u8>> {
        Ok(abi::grant_context_aad(&self.to_abi())?)
    }
}

/// The access a sealed namespace grant carries: `Read` the public id, `Write` the secret (the
/// id derives from it).
#[derive(Clone)]
pub enum NamespaceCapability {
    /// Read access: the public namespace id.
    Read(NamespaceId),
    /// Write access: the namespace secret.
    Write(NamespaceSecret),
}

impl NamespaceCapability {
    /// A read capability.
    pub fn read(id: NamespaceId) -> Self {
        Self::Read(id)
    }

    /// A write capability.
    pub fn write(secret: NamespaceSecret) -> Self {
        Self::Write(secret)
    }

    /// The public namespace id (derived from the secret for a write capability).
    pub fn namespace_id(&self) -> NamespaceId {
        match self {
            Self::Read(id) => *id,
            Self::Write(secret) => secret.id(),
        }
    }

    /// Whether the capability includes write authority.
    pub fn can_write(&self) -> bool {
        matches!(self, Self::Write(_))
    }

    /// The capability's Fory encoding (`aster_namespace_capability_encode`).
    pub fn encode_fory(&self) -> Result<Vec<u8>> {
        let (access, key) = self.parts();
        Ok(abi::namespace_capability_encode(access, &key)?)
    }

    /// Decode the Fory encoding (`aster_namespace_capability_decode`).
    pub fn decode_fory(bytes: &[u8]) -> Result<Self> {
        let (access, key) = abi::namespace_capability_decode(bytes)?;
        Self::from_parts(access, key)
    }

    /// The ABI's `(aster_local_access_t, 32 bytes)` form.
    fn parts(&self) -> (u32, [u8; 32]) {
        match self {
            Self::Read(id) => (sys::ASTER_LOCAL_ACCESS_READ, id.to_bytes()),
            Self::Write(secret) => (sys::ASTER_LOCAL_ACCESS_WRITE, secret.to_bytes()),
        }
    }

    fn from_parts(access: u32, key: [u8; 32]) -> Result<Self> {
        match access {
            a if a == sys::ASTER_LOCAL_ACCESS_READ => Ok(Self::Read(NamespaceId::from_bytes(key))),
            a if a == sys::ASTER_LOCAL_ACCESS_WRITE => {
                Ok(Self::Write(NamespaceSecret::from_bytes(key)))
            }
            other => Err(Error::InvalidArgument(format!(
                "unknown namespace access {other}"
            ))),
        }
    }
}

impl fmt::Debug for NamespaceCapability {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Read(_) => f.write_str("NamespaceCapability::Read(<redacted>)"),
            Self::Write(_) => f.write_str("NamespaceCapability::Write(<redacted>)"),
        }
    }
}

/// The role to capability rule, asked of the library (`aster_grant_check_role`, the native
/// `check_grant_role`): role `read` requires a read capability, `write` a write one, any other
/// role passes. The library reports a mismatch as `VERIFICATION_FAILED`; the facade reports it as
/// [`Error::InvalidArgument`], so that is what it becomes here, with the library's text. Any
/// other failure keeps its own mapping.
fn check_role(role: &str, capability: &NamespaceCapability) -> Result<()> {
    match abi::grant_check_role(role.as_bytes(), capability.can_write().into()) {
        Ok(()) => Ok(()),
        Err(e) if e.status == Status::VerificationFailed => Err(Error::InvalidArgument(e.message)),
        Err(e) => Err(e.into()),
    }
}

/// Seal a [`NamespaceCapability`] to `ctx.recipient`'s identity-derived key
/// (`aster_namespace_grant_seal`). Returns the envelope to embed in a [`GrantRecord`]. A role
/// that does not match the capability is [`Error::InvalidArgument`], before anything is sealed.
pub fn seal_namespace_grant(
    ctx: &GrantContext<'_>,
    capability: &NamespaceCapability,
) -> Result<Vec<u8>> {
    check_role(ctx.role, capability)?;
    let (access, key) = capability.parts();
    Ok(abi::namespace_grant_seal(&ctx.to_abi(), access, &key)?)
}

/// Open a grant envelope with the recipient's identity secret under the same context
/// (`aster_grant_open`), decode the capability and re-check the role rule on it.
///
/// Two refusals stay apart, as the facade keeps them: an envelope that does not open (corrupt,
/// another context, another key) is an [`Error::Transport`] whose source is the library's
/// `VERIFICATION_FAILED` ([`Error::abi_failure`]); a capability that opens but does not match
/// `ctx.role` is [`Error::InvalidArgument`].
pub fn open_namespace_grant(
    identity_secret: &SecretKey,
    ctx: &GrantContext<'_>,
    envelope: &[u8],
) -> Result<NamespaceCapability> {
    let plaintext = abi::grant_open(&identity_secret.to_bytes(), &ctx.to_abi(), envelope)?;
    let capability = NamespaceCapability::decode_fory(&plaintext)?;
    check_role(ctx.role, &capability)?;
    Ok(capability)
}

/// The conventional doc key of a grant record: `<prefix>/grants/<recipient>`, a trailing `/` of
/// `prefix` trimmed (`aster_grant_key`). An address, public by design, not key material.
pub fn grant_key(prefix: &str, recipient: &NodeId) -> Result<String> {
    let key = abi::grant_key(prefix.as_bytes(), recipient.as_str().as_bytes())?;
    String::from_utf8(key).map_err(|e| Error::Transport(e.into()))
}

/// Which state a [`GrantRecord`] is in. Revocation is this value, never a deleted key.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GrantState {
    /// In force: the record carries the sealed envelope.
    Active,
    /// Withdrawn: the envelope is empty and the reason says why.
    Revoked,
}

/// The plaintext framing a sealed envelope is published in (Fory, `aster.grants.GrantRecord`).
/// It carries what a recipient must know before opening: the state and which context template
/// the envelope was sealed under. Decoding verifies nothing and opens nothing.
#[derive(Clone, PartialEq, Eq)]
pub struct GrantRecord {
    /// Active or revoked.
    pub state: GrantState,
    /// Which context template the envelope was sealed under. Read it before opening to build the
    /// context; never trial-decrypt. Always 1 on a revoked record.
    pub context_version: i32,
    /// The grant role, kept on a revoked record for display.
    pub role: String,
    /// The sealed envelope; empty when revoked.
    pub envelope: Vec<u8>,
    /// The revocation reason; empty when active.
    pub reason: String,
}

impl GrantRecord {
    /// An active record around `envelope` (the output of [`seal_namespace_grant`]).
    pub fn active(role: impl Into<String>, context_version: i32, envelope: Vec<u8>) -> Self {
        Self {
            state: GrantState::Active,
            context_version,
            role: role.into(),
            envelope,
            reason: String::new(),
        }
    }

    /// A revocation record, to be written at the grant key in place of the active one.
    pub fn revoked(role: impl Into<String>, reason: impl Into<String>) -> Self {
        Self {
            state: GrantState::Revoked,
            context_version: 1,
            role: role.into(),
            envelope: Vec::new(),
            reason: reason.into(),
        }
    }

    /// Whether the record grants authority.
    pub fn is_active(&self) -> bool {
        self.state == GrantState::Active
    }

    /// The Fory encoding (`aster_grant_record_encode`). An active record needs a non-empty
    /// envelope and no reason, a revoked one no envelope; the library refuses anything else.
    pub fn encode(&self) -> Result<Vec<u8>> {
        let record = sys::aster_grant_record_t {
            struct_size: std::mem::size_of::<sys::aster_grant_record_t>() as u32,
            state: match self.state {
                GrantState::Active => sys::ASTER_GRANT_STATE_ACTIVE,
                GrantState::Revoked => sys::ASTER_GRANT_STATE_REVOKED,
            },
            context_version: self.context_version,
            reserved: 0,
            role: bytes_of(self.role.as_bytes()),
            envelope: bytes_of(&self.envelope),
            reason: bytes_of(self.reason.as_bytes()),
            storage: std::ptr::null_mut(),
        };
        Ok(abi::grant_record_encode(&record)?)
    }

    /// Decode Fory record bytes (`aster_grant_record_decode`). A malformed record (a bad version
    /// or state, an active record without an envelope, a revoked one with one) is
    /// [`Error::InvalidArgument`].
    pub fn decode(bytes: &[u8]) -> Result<Self> {
        let decoded = abi::grant_record_decode(bytes)?;
        let state = match decoded.state {
            s if s == sys::ASTER_GRANT_STATE_ACTIVE => GrantState::Active,
            s if s == sys::ASTER_GRANT_STATE_REVOKED => GrantState::Revoked,
            other => {
                return Err(Error::InvalidArgument(format!(
                    "unknown grant record state {other}"
                )))
            }
        };
        let text = |bytes: &[u8]| {
            String::from_utf8(bytes.to_vec()).map_err(|e| Error::Transport(e.into()))
        };
        Ok(Self {
            state,
            context_version: decoded.context_version,
            role: text(decoded.bytes(|r| r.role))?,
            envelope: decoded.bytes(|r| r.envelope).to_vec(),
            reason: text(decoded.bytes(|r| r.reason))?,
        })
    }
}

impl fmt::Debug for GrantRecord {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("GrantRecord")
            .field("state", &self.state)
            .field("context_version", &self.context_version)
            .field("role", &self.role)
            .field("envelope", &format_args!("<{} bytes>", self.envelope.len()))
            .field("reason", &self.reason)
            .finish()
    }
}
