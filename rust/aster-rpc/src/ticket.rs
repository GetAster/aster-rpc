//! Compact Aster tickets: a peer's address material (and an optional credential) as a base58
//! string, for out-of-band sharing. The `aster1` format is encoded and decoded by the library
//! (`aster_ticket_encode`, `aster_ticket_decode`), so it has one implementation.

use std::net::SocketAddr;

use serde::Deserialize;

use crate::abi::generated::{ticket_decode, ticket_encode};
use crate::error::{translate, Context, Error, Result};
use crate::id::{NamespaceId, NodeAddr, NodeId};

/// The credential a ticket may carry. `Debug` redacts an invite token.
#[derive(Clone, PartialEq, Eq)]
pub enum Credential {
    /// No credential: open access.
    Open,
    /// A consumer RCAN credential (opaque JSON bytes).
    ConsumerRcan(Vec<u8>),
    /// An enrollment credential (opaque JSON bytes).
    Enrollment(Vec<u8>),
    /// Registry read capability: the namespace whose id grants read access.
    RegistryRead(NamespaceId),
    /// An enrollment invite token: the issuing node exchanges it for a credential bound to the
    /// redeemer's own key. A secret until the invite is used up or expires.
    Invite([u8; 32]),
}

impl std::fmt::Debug for Credential {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Credential::Open => f.write_str("Open"),
            Credential::ConsumerRcan(v) => f.debug_tuple("ConsumerRcan").field(v).finish(),
            Credential::Enrollment(v) => f.debug_tuple("Enrollment").field(v).finish(),
            Credential::RegistryRead(ns) => f.debug_tuple("RegistryRead").field(ns).finish(),
            Credential::Invite(_) => f.write_str("Invite(<redacted>)"),
        }
    }
}

impl Credential {
    fn type_and_data(&self) -> (&'static str, Vec<u8>) {
        match self {
            Credential::Open => ("open", Vec::new()),
            Credential::ConsumerRcan(v) => ("consumer_rcan", v.clone()),
            Credential::Enrollment(v) => ("enrollment", v.clone()),
            Credential::RegistryRead(ns) => ("registry_read", ns.to_bytes().to_vec()),
            Credential::Invite(token) => ("invite", token.to_vec()),
        }
    }
}

#[derive(Deserialize)]
struct Decoded {
    endpoint_id: String,
    relay_addr: Option<String>,
    #[serde(default)]
    direct_addrs: Vec<String>,
    credential_type: Option<String>,
    credential_data_hex: Option<String>,
}

/// A compact, shareable ticket: a peer's `node_id` + relay / direct addresses + an optional
/// [`Credential`], encodable as a base58 string.
#[derive(Clone, Debug, PartialEq)]
pub struct Ticket {
    node_id: String,
    relay: Option<String>,
    direct: Vec<String>,
    credential: Credential,
}

impl Ticket {
    /// Build a ticket from address material. `relay` and `direct_addresses` are `ip:port`
    /// socket-address strings.
    pub fn new(
        node_id: &NodeId,
        relay: Option<&str>,
        direct_addresses: &[String],
        credential: Credential,
    ) -> Result<Ticket> {
        let id_bytes = hex::decode(node_id.as_str())
            .map_err(|e| Error::InvalidArgument(format!("bad node id hex: {e}")))?;
        if id_bytes.len() != 32 {
            return Err(Error::InvalidArgument("node id must be 32 bytes".into()));
        }
        let relay = match relay {
            Some(s) => Some(
                s.parse::<SocketAddr>()
                    .map_err(|e| Error::InvalidArgument(format!("bad relay addr: {e}")))?
                    .to_string(),
            ),
            None => None,
        };
        let direct = direct_addresses
            .iter()
            .map(|s| {
                s.parse::<SocketAddr>()
                    .map(|a| a.to_string())
                    .map_err(|e| Error::InvalidArgument(format!("bad direct addr {s}: {e}")))
            })
            .collect::<Result<Vec<_>>>()?;
        Ok(Ticket {
            node_id: node_id.as_str().to_string(),
            relay,
            direct,
            credential,
        })
    }

    /// Build a ticket from a peer's [`NodeAddr`]. The node id and direct addresses are carried
    /// verbatim; the relay is folded in as its `ip:port` (the compact format stores a socket
    /// address). A relay advertised as a DNS hostname cannot fit, so it is dropped and left to
    /// discovery by id.
    pub fn from_node_addr(addr: &NodeAddr, credential: Credential) -> Result<Ticket> {
        let relay = match &addr.relay_url {
            Some(url) => relay_url_to_socket(url)?.map(|s| s.to_string()),
            None => None,
        };
        Ticket::new(
            &addr.node_id,
            relay.as_deref(),
            &addr.direct_addresses,
            credential,
        )
    }

    /// Decode from a base58 ticket string.
    pub fn from_base58(s: &str) -> Result<Ticket> {
        let ticket = || translate_ticket(ticket_decode(s.as_bytes()));
        let json = ticket()?;
        let decoded: Decoded = serde_json::from_slice(&json)
            .map_err(|e| Error::Transport(anyhow::anyhow!("ticket JSON: {e}")))?;
        let data = || -> Result<Vec<u8>> {
            hex::decode(decoded.credential_data_hex.as_deref().unwrap_or(""))
                .map_err(|e| Error::Transport(anyhow::anyhow!("ticket credential: {e}")))
        };
        let credential =
            match decoded.credential_type.as_deref() {
                None | Some("open") => Credential::Open,
                Some("consumer_rcan") => Credential::ConsumerRcan(data()?),
                Some("enrollment") => Credential::Enrollment(data()?),
                Some("registry_read") => {
                    Credential::RegistryRead(NamespaceId::from_bytes(data()?.try_into().map_err(
                        |_| Error::Transport(anyhow::anyhow!("ticket namespace is not 32 bytes")),
                    )?))
                }
                Some("invite") => Credential::Invite(data()?.try_into().map_err(|_| {
                    Error::Transport(anyhow::anyhow!("ticket invite is not 32 bytes"))
                })?),
                Some(other) => {
                    return Err(Error::Transport(anyhow::anyhow!(
                        "unknown ticket credential type {other:?}"
                    )))
                }
            };
        Ok(Ticket {
            node_id: decoded.endpoint_id,
            relay: decoded.relay_addr,
            direct: decoded.direct_addrs,
            credential,
        })
    }

    /// Encode as a base58 ticket string.
    pub fn to_base58(&self) -> Result<String> {
        let (kind, data) = self.credential.type_and_data();
        let direct = serde_json::to_vec(&self.direct)
            .map_err(|e| Error::Transport(anyhow::anyhow!("ticket addresses: {e}")))?;
        let out = translate_ticket(ticket_encode(
            self.node_id.as_bytes(),
            self.relay.as_deref().unwrap_or("").as_bytes(),
            &direct,
            kind.as_bytes(),
            &data,
        ))?;
        String::from_utf8(out).map_err(|e| Error::Transport(anyhow::anyhow!("ticket text: {e}")))
    }

    /// The peer's node id.
    pub fn node_id(&self) -> NodeId {
        NodeId::from_hex(self.node_id.clone())
    }

    /// The relay socket address (`ip:port`), if any.
    pub fn relay(&self) -> Option<String> {
        self.relay.clone()
    }

    /// The direct socket addresses (`ip:port`).
    pub fn direct_addresses(&self) -> Vec<String> {
        self.direct.clone()
    }

    /// The carried credential.
    pub fn credential(&self) -> Credential {
        self.credential.clone()
    }

    /// Build a [`NodeAddr`] carrying all dialable address material: node id, direct addresses,
    /// and the relay as a `https://<ip>:<port>` URL reconstructed from the ticket's stored
    /// socket address.
    pub fn to_node_addr(&self) -> Result<NodeAddr> {
        Ok(NodeAddr {
            node_id: self.node_id(),
            relay_url: self.relay.as_ref().map(|s| format!("https://{s}")),
            direct_addresses: self.direct.clone(),
        })
    }
}

fn translate_ticket<T>(result: std::result::Result<T, crate::abi::core::Error>) -> Result<T> {
    result.map_err(|e| translate(e, Context::Ticket))
}

/// The `ip:port` of a relay URL, for the compact ticket: `Ok(None)` for a DNS-hostname relay
/// (it cannot fit the compact IP slot and is left to discovery by id), `Err` if the URL is
/// malformed or names an IP host with no port and no scheme default. The same rule as the
/// native facade's (`aster_transport_core::ticket::relay_url_to_socket`; vectors in
/// `conformance/vectors/ticket.json`).
fn relay_url_to_socket(url: &str) -> Result<Option<SocketAddr>> {
    use std::net::IpAddr;
    use url::{Host, Url};

    let invalid = |why: String| Error::InvalidArgument(why);
    let parsed = Url::parse(url).map_err(|e| invalid(format!("bad relay url {url:?}: {e}")))?;
    let ip = match parsed.host() {
        Some(Host::Ipv4(ip)) => IpAddr::V4(ip),
        Some(Host::Ipv6(ip)) => IpAddr::V6(ip),
        Some(Host::Domain(_)) | None => return Ok(None),
    };
    let port = parsed.port_or_known_default().ok_or_else(|| {
        invalid(format!(
            "relay url {url:?} has no port and no known default"
        ))
    })?;
    Ok(Some(SocketAddr::new(ip, port)))
}
