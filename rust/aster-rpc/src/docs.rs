//! Document access: [`Docs`] (from [`Node::docs`](crate::Node::docs)) and
//! [`Doc`], owned and cheap to clone, keeping their node and runtime alive.
//!
//! This release offers: create, open by namespace, open-or-import a writable or a read-only namespace, join by
//! ticket, the default author, durable exact-author writes, exact reads, tombstone-aware
//! existence, prefix delete, the exact entry's metadata, bounded local content reads by hash,
//! read-ticket sharing (with and without addresses), continuous [`start_sync`](Doc::start_sync),
//! bounded [`sync_with_timeout`](Doc::sync_with_timeout), [`leave`](Doc::leave), and the
//! authority reports behind read-only checks. [`RootRecordReader`] composes exact metadata and
//! complete local content.
//!
//! It does not include a subscription stream, queries other than the exact entry, download policy,
//! allowed writers, role-swap shutdown and retirement, blobs and gossip.
//!
//! The four read results stay distinct: an absent entry is `Ok(None)`; synced
//! metadata whose content has not arrived is [`Error::ContentPending`]; a tombstone is absent to
//! [`get_exact`](Doc::get_exact) and present to [`entry_exists`](Doc::entry_exists); a namespace
//! the node does not hold is `Ok(None)` from [`Docs::open`] and an error from
//! [`Docs::authority_report`].
//!
//! # Notes
//!
//! * [`Docs::import_author`] and [`Docs::set_default_author`] import an author and set the
//!   default author. An imported author is **persisted** in the node's Docs store, so a
//!   persistent node keeps its secret on disk. To publish as the root, hold the root's author in
//!   memory instead: [`Docs::open_root_author`] and [`Doc::set_bytes_durable_as_root_author`]
//!   sign through the durable insert without the secret ever reaching the store.
//!   [`Docs::delete_author`] exists only to migrate an older store that already holds such a copy;
//!   it commits the removal before it returns but does not sanitize freed pages, filesystem
//!   history or backups, so rotate a key whose exposure is suspected.
//! * [`NamespaceSecret`] overwrites its bytes when dropped.
//! * A malformed content hash is [`Error::InvalidArgument`].
//! * Iroh's own document, store and endpoint types are not exposed.

use std::fmt;
use std::sync::Arc;
use std::time::Duration;

use aster_sys as sys;

use crate::abi::core::{Error as AbiError, Operation, Status};
use crate::abi::generated::Doc as AbiDoc;
use crate::bridge::reactor::Completion;
use crate::error::{translate, Context, Error, Result};
use crate::id::{AuthorId, Hash, NamespaceId, NamespaceSecret, NodeId, SecretKey};
use crate::node::Node;

/// Read or write share capability.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ShareMode {
    /// Recipients can read.
    Read,
    /// Recipients can read and write.
    Write,
}

impl ShareMode {
    /// `aster_doc_share_mode_t`.
    fn abi(self) -> u32 {
        match self {
            ShareMode::Read => sys::ASTER_DOC_SHARE_READ,
            ShareMode::Write => sys::ASTER_DOC_SHARE_WRITE,
        }
    }
}

/// Metadata for a single document entry.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DocEntry {
    /// Who wrote the entry.
    pub author: AuthorId,
    /// The entry key.
    pub key: Vec<u8>,
    /// The content hash of the value.
    pub content_hash: Hash,
    /// The value length in bytes.
    pub content_len: u64,
    /// Write timestamp (microseconds since epoch).
    pub timestamp: u64,
}

/// Where a pending entry's content download stands.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DownloadStatus {
    /// Waiting to start.
    Queued,
    /// Bytes are arriving.
    Downloading,
    /// No provider is scheduled.
    NoProvider,
    /// Only emitted by a content watch, never by a pending error.
    Complete,
}

impl fmt::Display for DownloadStatus {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Queued => "queued",
            Self::Downloading => "downloading",
            Self::NoProvider => "no_provider",
            Self::Complete => "complete",
        })
    }
}

/// A replicated entry exists, but its value is not complete locally.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ContentPending {
    /// The value's content hash.
    pub hash: String,
    /// The value's length.
    pub content_len: u64,
    /// How many bytes are local.
    pub bytes_local: u64,
    /// The download's state.
    pub status: DownloadStatus,
}

impl fmt::Display for ContentPending {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "content pending: {} ({}/{} bytes, {})",
            self.hash, self.bytes_local, self.content_len, self.status
        )
    }
}

impl std::error::Error for ContentPending {}

impl ContentPending {
    /// The library's 52-byte content-progress payload (version 1): version, status, two zero bytes, the
    /// 32-byte hash, the content length and the local bytes (both u64 LE).
    fn decode(payload: &[u8]) -> Result<Self> {
        let bad = || {
            Error::Transport(anyhow::anyhow!(
                "document content progress: invalid payload"
            ))
        };
        if payload.len() != 52
            || payload[0] != 1
            || payload[1] > 3
            || payload[2] != 0
            || payload[3] != 0
        {
            return Err(bad());
        }
        let status = [
            DownloadStatus::Complete,
            DownloadStatus::Queued,
            DownloadStatus::Downloading,
            DownloadStatus::NoProvider,
        ][payload[1] as usize];
        let le = |range: std::ops::Range<usize>| {
            u64::from_le_bytes(payload[range].try_into().expect("an 8-byte range"))
        };
        Ok(ContentPending {
            hash: hex::encode(&payload[4..36]),
            content_len: le(36..44),
            bytes_local: le(44..52),
            status,
        })
    }
}

/// What access a namespace grants this node locally.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LocalAccess {
    /// This node can write to the namespace.
    Write,
    /// This node can read it and nothing more.
    Read,
}

impl LocalAccess {
    /// `aster_local_access_t`.
    fn abi(self) -> u32 {
        match self {
            LocalAccess::Write => sys::ASTER_LOCAL_ACCESS_WRITE,
            LocalAccess::Read => sys::ASTER_LOCAL_ACCESS_READ,
        }
    }

    fn from_abi(value: u32) -> Result<Self> {
        match value {
            sys::ASTER_LOCAL_ACCESS_WRITE => Ok(LocalAccess::Write),
            sys::ASTER_LOCAL_ACCESS_READ => Ok(LocalAccess::Read),
            other => Err(Error::Transport(anyhow::anyhow!(
                "authority report: unknown access {other}"
            ))),
        }
    }
}

/// A stable, opaque correlation value over `(namespace, stored access)`: BLAKE3 over a domain
/// separator, the namespace id and one access byte. Correlation, not evidence: it covers no
/// secret material.
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct AuthorityFingerprint([u8; 32]);

impl AuthorityFingerprint {
    /// Fingerprint a namespace and access pair, so a caller can compare it with a report's.
    ///
    /// # Panics
    ///
    /// If the Aster library cannot be used: it was not found, or its ABI or struct layouts
    /// differ from the ones this crate was built for. The message says which.
    pub fn of(namespace: NamespaceId, access: LocalAccess) -> Self {
        let hex = namespace.to_hex();
        Self(crate::abi::core::infallible(
            crate::abi::generated::doc_authority_fingerprint(hex.as_bytes(), access.abi()),
            "aster_doc_authority_fingerprint",
        ))
    }

    /// The 32 bytes.
    pub fn as_bytes(&self) -> &[u8; 32] {
        &self.0
    }

    /// The 64-character hex form.
    pub fn to_hex(&self) -> String {
        hex::encode(self.0)
    }
}

impl fmt::Debug for AuthorityFingerprint {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "AuthorityFingerprint({})", self.to_hex())
    }
}

/// What this node actually holds over a namespace, read back from the store, never what was
/// requested.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AuthorityReport {
    namespace: NamespaceId,
    access: LocalAccess,
    fingerprint: AuthorityFingerprint,
}

impl AuthorityReport {
    /// The namespace this report is about. From [`Doc::authority_report`] it is the open
    /// document's own; from [`Docs::authority_report`] the namespace the caller named.
    pub fn namespace(&self) -> NamespaceId {
        self.namespace
    }

    /// The access **stored** for it.
    pub fn access(&self) -> LocalAccess {
        self.access
    }

    /// This report's correlation fingerprint.
    pub fn fingerprint(&self) -> AuthorityFingerprint {
        self.fingerprint
    }

    /// `ASTER_EVENT_DOC_AUTHORITY_REPORT`: `flags` = access, payload = namespace id (32) and
    /// fingerprint (32).
    fn decode(completion: &Completion) -> Result<Self> {
        let payload = &completion.data;
        if payload.len() != 64 {
            return Err(Error::Transport(anyhow::anyhow!(
                "authority report: payload is {} bytes, not 64",
                payload.len()
            )));
        }
        Ok(Self {
            namespace: NamespaceId(payload[..32].try_into().expect("32 bytes")),
            access: LocalAccess::from_abi(completion.flags)?,
            fingerprint: AuthorityFingerprint(payload[32..].try_into().expect("32 bytes")),
        })
    }
}

/// A handle to a node's document store. Cheap to clone.
#[derive(Clone)]
pub struct Docs {
    node: Node,
}

impl Node {
    /// Document sync client.
    pub fn docs(&self) -> Docs {
        Docs { node: self.clone() }
    }
}

/// The ROOT's Docs author, held in native memory for one publisher session (never stored in the
/// node's Docs store). Opened with [`Docs::open_root_author`], checked against the pinned root;
/// the secret is released when the last clone is dropped. A write in flight keeps its own
/// reference and finishes. It belongs to the node it was opened on, and so does any document it
/// signs into.
#[derive(Clone)]
pub struct RootAuthor {
    inner: Arc<RootAuthorInner>,
}

struct RootAuthorInner {
    // Field order is drop order: the handle (and the secret) go before the node.
    author: crate::abi::generated::RootAuthor,
    node: Node,
}

impl fmt::Debug for RootAuthor {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("RootAuthor").finish_non_exhaustive()
    }
}

impl RootAuthor {
    pub(crate) fn raw_handle(&self) -> u64 {
        self.inner.author.raw()
    }
    pub(crate) fn runtime_id(&self) -> u64 {
        self.inner.node.inner.rt.id()
    }
}

/// The author id the library reports (64 hex characters), as text.
fn author_of(completion: Completion) -> Result<AuthorId> {
    String::from_utf8(completion.data)
        .map(AuthorId::from_hex)
        .map_err(|e| Error::Transport(anyhow::anyhow!("author id is not text: {e}")))
}

impl Docs {
    /// An operation of the node's library runtime, its terminal event of kind `ok`.
    async fn node_op(
        &self,
        start: impl FnOnce(
            &crate::abi::generated::Node,
            u64,
        ) -> std::result::Result<Operation, AbiError>,
        ok: u32,
    ) -> Result<Completion> {
        let node = &self.node.inner.node;
        self.node
            .inner
            .rt
            .operation(
                |_runtime, user_data| start(node, user_data),
                ok,
                None,
                Context::Other,
            )
            .await
    }

    async fn doc_op(
        &self,
        start: impl FnOnce(
            &crate::abi::generated::Node,
            u64,
        ) -> std::result::Result<Operation, AbiError>,
        ok: u32,
    ) -> Result<Option<Doc>> {
        let node = &self.node.inner.node;
        issue_doc(&self.node, |user_data| start(node, user_data), ok).await
    }

    /// Create a new document with a fresh random namespace.
    pub async fn create(&self) -> Result<Doc> {
        self.doc_op(
            |node, user_data| node.docs_create(user_data),
            sys::ASTER_EVENT_DOC_CREATED,
        )
        .await?
        .ok_or_else(|| Error::Transport(anyhow::anyhow!("create: the library issued no document")))
    }

    /// The node-wide default author. Aster sets it to the node's own identity key, so it
    /// **equals the node id**. Restart-stable when the node keeps the same secret.
    pub async fn default_author(&self) -> Result<AuthorId> {
        author_of(
            self.node_op(
                |node, user_data| node.docs_default_author(user_data),
                sys::ASTER_EVENT_AUTHOR_CREATED,
            )
            .await?,
        )
    }

    /// Import a persistent author from its 32-byte secret; returns its id
    /// (`aster_docs_import_author`). SDK-only: see the module's differences.
    pub async fn import_author(&self, secret: &SecretKey) -> Result<AuthorId> {
        let bytes = secret.to_bytes();
        author_of(
            self.node_op(
                |node, user_data| node.docs_import_author(&bytes, user_data),
                sys::ASTER_EVENT_AUTHOR_CREATED,
            )
            .await?,
        )
    }

    /// Hold the root's author secret in native memory for one publisher session
    /// (`aster_docs_root_author_open`): it is checked against `pinned_root` (a secret that does
    /// not derive it is `InvalidArgument`) and never written to the node's Docs store, so a
    /// persistent store keeps the signed entries and their content but not the signing key. Sign
    /// with [`Doc::set_bytes_durable_as_root_author`], or hand it to
    /// [`Node::promote_first_registrations`].
    pub fn open_root_author(
        &self,
        secret: &SecretKey,
        pinned_root: &crate::id::PublicKey,
    ) -> Result<RootAuthor> {
        let bytes = secret.to_bytes();
        let root = pinned_root.to_hex();
        let author = self
            .node
            .inner
            .node
            .docs_root_author_open(&bytes, root.as_bytes())
            .map_err(|e| translate(e, Context::Other))?;
        Ok(RootAuthor {
            inner: Arc::new(RootAuthorInner {
                author,
                node: self.node.clone(),
            }),
        })
    }

    /// Remove an author's row from the node's Docs store (`aster_docs_delete_author`), to migrate
    /// an older store that holds a copy of the root author imported with
    /// [`Docs::import_author`]. It returns once the removal is committed to the store. The
    /// removal is logical: it does not sanitize freed database pages (the secret may remain in
    /// `docs.redb` free pages until overwritten), filesystem history, or backups and snapshots.
    /// If exposure of a key is suspected, rotate the key and handle the media separately; this
    /// call is not that assurance. The node's default author is refused. The call blocks in the
    /// library, so it runs on the SDK's pool.
    pub async fn delete_author(&self, author: &AuthorId) -> Result<()> {
        let id = author.as_str().as_bytes().to_vec();
        let node = self.node.clone();
        self.node
            .inner
            .rt
            .blocking(
                crate::bridge::pool::Spec::io(0),
                Context::Other,
                move || node.inner.node.docs_delete_author(&id),
            )
            .await
    }

    /// Select an imported author as the persistent node-wide default
    /// (`aster_docs_set_default_author`). SDK-only: see the module's differences.
    pub async fn set_default_author(&self, author: &AuthorId) -> Result<()> {
        let id = author.as_str().as_bytes().to_vec();
        self.node_op(
            |node, user_data| node.docs_set_default_author(&id, user_data),
            sys::ASTER_EVENT_UNIT_RESULT,
        )
        .await
        .map(|_| ())
    }

    /// Reopen a namespace already present in the local replica. Returns `None` if it isn't
    /// present (use an `open_or_import_*` method to bootstrap one).
    pub async fn open(&self, id: NamespaceId) -> Result<Option<Doc>> {
        let hex = id.to_hex();
        self.doc_op(
            |node, user_data| node.docs_open(hex.as_bytes(), user_data),
            sys::ASTER_EVENT_DOC_OPENED,
        )
        .await
    }

    /// Open-or-import a **writable** namespace from a deterministic 32-byte secret.
    /// Idempotent; upgrades a prior read-only import to write. The resulting `doc.id()` equals
    /// `secret.id()`.
    pub async fn open_or_import_write_namespace(&self, secret: NamespaceSecret) -> Result<Doc> {
        let bytes = secret.to_bytes();
        self.doc_op(
            |node, user_data| node.docs_import_write_namespace(&bytes, user_data),
            sys::ASTER_EVENT_DOC_OPENED,
        )
        .await?
        .ok_or_else(|| Error::DocNotFound(secret.id().to_hex()))
    }

    /// Open-or-import a **read-only** namespace from its public id. Idempotent; never
    /// downgrades an existing write capability.
    pub async fn open_or_import_read_namespace(&self, id: NamespaceId) -> Result<Doc> {
        let hex = id.to_hex();
        self.doc_op(
            |node, user_data| node.docs_import_read_namespace(hex.as_bytes(), user_data),
            sys::ASTER_EVENT_DOC_OPENED,
        )
        .await?
        .ok_or_else(|| Error::DocNotFound(id.to_hex()))
    }

    /// Join a document from a ticket string.
    pub async fn join(&self, ticket: impl Into<String>) -> Result<Doc> {
        let ticket = ticket.into();
        self.doc_op(
            |node, user_data| node.docs_join(ticket.as_bytes(), user_data),
            sys::ASTER_EVENT_DOC_JOINED,
        )
        .await?
        .ok_or_else(|| Error::DocNotFound(ticket))
    }

    /// Report the authority this node holds over the namespace `id` **names**, read back from
    /// the local store after any import or merge. Keyed by the argument, not by an open
    /// document: a caller gating on a specific open document wants [`Doc::authority_report`].
    ///
    /// Errors if the namespace is not in the local store: "cannot prove" never arrives in the
    /// shape of "proved read-only".
    pub async fn authority_report(&self, id: NamespaceId) -> Result<AuthorityReport> {
        let hex = id.to_hex();
        let completion = self
            .node_op(
                |node, user_data| node.docs_authority_report(hex.as_bytes(), user_data),
                sys::ASTER_EVENT_DOC_AUTHORITY_REPORT,
            )
            .await?;
        AuthorityReport::decode(&completion)
    }
}

/// An operation of `node`'s runtime that issues a document handle (`ok`), released if the
/// future is dropped before its completion is read. `Ok(None)` for the library's "not present"
/// (`NOT_FOUND` with handle zero), which only `aster_docs_open` and the policy document report.
pub(crate) async fn issue_doc(
    node: &Node,
    start: impl FnOnce(u64) -> std::result::Result<Operation, AbiError>,
    ok: u32,
) -> Result<Option<Doc>> {
    let rt = &node.inner.rt;
    let core = rt.core().clone();
    let cleanup: Box<dyn FnOnce(Completion) + Send> = Box::new(move |c| {
        if c.kind == ok && c.status == 0 && c.handle != 0 {
            drop(AbiDoc::from_raw(core, c.handle));
        }
    });
    let completion = rt
        .operation_raw(
            |_runtime, user_data| start(user_data),
            Some(cleanup),
            Context::Other,
        )
        .await?;
    if completion.kind == ok
        && Status::from_raw(completion.status as i32) == Status::NotFound
        && completion.handle == 0
    {
        return Ok(None);
    }
    let completion = completion
        .into_result(ok, Context::Other)
        .map_err(|e| closed_if_unknown(rt, e))?;
    Ok(Some(Doc::adopt(node, completion.handle)))
}

/// What an exact read's terminal event means: absent (`NOT_FOUND`, which is also what a deletion
/// tombstone reports), pending content (`CONTENT_PENDING`, the payload carrying progress), the
/// value, or a failure.
fn read_exact_result(completion: Completion) -> Result<Option<Vec<u8>>> {
    if completion.kind == sys::ASTER_EVENT_DOC_GET {
        match Status::from_raw(completion.status as i32) {
            Status::NotFound => return Ok(None),
            Status::ContentPending => {
                return Err(Error::ContentPending(ContentPending::decode(
                    &completion.data,
                )?))
            }
            _ => {}
        }
    }
    completion
        .into_result(sys::ASTER_EVENT_DOC_GET, Context::Other)
        .map(|c| Some(c.data))
}

/// `e`, or the close's outcome when the runtime is closing and `e` is the library saying it no
/// longer knows the runtime (the same rule as `Rt::operation`).
fn closed_if_unknown(rt: &crate::bridge::rt::Rt, e: Error) -> Error {
    let unknown = e.abi_failure().is_some_and(|f| {
        matches!(
            Status::from_raw(f.raw),
            Status::NotFound | Status::AlreadyClosed
        )
    });
    if unknown && rt.is_closing() {
        crate::error::runtime_closed()
    } else {
        e
    }
}

/// A single document. Cheap to clone; every clone shares one library handle, which is released
/// when the last clone is dropped. It keeps its node, and so its runtime, alive.
#[derive(Clone)]
pub struct Doc {
    inner: Arc<DocInner>,
}

struct DocInner {
    // Field order is drop order: the handle goes before the node it belongs to.
    doc: AbiDoc,
    node: Node,
}

impl Doc {
    fn adopt(node: &Node, handle: u64) -> Doc {
        Doc {
            inner: Arc::new(DocInner {
                doc: AbiDoc::from_raw(node.inner.rt.core().clone(), handle),
                node: node.clone(),
            }),
        }
    }

    /// The id of the library runtime this document lives in (documents of one node share it).
    pub(crate) fn runtime_id(&self) -> u64 {
        self.inner.node.inner.rt.id()
    }

    /// The library's handle number, for a request the library reads by handle
    /// (`aster_enrollment_policy_inspect`). Valid while any clone of this document lives.
    pub(crate) fn raw_handle(&self) -> u64 {
        self.inner.doc.raw()
    }

    async fn op(
        &self,
        start: impl FnOnce(&AbiDoc, u64) -> std::result::Result<Operation, AbiError>,
        ok: u32,
    ) -> Result<Completion> {
        let doc = &self.inner.doc;
        self.inner
            .node
            .inner
            .rt
            .operation(
                |_runtime, user_data| start(doc, user_data),
                ok,
                None,
                Context::Other,
            )
            .await
    }

    async fn op_raw(
        &self,
        start: impl FnOnce(&AbiDoc, u64) -> std::result::Result<Operation, AbiError>,
    ) -> Result<Completion> {
        let doc = &self.inner.doc;
        self.inner
            .node
            .inner
            .rt
            .operation_raw(
                |_runtime, user_data| start(doc, user_data),
                None,
                Context::Other,
            )
            .await
    }

    /// This document's namespace id.
    pub fn id(&self) -> Result<NamespaceId> {
        let hex = self
            .inner
            .doc
            .id()
            .map_err(|e| translate(e, Context::Other))?;
        NamespaceId::from_hex(&String::from_utf8_lossy(&hex))
    }

    /// Report the authority this node actually holds over **this** document. The namespace is
    /// taken from the open document, not from an argument.
    pub async fn authority_report(&self) -> Result<AuthorityReport> {
        let node = &self.inner.node.inner.node;
        let doc = &self.inner.doc;
        let completion = self
            .inner
            .node
            .inner
            .rt
            .operation(
                |_runtime, user_data| node.doc_authority_report(doc, user_data),
                sys::ASTER_EVENT_DOC_AUTHORITY_REPORT,
                None,
                Context::Other,
            )
            .await?;
        AuthorityReport::decode(&completion)
    }

    /// Write a key/value after committing its blob metadata to disk: the crash-durable
    /// publication boundary (a hard process kill, not sudden power loss). Returns the content
    /// hash.
    pub async fn set_bytes_durable(
        &self,
        author: &AuthorId,
        key: impl Into<Vec<u8>>,
        value: impl Into<Vec<u8>>,
    ) -> Result<Hash> {
        let (key, value) = (key.into(), value.into());
        let completion = self
            .op(
                |doc, user_data| {
                    doc.set_bytes_durable(author.as_str().as_bytes(), &key, &value, user_data)
                },
                sys::ASTER_EVENT_DOC_SET,
            )
            .await?;
        String::from_utf8(completion.data)
            .map(Hash::from_hex)
            .map_err(|e| Error::Transport(anyhow::anyhow!("content hash is not text: {e}")))
    }

    /// [`Self::set_bytes_durable`], signed by a memory-only root author
    /// (`aster_doc_set_bytes_durable_as_root_author`). The author and this document must belong
    /// to the same node.
    pub async fn set_bytes_durable_as_root_author(
        &self,
        author: &RootAuthor,
        key: impl Into<Vec<u8>>,
        value: impl Into<Vec<u8>>,
    ) -> Result<Hash> {
        if author.runtime_id() != self.runtime_id() {
            return Err(Error::InvalidArgument(
                "the root author belongs to another node's runtime".into(),
            ));
        }
        let (key, value) = (key.into(), value.into());
        let completion = self
            .op(
                |doc, user_data| {
                    doc.set_bytes_durable_as_root_author(
                        &author.inner.author,
                        &key,
                        &value,
                        user_data,
                    )
                },
                sys::ASTER_EVENT_DOC_SET,
            )
            .await?;
        String::from_utf8(completion.data)
            .map(Hash::from_hex)
            .map_err(|e| Error::Transport(anyhow::anyhow!("content hash is not text: {e}")))
    }

    /// Delete all entries for `author` whose key starts with `prefix`. Writes the deletion
    /// marker at `prefix` and returns the number of removed entries.
    pub async fn del(&self, author: &AuthorId, prefix: impl Into<Vec<u8>>) -> Result<u64> {
        let prefix = prefix.into();
        let completion = self
            .op(
                |doc, user_data| doc.del(author.as_str().as_bytes(), &prefix, user_data),
                sys::ASTER_EVENT_DOC_DEL,
            )
            .await?;
        let count: [u8; 8] = completion.data.as_slice().try_into().map_err(|_| {
            Error::Transport(anyhow::anyhow!(
                "delete: removed-count payload is {} bytes, not 8",
                completion.data.len()
            ))
        })?;
        Ok(u64::from_le_bytes(count))
    }

    /// Read the value for an exact `(author, key)`, if present. `None` means no entry (a
    /// deletion tombstone included). Synced metadata with incomplete local content is
    /// [`Error::ContentPending`] with progress and download state.
    pub async fn get_exact(
        &self,
        author: &AuthorId,
        key: impl Into<Vec<u8>>,
    ) -> Result<Option<Vec<u8>>> {
        let key = key.into();
        let rt = &self.inner.node.inner.rt;
        let completion = self
            .op_raw(|doc, user_data| doc.get_exact(author.as_str().as_bytes(), &key, user_data))
            .await?;
        read_exact_result(completion).map_err(|e| closed_if_unknown(rt, e))
    }

    /// The entry for an exact `(author, key)`, with its timestamp, without reading content. A
    /// deletion tombstone is an entry with length 0 and the empty-content hash, so its
    /// timestamp still orders it against other writes; `None` means the author never wrote the
    /// key.
    pub async fn get_exact_entry(
        &self,
        author: &AuthorId,
        key: impl Into<Vec<u8>>,
    ) -> Result<Option<DocEntry>> {
        let key = key.into();
        let completion = self
            .op(
                |doc, user_data| doc.get_exact_entry(author.as_str().as_bytes(), &key, user_data),
                sys::ASTER_EVENT_DOC_QUERY,
            )
            .await?;
        if completion.flags == 0 {
            return Ok(None);
        }
        let mut entries = decode_entries(&completion.data)?;
        match (entries.pop(), entries.is_empty()) {
            (Some(entry), true) => Ok(Some(entry)),
            _ => Err(Error::Transport(anyhow::anyhow!(
                "exact entry: the library reported one entry and sent another count"
            ))),
        }
    }

    /// Whether an entry exists for an exact `(author, key)`, INCLUDING a deletion tombstone left
    /// by [`del`](Self::del), which [`get_exact`](Self::get_exact) reports as absent. Fetches
    /// no content.
    pub async fn entry_exists(&self, author: &AuthorId, key: impl Into<Vec<u8>>) -> Result<bool> {
        let key = key.into();
        let completion = self
            .op(
                |doc, user_data| doc.entry_exists(author.as_str().as_bytes(), &key, user_data),
                sys::ASTER_EVENT_DOC_ENTRY_EXISTS,
            )
            .await?;
        Ok(completion.flags == 1)
    }

    /// Read content for these hashes from the local store only: no fetch, no tags, no
    /// retention. Preserves input length, order and duplicates. Missing or partial local
    /// content is `None`; complete empty content is `Some(Vec::new())`. Not a snapshot: a later
    /// GC can make a large read fail, and a storage failure fails the whole call, never `None`.
    pub async fn read_entry_contents_if_complete(
        &self,
        content_hashes: &[Hash],
    ) -> Result<Vec<Option<Vec<u8>>>> {
        let hashes: Vec<&[u8]> = content_hashes
            .iter()
            .map(|h| h.as_str().as_bytes())
            .collect();
        let completion = self
            .op(
                |doc, user_data| doc.read_entry_contents_if_complete(&hashes, user_data),
                sys::ASTER_EVENT_DOC_CONTENTS_BATCH,
            )
            .await?;
        decode_contents(&completion.data, content_hashes.len())
    }

    /// Share this document as a ticket (id-only addressing).
    pub async fn share(&self, mode: ShareMode) -> Result<String> {
        self.ticket(|doc, user_data| doc.share(mode.abi(), user_data))
            .await
    }

    /// Share this document as a ticket including relay and direct addresses.
    pub async fn share_with_addr(&self, mode: ShareMode) -> Result<String> {
        self.ticket(|doc, user_data| doc.share_with_addr(mode.abi(), user_data))
            .await
    }

    async fn ticket(
        &self,
        start: impl FnOnce(&AbiDoc, u64) -> std::result::Result<Operation, AbiError>,
    ) -> Result<String> {
        let completion = self.op(start, sys::ASTER_EVENT_DOC_SHARED).await?;
        String::from_utf8(completion.data)
            .map_err(|e| Error::Transport(anyhow::anyhow!("ticket is not text: {e}")))
    }

    /// Start syncing with the given peers.
    pub async fn start_sync(&self, peers: &[NodeId]) -> Result<()> {
        let peers: Vec<&[u8]> = peers.iter().map(|p| p.as_str().as_bytes()).collect();
        self.op(
            |doc, user_data| doc.start_sync(&peers, user_data),
            sys::ASTER_EVENT_UNIT_RESULT,
        )
        .await
        .map(|_| ())
    }

    /// Require successful metadata synchronization with every selected replica within `budget`
    /// (zero is invalid). Content reads must additionally reject pending or unavailable bytes.
    pub async fn sync_with_timeout(&self, peers: &[NodeId], budget: Duration) -> Result<()> {
        let peers: Vec<&[u8]> = peers.iter().map(|p| p.as_str().as_bytes()).collect();
        let millis = u64::try_from(budget.as_millis()).unwrap_or(u64::MAX);
        self.op(
            |doc, user_data| doc.sync_with_timeout(&peers, millis, user_data),
            sys::ASTER_EVENT_UNIT_RESULT,
        )
        .await
        .map(|_| ())
    }

    /// Stop syncing this document.
    pub async fn leave(&self) -> Result<()> {
        self.op(
            |doc, user_data| doc.leave(user_data),
            sys::ASTER_EVENT_UNIT_RESULT,
        )
        .await
        .map(|_| ())
    }
}

/// The ABI's concatenated entry metadata: u32-length-prefixed author, key and hash, then the
/// content length and the timestamp (u64 LE each).
fn decode_entries(mut data: &[u8]) -> Result<Vec<DocEntry>> {
    let bad = |what: &str| Error::Transport(anyhow::anyhow!("doc entry: truncated {what}"));
    let mut entries = Vec::new();
    while !data.is_empty() {
        let mut field = |what: &str| -> Result<Vec<u8>> {
            let len: [u8; 4] = data
                .get(..4)
                .ok_or_else(|| bad(what))?
                .try_into()
                .expect("4 bytes");
            let len = u32::from_le_bytes(len) as usize;
            let body = data.get(4..4 + len).ok_or_else(|| bad(what))?.to_vec();
            data = &data[4 + len..];
            Ok(body)
        };
        let author = field("author")?;
        let key = field("key")?;
        let hash = field("content hash")?;
        let numbers = data
            .get(..16)
            .ok_or_else(|| bad("content length or timestamp"))?;
        let le = |range: std::ops::Range<usize>| {
            u64::from_le_bytes(numbers[range].try_into().expect("8 bytes"))
        };
        let (content_len, timestamp) = (le(0..8), le(8..16));
        data = &data[16..];
        let text = |bytes: Vec<u8>, what: &str| {
            String::from_utf8(bytes)
                .map_err(|_| Error::Transport(anyhow::anyhow!("doc entry: {what} is not text")))
        };
        entries.push(DocEntry {
            author: AuthorId::from_hex(text(author, "author")?),
            key,
            content_hash: Hash::from_hex(text(hash, "content hash")?),
            content_len,
            timestamp,
        });
    }
    Ok(entries)
}

/// `ASTER_EVENT_DOC_CONTENTS_BATCH`: u32 LE count, then per slot a presence byte (0: nothing
/// follows; 1: u64 LE length and that many bytes), no padding or trailing bytes.
fn decode_contents(payload: &[u8], expected: usize) -> Result<Vec<Option<Vec<u8>>>> {
    let bad = |what: &str| Error::Transport(anyhow::anyhow!("document batch: {what}"));
    let count = payload.get(..4).ok_or_else(|| bad("truncated count"))?;
    let count = u32::from_le_bytes(count.try_into().expect("4 bytes")) as usize;
    if count != expected {
        return Err(bad("count does not match the submitted hashes"));
    }
    let mut rest = &payload[4..];
    // Every slot takes at least its presence byte: the payload bounds the allocation.
    if count > rest.len() {
        return Err(bad("truncated slots"));
    }
    let mut out = Vec::with_capacity(count);
    for _ in 0..count {
        let (&present, tail) = rest
            .split_first()
            .ok_or_else(|| bad("truncated presence"))?;
        rest = tail;
        match present {
            0 => out.push(None),
            1 => {
                let len = rest.get(..8).ok_or_else(|| bad("truncated length"))?;
                let len = usize::try_from(u64::from_le_bytes(len.try_into().expect("8 bytes")))
                    .map_err(|_| bad("content too large"))?;
                let body = rest
                    .get(8..8 + len)
                    .ok_or_else(|| bad("truncated content"))?;
                out.push(Some(body.to_vec()));
                rest = &rest[8 + len..];
            }
            _ => return Err(bad("invalid presence flag")),
        }
    }
    if !rest.is_empty() {
        return Err(bad("trailing bytes"));
    }
    Ok(out)
}

/// What a [`RootRecordReader`] found at a key.
#[derive(Debug, PartialEq, Eq)]
pub enum RootRecordRead {
    /// The root wrote nothing at the key, or wrote a deletion tombstone.
    Absent,
    /// The entry's metadata has synced; its content is not complete locally.
    Pending,
    /// The record's bytes.
    Available(Vec<u8>),
}

/// Local reads of the root author's records in one pinned document: exact metadata, then
/// complete local content by the entry's immutable hash, never a network fetch. Verification
/// and admission stay in the library; this only selects the application's pinned document and
/// author and bounds the record size before reading it.
///
/// It composes [`Doc::get_exact_entry`] and [`Doc::read_entry_contents_if_complete`].
#[derive(Clone, Debug)]
pub struct RootRecordReader {
    namespace: NamespaceId,
    root_author: AuthorId,
    max_record_bytes: u64,
}

impl RootRecordReader {
    /// A reader pinned to `namespace` and `root_author` (64 lowercase hex characters), refusing
    /// records longer than `max_record_bytes`.
    pub fn new(
        namespace: NamespaceId,
        root_author: AuthorId,
        max_record_bytes: u64,
    ) -> Result<Self> {
        let hex = root_author.as_str();
        if hex.len() != 64
            || !hex
                .bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
        {
            return Err(Error::InvalidArgument(
                "pinned root author must be 64 lowercase hex characters".into(),
            ));
        }
        Ok(Self {
            namespace,
            root_author,
            max_record_bytes,
        })
    }

    /// Read the root's record at `key` from `document`, which must be the pinned namespace.
    pub async fn read_exact(
        &self,
        document: &Doc,
        key: impl Into<Vec<u8>>,
    ) -> Result<RootRecordRead> {
        if document.id()? != self.namespace {
            return Err(Error::InvalidArgument(
                "document differs from pinned namespace".into(),
            ));
        }
        let Some(entry) = document.get_exact_entry(&self.root_author, key).await? else {
            return Ok(RootRecordRead::Absent);
        };
        // A deletion tombstone is an entry of length zero: root readers omit it.
        if entry.content_len == 0 {
            return Ok(RootRecordRead::Absent);
        }
        if entry.content_len > self.max_record_bytes {
            return Err(Error::InvalidArgument(
                "root record exceeds size bound".into(),
            ));
        }
        let mut contents = document
            .read_entry_contents_if_complete(std::slice::from_ref(&entry.content_hash))
            .await?;
        match contents.pop().flatten() {
            None => Ok(RootRecordRead::Pending),
            Some(bytes) if bytes.len() as u64 == entry.content_len => {
                Ok(RootRecordRead::Available(bytes))
            }
            Some(_) => Err(Error::InvalidArgument(
                "content length differs from entry".into(),
            )),
        }
    }
}

#[cfg(all(test, aster_sdk_linked))]
mod tests {
    use super::*;

    fn completion(kind: u32, status: u32, flags: u32, data: Vec<u8>) -> Completion {
        Completion {
            kind,
            status,
            handle: 0,
            related: 0,
            flags,
            error_code: 0,
            data,
        }
    }

    /// The ABI's 52-byte progress payload: version 1, status, two zero bytes, hash, lengths.
    fn progress(status: u8, hash: [u8; 32], len: u64, local: u64) -> Vec<u8> {
        let mut p = vec![1, status, 0, 0];
        p.extend_from_slice(&hash);
        p.extend_from_slice(&len.to_le_bytes());
        p.extend_from_slice(&local.to_le_bytes());
        p
    }

    #[test]
    fn an_exact_read_keeps_absent_pending_and_present_apart() {
        let get = |status, data| completion(sys::ASTER_EVENT_DOC_GET, status, 0, data);
        assert_eq!(
            read_exact_result(get(0, b"v".to_vec())).unwrap(),
            Some(b"v".to_vec())
        );
        // An empty value is a value, not an absence.
        assert_eq!(
            read_exact_result(get(0, Vec::new())).unwrap(),
            Some(Vec::new())
        );
        assert_eq!(read_exact_result(get(2, Vec::new())).unwrap(), None);
        let pending = read_exact_result(get(20, progress(2, [0xab; 32], 41, 7))).unwrap_err();
        match pending {
            Error::ContentPending(p) => {
                assert_eq!(p.hash, "ab".repeat(32));
                assert_eq!((p.content_len, p.bytes_local), (41, 7));
                assert_eq!(p.status, DownloadStatus::Downloading);
            }
            other => panic!("not pending: {other:?}"),
        }
        // A failure keeps its status: it is neither absent nor pending.
        let failed = read_exact_result(completion(
            sys::ASTER_EVENT_ERROR,
            7,
            0,
            b"store failed".to_vec(),
        ))
        .unwrap_err();
        assert!(matches!(failed, Error::Transport(_)), "{failed:?}");
    }

    #[test]
    fn a_malformed_progress_payload_is_an_error_not_a_pending_state() {
        let mut short = progress(1, [0; 32], 1, 0);
        short.pop();
        assert!(ContentPending::decode(&short).is_err());
        assert!(ContentPending::decode(&progress(4, [0; 32], 1, 0)).is_err());
        let mut versioned = progress(1, [0; 32], 1, 0);
        versioned[0] = 2;
        assert!(ContentPending::decode(&versioned).is_err());
        assert_eq!(
            ContentPending::decode(&progress(3, [1; 32], 5, 0))
                .unwrap()
                .status,
            DownloadStatus::NoProvider
        );
    }

    #[test]
    fn a_content_batch_keeps_order_duplicates_and_empty_apart_from_missing() {
        let mut p = 4u32.to_le_bytes().to_vec();
        p.push(1);
        p.extend_from_slice(&2u64.to_le_bytes());
        p.extend_from_slice(b"ab");
        p.push(0);
        p.push(1);
        p.extend_from_slice(&0u64.to_le_bytes());
        p.push(1);
        p.extend_from_slice(&2u64.to_le_bytes());
        p.extend_from_slice(b"ab");
        assert_eq!(
            decode_contents(&p, 4).unwrap(),
            vec![
                Some(b"ab".to_vec()),
                None,
                Some(Vec::new()),
                Some(b"ab".to_vec())
            ]
        );
        assert_eq!(
            decode_contents(&0u32.to_le_bytes(), 0).unwrap(),
            Vec::<Option<Vec<u8>>>::new()
        );
        assert!(
            decode_contents(&p, 3).is_err(),
            "a count that is not the request's"
        );
        let mut trailing = p.clone();
        trailing.push(0);
        assert!(decode_contents(&trailing, 4).is_err());
        assert!(decode_contents(&p[..p.len() - 1], 4).is_err());
        let mut flagged = 1u32.to_le_bytes().to_vec();
        flagged.push(2);
        assert!(decode_contents(&flagged, 1).is_err());
    }

    #[test]
    fn entry_metadata_decodes_and_rejects_truncation() {
        let field = |b: &[u8]| {
            let mut v = (b.len() as u32).to_le_bytes().to_vec();
            v.extend_from_slice(b);
            v
        };
        let mut p = field(&b"a".repeat(64));
        p.extend(field(b"k/1"));
        p.extend(field(&b"c".repeat(64)));
        p.extend_from_slice(&9u64.to_le_bytes());
        p.extend_from_slice(&77u64.to_le_bytes());
        let entries = decode_entries(&p).unwrap();
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].key, b"k/1");
        assert_eq!((entries[0].content_len, entries[0].timestamp), (9, 77));
        for cut in [1, 5, p.len() - 1] {
            assert!(decode_entries(&p[..cut]).is_err(), "cut at {cut}");
        }
    }
}
