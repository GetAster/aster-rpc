//! [`AttributeStore`]: the attributes Gate 3 sees for a peer, writable before and after a server
//! starts.
//!
//! The store is a live map shared by every clone. A write is in effect for the next call a
//! server admits, nothing is ever sealed, and a failed start, a stop or a drop leaves the map as
//! it was. It serves **one live server at a time**, over a library that offers writes only
//! (`aster_server_set_peer_attributes`, no reads): the store keeps the entries written to it (one
//! per peer, a later write replacing an earlier one), hands them to a server before it admits
//! its first call (`aster_server_builder_set_peer_attributes`), and forwards every
//! later write to that server's library store. The hand-over is one critical section: a write
//! that is concurrent with a start waits for the library to start the server (milliseconds) and
//! is then forwarded to it, so a write that has returned is never missing from a call the server
//! admits, whenever the call arrives. A server that stops or is dropped frees the store (the
//! entries stay for the next one), and a start that fails never held it. There are no reads
//! (`get`, `admission`, `restricted_roles`) and no `set_source`: the SDK cannot see what Gate 3
//! resolves (credential roles included), only what was written.
//!
//! **One live server per store.** Starting a second server with a store
//! that still has a live one is refused with `InvalidArgument`. The library keeps an
//! independent attribute map per server and cannot share one, so forwarding a write to
//! two servers could not be atomic with the credential-role refusal below.
//!
//! A write that carries `aster.role` for a peer with a live enrollment session on a running
//! server is [`RoleChangeError::CredentialOwnsRoles`] and changes nothing (the library applies
//! this rule). A role written for a peer that has no session yet is stored, and ignored once
//! the peer enrolls.
//!
//! Only ordinary peer attributes are written. A role restriction is not an attribute: it targets
//! a peer's live enrollment session (without one the answer is `NotEnrolled`), applies from the next call, survives renewal and expires with the
//! session. The SDK has no live restriction control yet (the library has
//! `aster_server_restrict_peer_roles`), so [`AttributeStore::restrict_roles`] answers
//! [`RoleChangeError::NotEnrolled`] and nothing is remembered.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, MutexGuard};

use crate::abi::core::Status;

/// The attribute that carries a peer's roles (comma-separated).
pub const ROLE_ATTRIBUTE: &str = "aster.role";

/// Why a store write was refused.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum RoleChangeError {
    /// The peer has a live enrollment session, so its credential owns `aster.role`.
    #[error(
        "peer {0} has a live enrollment session: its credential sets aster.role; \
         use restrict_roles to narrow it"
    )]
    CredentialOwnsRoles(String),
    /// The peer has no live enrollment session, so there are no credential roles to restrict.
    #[error("peer {0} has no live enrollment session to restrict")]
    NotEnrolled(String),
    /// The library could not apply the write to a running server; nothing was changed.
    #[error("the library could not apply the write: {0}")]
    Library(String),
}

/// A running server a write is forwarded to (implemented by the runtime's server state).
pub(crate) trait Sink: Send + Sync {
    /// Apply `kv` (the library's k/v list; empty clears) to `peer`.
    fn set(&self, peer: &str, kv: &[u8]) -> Result<(), SinkError>;
    /// The server is stopped or gone: forget it.
    fn gone(&self) -> bool;
}

/// What a sink answers when it does not apply a write.
pub(crate) enum SinkError {
    /// The library refused the write as invalid (for an `aster.role` write: the peer's
    /// credential owns the role).
    Refused,
    /// The server is already closed.
    Closed,
    /// Anything else (an ABI failure the store cannot act on).
    Failed(String),
}

impl SinkError {
    pub(crate) fn from_abi(e: &crate::abi::core::Error) -> SinkError {
        match e.status {
            Status::InvalidArgument => SinkError::Refused,
            Status::NotFound | Status::AlreadyClosed => SinkError::Closed,
            _ => SinkError::Failed(e.message.clone()),
        }
    }
}

/// A peer (hex node id) and its attribute map.
pub(crate) type PeerAttributes = (String, HashMap<String, String>);

#[derive(Default)]
struct Buffer {
    /// Per peer, the full map; a cleared peer has no entry.
    entries: HashMap<String, HashMap<String, String>>,
    /// The server running with this store, if any (one at a time).
    sink: Option<Arc<dyn Sink>>,
}

/// A clone-shared map of per-peer attributes (for example `{"aster.role": "operator"}`), handed
/// to [`AsterServerBuilder::attributes`](super::AsterServerBuilder::attributes). Writable
/// before, while and after a server runs with it. **One live server per store** (a second start with a store that has a live server is
/// `InvalidArgument`); a stopped or dropped server frees it.
#[derive(Clone, Default)]
pub struct AttributeStore {
    inner: Arc<Mutex<Buffer>>,
}

impl AttributeStore {
    pub fn new() -> Self {
        Self::default()
    }

    fn buffer(&self) -> MutexGuard<'_, Buffer> {
        self.inner.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Set the full attribute map for `peer` (hex node id), replacing any prior. An empty map
    /// clears the entry. In effect for the next call the server running with this store admits. Refused with [`RoleChangeError::CredentialOwnsRoles`] when the map carries
    /// `aster.role` and a running server holds a live enrollment session for `peer`; the
    /// refusal changes nothing.
    pub fn set(
        &self,
        peer: impl Into<String>,
        attributes: HashMap<String, String>,
    ) -> Result<(), RoleChangeError> {
        let peer = peer.into();
        let mut buffer = self.buffer();
        let previous = buffer.entries.get(&peer).cloned().unwrap_or_default();
        if attributes.is_empty() && previous.is_empty() {
            return Ok(());
        }
        buffer.forward(&peer, &attributes)?;
        if attributes.is_empty() {
            buffer.entries.remove(&peer);
        } else {
            buffer.entries.insert(peer, attributes);
        }
        Ok(())
    }

    /// Set `peer`'s `aster.role` attribute (comma-join multiple roles yourself).
    pub fn set_role(
        &self,
        peer: impl Into<String>,
        role: impl Into<String>,
    ) -> Result<(), RoleChangeError> {
        self.set(
            peer,
            HashMap::from([(ROLE_ATTRIBUTE.to_string(), role.into())]),
        )
    }

    /// Remove all stored attributes for `peer`. Clearing is never refused by credential
    /// ownership; a library failure leaves the entry in place (and is logged: this method has
    /// no result; use `set` with an empty map to see it).
    pub fn remove(&self, peer: &str) {
        if let Err(e) = self.set(peer, HashMap::new()) {
            tracing::warn!(error = %e, peer, "peer attributes were not cleared");
        }
    }

    /// Narrow an enrolled `peer`'s roles. The SDK has no live restriction control, so this is
    /// always [`RoleChangeError::NotEnrolled`] and nothing is remembered.
    pub fn restrict_roles<I, S>(&self, peer: &str, _roles: I) -> Result<(), RoleChangeError>
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        Err(RoleChangeError::NotEnrolled(peer.to_string()))
    }

    /// Remove `peer`'s role restriction; whether one existed. Never one in the SDK.
    pub fn clear_restriction(&self, _peer: &str) -> bool {
        false
    }

    /// Begin a server's start: the store is held (writes wait) until the guard is finished or
    /// dropped. Hand [`StartGuard::entries`] to the library's builder, start the server, then
    /// [`finish`](StartGuard::finish) with it. A failed start just drops the guard and holds
    /// nothing. Refused with `InvalidArgument` while another server runs with this store: the
    /// refused start is handed nothing and changes nothing.
    pub(crate) fn begin_start(&self) -> Result<StartGuard<'_>, crate::error::Error> {
        let mut buffer = self.buffer();
        if buffer.sink.as_ref().is_some_and(|sink| !sink.gone()) {
            return Err(crate::error::Error::InvalidArgument(
                "this AttributeStore is already in use by a running server: the SDK supports one \
                 live server per store (native shares one map between servers); stop or drop \
                 that server first, or give this one its own store"
                    .into(),
            ));
        }
        buffer.sink = None;
        Ok(StartGuard { buffer })
    }
}

/// The store, held for the hand-over to a starting server.
pub(crate) struct StartGuard<'a> {
    buffer: MutexGuard<'a, Buffer>,
}

impl StartGuard<'_> {
    /// Every entry written so far.
    pub(crate) fn entries(&self) -> Vec<PeerAttributes> {
        self.buffer
            .entries
            .iter()
            .filter(|(peer, _)| !peer.is_empty())
            .map(|(peer, map)| (peer.clone(), map.clone()))
            .collect()
    }

    /// The server has started with `entries`: forward every later write to it.
    pub(crate) fn finish(mut self, sink: Arc<dyn Sink>) {
        self.buffer.sink = Some(sink);
    }
}

impl Buffer {
    /// Apply a write to the running server's library store, which decides it atomically (a
    /// credential refusal applies nothing).
    fn forward(
        &mut self,
        peer: &str,
        attributes: &HashMap<String, String>,
    ) -> Result<(), RoleChangeError> {
        if self.sink.as_ref().is_some_and(|sink| sink.gone()) {
            self.sink = None;
        }
        if peer.is_empty() {
            // No node id is empty: the library refuses it, native just stores it.
            return Ok(());
        }
        let Some(sink) = &self.sink else {
            return Ok(());
        };
        match sink.set(peer, &encode_kv(attributes)) {
            Ok(()) => Ok(()),
            Err(SinkError::Closed) => {
                self.sink = None;
                Ok(())
            }
            Err(SinkError::Refused) => Err(RoleChangeError::CredentialOwnsRoles(peer.to_string())),
            Err(SinkError::Failed(e)) => Err(RoleChangeError::Library(e)),
        }
    }
}

/// The library's k/v list (`u32 LE count`, then per entry `u32 LE len` + key, `u32 LE len` +
/// value; `ffi/src/server.rs` `encode_kv`), entries sorted by key.
pub(crate) fn encode_kv(attributes: &HashMap<String, String>) -> Vec<u8> {
    let mut pairs: Vec<_> = attributes.iter().collect();
    pairs.sort();
    let mut out = Vec::new();
    out.extend_from_slice(&(pairs.len() as u32).to_le_bytes());
    for (k, v) in pairs {
        out.extend_from_slice(&(k.len() as u32).to_le_bytes());
        out.extend_from_slice(k.as_bytes());
        out.extend_from_slice(&(v.len() as u32).to_le_bytes());
        out.extend_from_slice(v.as_bytes());
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicBool, Ordering};

    /// A server stand-in: records every write; refuses `aster.role` for `owned` peers.
    #[derive(Default)]
    struct Fake {
        writes: Mutex<Vec<(String, Vec<u8>)>>,
        owned: Mutex<Vec<String>>,
        gone: AtomicBool,
    }

    impl Sink for Fake {
        fn set(&self, peer: &str, kv: &[u8]) -> Result<(), SinkError> {
            if self.gone.load(Ordering::SeqCst) {
                return Err(SinkError::Closed);
            }
            let has_role = kv
                .windows(ROLE_ATTRIBUTE.len())
                .any(|w| w == ROLE_ATTRIBUTE.as_bytes());
            if has_role && self.owned.lock().unwrap().iter().any(|p| p == peer) {
                return Err(SinkError::Refused);
            }
            self.writes.lock().unwrap().push((peer.into(), kv.to_vec()));
            Ok(())
        }
        fn gone(&self) -> bool {
            self.gone.load(Ordering::SeqCst)
        }
    }

    fn role(r: &str) -> HashMap<String, String> {
        HashMap::from([(ROLE_ATTRIBUTE.to_string(), r.to_string())])
    }

    fn attach(store: &AttributeStore, sink: Arc<dyn Sink>) {
        store.begin_start().expect("a free store").finish(sink);
    }

    fn entries(store: &AttributeStore) -> Vec<PeerAttributes> {
        let mut entries = store.begin_start().expect("a free store").entries();
        entries.sort_by(|a, b| a.0.cmp(&b.0));
        entries
    }

    #[test]
    fn the_entries_are_one_per_peer_with_replacements_and_clearings_applied_and_nothing_sealed() {
        let store = AttributeStore::new();
        store.set_role("a", "r1").unwrap();
        store.set_role("b", "r2").unwrap();
        store.set_role("a", "r3").unwrap();
        store.remove("b");
        store.set("c", HashMap::new()).unwrap();
        assert_eq!(entries(&store), vec![("a".to_string(), role("r3"))]);
        // A start that fails drops its guard: another write, another start.
        store.set_role("d", "r").unwrap();
        assert_eq!(entries(&store).len(), 2);
    }

    #[test]
    fn a_write_during_a_start_waits_for_the_server_and_is_then_forwarded_to_it() {
        let store = AttributeStore::new();
        store.set_role("before", "r").unwrap();
        let guard = store.begin_start().unwrap();
        assert_eq!(guard.entries().len(), 1);
        let (done_tx, done_rx) = std::sync::mpsc::channel();
        let writer = {
            let store = store.clone();
            std::thread::spawn(move || {
                store.set_role("during", "r").unwrap();
                done_tx.send(()).unwrap();
            })
        };
        // The write cannot return while the hand-over is open: a call the starting server
        // admits can never miss a write that has returned.
        assert!(done_rx
            .recv_timeout(std::time::Duration::from_millis(200))
            .is_err());
        let fake = Arc::new(Fake::default());
        guard.finish(fake.clone());
        done_rx.recv().unwrap();
        writer.join().unwrap();
        let writes = fake.writes.lock().unwrap();
        assert_eq!(writes.len(), 1);
        assert_eq!(writes[0].0, "during");
    }

    #[test]
    fn a_second_live_server_is_refused_and_a_stopped_one_frees_the_store() {
        let store = AttributeStore::new();
        let first = Arc::new(Fake::default());
        attach(&store, first.clone());
        let refused = store.begin_start().err().expect("refused");
        assert!(
            matches!(&refused, crate::error::Error::InvalidArgument(m)
                if m.contains("one live server per store")),
            "{refused:?}"
        );
        // A write goes to the one server, once.
        store.set_role("p", "r").unwrap();
        assert_eq!(first.writes.lock().unwrap().len(), 1);
        first.gone.store(true, Ordering::SeqCst);
        // Stopped: free again, and the entries stayed.
        let again = store
            .begin_start()
            .expect("a stopped server frees the store");
        assert_eq!(again.entries(), vec![("p".to_string(), role("r"))]);
        // A start that fails (the guard dropped) holds nothing.
        drop(again);
        let second = Arc::new(Fake::default());
        attach(&store, second.clone());
        store.remove("p");
        assert_eq!(
            first.writes.lock().unwrap().len(),
            1,
            "a stopped server is not written"
        );
        assert_eq!(second.writes.lock().unwrap().len(), 1);
    }

    #[test]
    fn writes_racing_refused_starts_reach_the_one_server_once_and_leak_nowhere() {
        let store = AttributeStore::new();
        let first = Arc::new(Fake::default());
        attach(&store, first.clone());
        let refuser = {
            let store = store.clone();
            std::thread::spawn(move || {
                for _ in 0..200 {
                    assert!(store.begin_start().is_err());
                }
            })
        };
        for i in 0..200 {
            store.set_role(format!("p{i}"), "r").unwrap();
        }
        refuser.join().unwrap();
        let writes = first.writes.lock().unwrap();
        assert_eq!(
            writes.len(),
            200,
            "each write reached the server exactly once"
        );
        let mut peers: Vec<_> = writes.iter().map(|(p, _)| p.clone()).collect();
        peers.sort();
        peers.dedup();
        assert_eq!(peers.len(), 200);
        drop(writes);
        // The refused starts handed out and held nothing.
        first.gone.store(true, Ordering::SeqCst);
        assert_eq!(store.begin_start().unwrap().entries().len(), 200);
    }

    #[test]
    fn a_refused_role_write_changes_nothing() {
        let store = AttributeStore::new();
        let server = Arc::new(Fake::default());
        store.set_role("p", "old").unwrap();
        attach(&store, server.clone());
        server.owned.lock().unwrap().push("p".into());
        let refused = store.set_role("p", "new");
        assert!(matches!(refused, Err(RoleChangeError::CredentialOwnsRoles(p)) if p == "p"));
        assert!(server.writes.lock().unwrap().is_empty());
        server.gone.store(true, Ordering::SeqCst);
        assert_eq!(entries(&store), vec![("p".to_string(), role("old"))]);
    }

    #[test]
    fn a_library_failure_is_returned_and_changes_nothing() {
        struct Broken;
        impl Sink for Broken {
            fn set(&self, _: &str, _: &[u8]) -> Result<(), SinkError> {
                Err(SinkError::Failed("boom".into()))
            }
            fn gone(&self) -> bool {
                false
            }
        }
        let store = AttributeStore::new();
        store.set_role("p", "old").unwrap();
        let guard = store.begin_start().unwrap();
        guard.finish(Arc::new(Broken));
        let failed = store.set_role("p", "new");
        assert!(
            matches!(&failed, Err(RoleChangeError::Library(m)) if m == "boom"),
            "{failed:?}"
        );
        // Broken never goes `gone`; read the entries through the buffer directly.
        assert_eq!(store.buffer().entries.get("p"), Some(&role("old")));
    }

    #[test]
    fn a_restriction_is_not_enrolled_in_the_sdk() {
        let store = AttributeStore::new();
        assert!(matches!(
            store.restrict_roles("p", ["x"]),
            Err(RoleChangeError::NotEnrolled(p)) if p == "p"
        ));
        assert!(!store.clear_restriction("p"));
    }

    #[test]
    fn the_k_v_list_is_count_then_length_prefixed_pairs_sorted_by_key() {
        let attrs = HashMap::from([
            ("b".to_string(), "2".to_string()),
            ("a".to_string(), "1".to_string()),
        ]);
        assert_eq!(
            encode_kv(&attrs),
            [2, 0, 0, 0, 1, 0, 0, 0, b'a', 1, 0, 0, 0, b'1', 1, 0, 0, 0, b'b', 1, 0, 0, 0, b'2']
        );
        assert_eq!(encode_kv(&HashMap::new()), [0, 0, 0, 0]);
    }
}
