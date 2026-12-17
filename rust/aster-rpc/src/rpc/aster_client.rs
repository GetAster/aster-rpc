//! [`AsterClient`]: a connected, declarative Aster RPC client.
//!
//! The client starts a node from its configuration (with `[trust]` / `[enrollment]` installed by
//! the library when the configuration enables enrollment), enrolls with the server, and opens
//! the RPC connection. Typed clients are built from it (`EchoClient::new(&client)`).
//!
//! With `[connect]` peer selection configured (a registry, several endpoint addresses, a selector,
//! targets) the client's channel is a [`Selection`]: each call chooses a node. `[connect]` is
//! validated before the node starts (`aster_connect_validate`: nothing
//! is enrolled or dialed for a combination that parses but is invalid); the selection checks it
//! again when it starts.
//!
//! Not in this build: the `[[foreign.servers]]` and invite redemption paths, the issuer-key
//! publisher and the `Enrollment` engine handle.

use std::path::PathBuf;

use crate::config::AsterConfig;
use crate::connect::{Channel, Selection, SelectionReport};
use crate::error::{Error, Result};
use crate::id::{NodeAddr, NodeId};
use crate::node::{Node, Side};
use crate::rpc::client::RpcConnection;
use crate::ticket::Ticket;

/// Builder for an [`AsterClient`]. Start one with [`AsterClient::builder`].
#[derive(Default)]
pub struct AsterClientBuilder {
    config: Option<AsterConfig>,
    address: Option<String>,
    identity: Option<PathBuf>,
    without_server: bool,
    strict: Option<crate::gate::StrictAdmission>,
}

impl AsterClientBuilder {
    /// Base configuration. Without it, an all-defaults in-memory config is used (no
    /// enrollment).
    pub fn config(mut self, config: AsterConfig) -> Self {
        self.config = Some(config);
        self
    }

    /// The server to connect to: its `aster1…` address ticket
    /// ([`AsterServer::address`](super::AsterServer::address)). The ticket supplies routing only
    /// (the node id and where to reach it). It is not where an invite goes: an invite ticket a
    /// client redeems for its credential belongs in `[enrollment] invite`
    /// ([`AsterConfigBuilder::enrollment_invite`](crate::AsterConfigBuilder::enrollment_invite)),
    /// and the two are independent. Passing an invite ticket here is not the way to redeem it.
    pub fn address(mut self, address: impl Into<String>) -> Self {
        self.address = Some(address.into());
        self
    }

    /// Start with no fixed server: the node starts (enrolled, when `[enrollment]` is
    /// configured) and the caller names its peers itself, with `client.node().rpc_connect(&id)`.
    /// Typed clients built from [`channel`](AsterClient::channel) fail with `InvalidArgument`
    /// instead of calling anything. Refused together with an address.
    pub fn without_server(mut self) -> Self {
        self.without_server = true;
        self
    }

    /// Enforce outbound admission in the transport core (C ABI 9.36): the
    /// client's dials to peers the policy does not admit are refused before
    /// any packet is sent, on every ALPN except the admission ALPNs,
    /// independently of the admission hook loop. Admit the servers the
    /// client connects to in the policy: they are in effect before the
    /// client's first dial. The live [`Gate`](crate::gate::Gate) is on
    /// [`AsterClient::strict_admission`](crate::rpc::AsterClient::strict_admission).
    /// With enrollment configured this is refused at start: enrollment
    /// decides admission.
    pub fn strict_admission(mut self, policy: crate::gate::StrictAdmission) -> Self {
        self.strict = Some(policy);
        self
    }

    /// Keep this client's node key in a secret key file (load or create), for a
    /// restart-stable identity: the key a credential was issued for.
    pub fn identity(mut self, path: impl Into<PathBuf>) -> Self {
        self.identity = Some(path.into());
        self
    }

    /// Start the node, enroll with the server when configured, and open the RPC connection.
    pub async fn connect(self) -> Result<AsterClient> {
        // Boxed, like `AsterServer::start`: the state machine is large.
        Box::pin(self.connect_inner()).await
    }

    async fn connect_inner(self) -> Result<AsterClient> {
        let mut config = self.config.unwrap_or_default();
        if let Some(path) = self.identity {
            config.secret_key_file = Some(path);
        }
        let address = self.address.or_else(|| config.endpoint_addr.clone());
        // Before anything starts, dials or enrolls, in native's order: `[connect]` first
        // (`ConnectConfig::validate`), then the exclusion and address checks, and the trust rule
        // (`validate_trust`) last, once the enrollment is known. The library checks both in one
        // call (`aster_connect_validate`), so the first call passes the admission flag as true
        // (it affects only the trust rule) and the real one is made at native's point.
        config.validate_connect(address.as_deref(), true)?;
        let selecting = config.connect.is_configured();
        if self.without_server && (address.is_some() || selecting) {
            return Err(Error::InvalidArgument(
                "AsterClientBuilder::without_server excludes a server address and [connect] \
                 peer selection"
                    .into(),
            ));
        }
        if address.is_none() && !selecting && !self.without_server {
            return Err(Error::InvalidArgument(
                "AsterClient needs the server address: AsterClientBuilder::address, \
                 ASTER_ENDPOINT_ADDR or [connect] endpoint_addr (or [connect] registry / \
                 endpoint_addrs for peer selection)"
                    .into(),
            ));
        }
        let server = match &address {
            Some(address) => Some(Ticket::from_base58(address.trim())?.to_node_addr()?),
            None => None,
        };
        // Published node fields need admission; enrollment is the client's (native: whether its
        // plan exists, which an invite ticket as the address also makes true: deferred, see
        // CONTRACTS.md).
        config.validate_connect(address.as_deref(), config.is_enrollment_enabled())?;
        // The library's selection reads the one server's address from the configuration.
        let mut selection_config = config.clone();
        selection_config.endpoint_addr = address.clone();
        let policy = config.connect.clone();
        let node = Node::start_on(config, Vec::new(), Side::Client, self.strict.clone()).await?;
        let enrolled = match &server {
            Some(server) => node.enroll_with(server).await,
            None => Ok(false),
        };
        let renewing = match enrolled {
            Ok(renewing) => renewing,
            Err(err) => {
                node.shutdown().await;
                return Err(err);
            }
        };
        let rpc = match &server {
            Some(server) => {
                let connected = match node.add_node_addr(server.clone()) {
                    Ok(()) => node.rpc_connect(&server.node_id).await,
                    Err(e) => Err(e),
                };
                match connected {
                    Ok(rpc) => Some(rpc),
                    Err(err) => {
                        node.shutdown().await;
                        return Err(err);
                    }
                }
            }
            None => None,
        };
        // The one server's channel, built once so its breaker and latency state last across
        // calls (native `Pinned`).
        let pinned = rpc.clone().map(|rpc| Channel::pinned(rpc, &policy));
        let selection = if selecting {
            match Selection::start(&node, &selection_config).await {
                Ok(selection) => Some(selection),
                Err(err) => {
                    node.shutdown().await;
                    return Err(err);
                }
            }
        } else {
            None
        };
        Ok(AsterClient {
            node,
            server,
            rpc,
            pinned,
            policy,
            selection,
            renewing,
        })
    }
}

/// A connected, declarative Aster RPC client. Build a generated typed client from it
/// (`MissionControlClient::new(&client)`): every call goes to the one server, as with
/// [`rpc`](Self::rpc).
pub struct AsterClient {
    node: Node,
    /// The fixed server, if one was given.
    server: Option<NodeAddr>,
    rpc: Option<RpcConnection>,
    /// `rpc` with `[connect]`'s call policy.
    pinned: Option<Channel>,
    /// The `[connect]` settings the client started with.
    policy: crate::connect::ConnectConfig,
    selection: Option<Selection>,
    renewing: bool,
}

impl From<&AsterClient> for Channel {
    fn from(client: &AsterClient) -> Self {
        client.channel()
    }
}

impl AsterClient {
    /// What typed clients call through: peer selection when `[connect]` configures it,
    /// otherwise the one server's connection.
    pub fn channel(&self) -> Channel {
        match (&self.selection, &self.pinned) {
            (Some(selection), _) => Channel::from(selection),
            (None, Some(pinned)) => pinned.clone(),
            (None, None) => Channel::no_server(),
        }
    }

    /// Peer selection, when `[connect]` configures it.
    pub fn selection(&self) -> Option<&Selection> {
        self.selection.as_ref()
    }

    /// What selection would do for `service`: each candidate and why it is or is not eligible,
    /// without calling anything. Node ids and fields: log it locally, never return it to a
    /// caller.
    pub async fn explain_selection(&self, service: &str) -> Result<SelectionReport> {
        match &self.selection {
            Some(selection) => selection.explain(service, None).await,
            None => Err(Error::InvalidArgument(
                "explain_selection needs [connect] peer selection".into(),
            )),
        }
    }

    /// Start configuring a client.
    pub fn builder() -> AsterClientBuilder {
        AsterClientBuilder::default()
    }

    /// Connect to `address` (an `aster1…` ticket) with `config`.
    pub async fn connect(address: impl Into<String>, config: AsterConfig) -> Result<Self> {
        Self::builder()
            .config(config)
            .address(address)
            .connect()
            .await
    }

    /// The RPC connection to the fixed server (cheap to clone): the one-node escape hatch.
    ///
    /// # Panics
    ///
    /// When no server address is configured; use [`try_rpc`](Self::try_rpc) or
    /// [`channel`](Self::channel).
    pub fn rpc(&self) -> RpcConnection {
        self.try_rpc()
            .expect("AsterClient::rpc needs a server address; with registry-only peer selection use channel()")
    }

    /// [`rpc`](Self::rpc), or `None` without a fixed server.
    pub fn try_rpc(&self) -> Option<RpcConnection> {
        self.rpc.clone()
    }

    /// Open a fresh RPC connection to the fixed server, for example after the previous one
    /// closed.
    pub async fn reconnect(&mut self) -> Result<RpcConnection> {
        let server = self
            .server
            .as_ref()
            .ok_or_else(|| Error::InvalidArgument("reconnect needs a server address".into()))?;
        let rpc = self.node.rpc_connect(&server.node_id).await?;
        // A new library channel: unlike native's `with_connection`, the breaker and latency
        // state of the old connection's channel are not carried over.
        self.pinned = self
            .pinned
            .as_ref()
            .map(|_| Channel::pinned(rpc.clone(), &self.policy));
        self.rpc = Some(rpc.clone());
        Ok(rpc)
    }

    /// The fixed server's node id.
    ///
    /// # Panics
    ///
    /// When no server address is configured.
    pub fn server_id(&self) -> NodeId {
        self.server
            .as_ref()
            .expect("AsterClient::server_id needs a server address")
            .node_id
            .clone()
    }

    /// This client's node id.
    pub fn id(&self) -> NodeId {
        self.node.id()
    }

    /// The underlying [`Node`] (escape hatch).
    pub fn node(&self) -> &Node {
        &self.node
    }

    /// The live strict outbound admission control this client started with
    /// ([`AsterClientBuilder::strict_admission`]); `None` without the policy.
    pub fn strict_admission(&self) -> Option<crate::gate::Gate> {
        self.node.strict_admission()
    }

    /// Whether this client is renewing its credential.
    pub fn is_renewing(&self) -> bool {
        self.renewing
    }

    /// Stop renewing and close the node.
    pub async fn close(self) {
        self.node.shutdown().await;
    }
}
