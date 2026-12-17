//! Strict outbound admission (C ABI 9.36): a supported caller can opt in to
//! refusing new outbound dials to peers the gate does not admit, before any
//! packet is sent, on every ALPN except the admission ALPNs — independently
//! of the application's admission hook loop.
//!
//! This is the one gate slice the SDK carries (brief decision 27): the
//! startup policy is data on the builders
//! ([`StrictAdmission`]), the running node exposes [`Gate`] admit / revoke.
//! The trust mode is always protected and the reject code/reason are the
//! library defaults; the rest of the Gate-0 surface (inbound hook events,
//! responses, live gate attachment) waits for its named consumer
//! (decision 5, portal_desktop).
//!
//! Ownership: [`Gate`] clones share one admitted-peer store and one library
//! handle; the handle frees when the last clone drops. Freeing it does not
//! disable a policy a node already installed (the node keeps its copy), and
//! node shutdown remains the lifecycle boundary. Operations on a gate whose
//! runtime has closed report it as closed.

use std::sync::Arc;

use crate::abi::core::Owned;
use crate::abi::generated;
use crate::error::{translate, Context};
use crate::id::NodeId;
use crate::Result;
use aster_sys as sys;

/// Startup policy of strict outbound admission, taken by the server and
/// client builders ([`AsterServerBuilder::strict_admission`](crate::rpc::AsterServerBuilder::strict_admission),
/// [`AsterClientBuilder::strict_admission`](crate::rpc::AsterClientBuilder::strict_admission)):
/// the peers admitted from the start, before the first dial, and the
/// admission ALPNs that stay reachable to unadmitted peers (replacing the
/// library's built-in set when non-empty, so peers can present credentials).
/// The trust mode is protected, always.
#[derive(Debug, Clone, Default)]
pub struct StrictAdmission {
    /// Peers admitted before the node's first dial (64-hex node ids).
    pub admitted: Vec<NodeId>,
    /// Admission ALPNs that stay reachable to unadmitted peers. Non-empty
    /// replaces the built-in set (`aster.producer_admission`,
    /// `aster.admission`), like the native `Gate0::with_admission_alpns`.
    pub admission_alpns: Vec<Vec<u8>>,
}

/// Live control of the strict outbound admission a node started with:
/// [`admit`](Self::admit) and [`revoke`](Self::revoke) change which peers
/// the node's future dials reach. Clone-cheap; the clones share one
/// admitted-peer store.
#[derive(Clone)]
pub struct Gate {
    inner: Arc<generated::Gate>,
}

impl std::fmt::Debug for Gate {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Gate")
            .field("handle", &self.inner.raw())
            .finish()
    }
}

impl Gate {
    pub(crate) fn new(gate: generated::Gate) -> Self {
        Self {
            inner: Arc::new(gate),
        }
    }

    /// Create the library gate on `rt` and seed it from the startup policy:
    /// the admitted peers are in effect before the node's first dial, and a
    /// non-empty admission-ALPN list replaces the library's built-in set.
    pub(crate) fn seeded(rt: &crate::abi::core::Runtime, policy: &StrictAdmission) -> Result<Self> {
        let gate = Gate::new(rt.gate_new().map_err(|e| translate(e, Context::Start))?);
        for peer in &policy.admitted {
            gate.admit(peer)?;
        }
        if !policy.admission_alpns.is_empty() {
            let alpns: Vec<&[u8]> = policy.admission_alpns.iter().map(Vec::as_slice).collect();
            gate.inner
                .set_admission_alpns(&alpns)
                .map_err(|e| translate(e, Context::Start))?;
        }
        Ok(gate)
    }

    /// Record this gate on the node config's library storage
    /// (`aster_config_set_strict_admission_gate`): `aster_node_start` reads
    /// it from there and installs the strict outbound hook.
    pub(crate) fn install_on(&self, config: &mut Owned<sys::aster_config_t>) -> Result<()> {
        self.inner
            .config_set_strict_admission_gate(config)
            .map_err(|e| translate(e, Context::Start))
    }

    /// Admit a peer: its future dials pass the strict gate. The peer is a
    /// 64-hex node id; an existing admission is replaced.
    pub fn admit(&self, peer: &NodeId) -> Result<()> {
        self.inner
            .admit(peer.as_str().as_bytes())
            .map_err(|e| translate(e, Context::Connect))
    }

    /// Revoke a peer's admission: its future dials are refused before any
    /// packet is sent. Established connections stay open; revoking an
    /// unknown peer is OK.
    pub fn revoke(&self, peer: &NodeId) -> Result<()> {
        self.inner
            .revoke(peer.as_str().as_bytes())
            .map_err(|e| translate(e, Context::Connect))
    }
}
