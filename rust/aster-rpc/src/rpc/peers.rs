//! Which peers are connected to this server, and when that changes
//! ([`AsterServer::peer_events`](super::AsterServer::peer_events)).
//!
//! A peer counts as connected
//! from its first `aster/1` connection that got past the node's admission gates until its last
//! such connection ends, per peer and not per connection. The library keeps the ledger
//! (`aster_server_peer_events`): the snapshot and the subscription are taken together,
//! so every peer is in the snapshot or in the stream after it, never both and never neither.
//!
//! The queue behind a receiver is the library's (1024 events) and the receiver is not a
//! `tokio::sync::broadcast::Receiver`: it has the same
//! `recv` (and the same `RecvError`), but cannot be cloned or resubscribed. While a `recv` is
//! pending it holds one of the runtime's blocking-wait slots ([the blocking
//! pool](crate::guarantees#the-blocking-pool)); a `recv` future that is dropped leaves the wait in the receiver, so no
//! event is lost.

use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;

use serde::Deserialize;
use tokio::sync::broadcast::error::RecvError;

use crate::abi::core::Runtime;
use crate::abi::generated::PeerEvents;
use crate::bridge::pool::Spec;
use crate::bridge::rt::Rt;
use crate::error::{Context, Result};

/// How many events a receiver may fall behind before it gets `Lagged`.
pub const PEER_EVENT_CAPACITY: usize = 1024;

/// Who a connected peer is, as verified when its first connection was admitted.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
pub struct PeerIdentity {
    /// The peer's verified endpoint id (hex), proven by the QUIC handshake.
    pub endpoint_id: String,
    /// The principal its credential names, present only when the peer has a live enrollment
    /// session.
    pub principal: Option<String>,
    /// The roles its credential grants (sorted), as Gate 3 sees them when it connected; empty
    /// without enrollment.
    #[serde(default)]
    pub roles: Vec<String>,
}

/// A peer connected now.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PeerSnapshot {
    /// The peer's endpoint id.
    pub peer: String,
    /// The ALPN of its first admitted connection.
    pub alpn: Vec<u8>,
    pub identity: PeerIdentity,
    /// How many admitted connections it has now.
    pub connections: usize,
}

/// Why a peer's last connection ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DisconnectReason {
    /// The peer, or this server, closed it normally.
    Closed,
    /// The connection hit its idle timeout.
    TimedOut,
    /// The peer's credential expired or was revoked and the server closed it.
    Revoked,
    /// The server's drain closed it.
    Drained,
    /// Anything else: a transport error or reset.
    Error,
}

/// A change in which peers are connected. Per peer, not per connection.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PeerEvent {
    /// `peer`'s first admitted connection opened.
    Connected {
        peer: String,
        alpn: Vec<u8>,
        identity: PeerIdentity,
    },
    /// `peer`'s last connection ended. `reason` is that connection's.
    Disconnected {
        peer: String,
        reason: DisconnectReason,
    },
}

#[derive(Deserialize)]
struct SnapshotJson {
    peer: String,
    alpn: String,
    connections: usize,
    identity: PeerIdentity,
}

pub(crate) fn snapshot_from_json(bytes: &[u8]) -> Vec<PeerSnapshot> {
    let rows: Vec<SnapshotJson> = serde_json::from_slice(bytes).unwrap_or_default();
    rows.into_iter()
        .map(|r| PeerSnapshot {
            peer: r.peer,
            alpn: r.alpn.into_bytes(),
            identity: r.identity,
            connections: r.connections,
        })
        .collect()
}

#[derive(Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
enum EventJson {
    Connected {
        peer: String,
        alpn: String,
        identity: PeerIdentity,
    },
    Disconnected {
        peer: String,
        reason: DisconnectReason,
    },
    Lagged {
        missed: u64,
    },
}

type Pending = Pin<Box<dyn Future<Output = Result<Vec<u8>>> + Send>>;

/// A receiver of [`PeerEvent`]s from the moment it was returned by
/// [`AsterServer::peer_events`](super::AsterServer::peer_events).
pub struct PeerEventReceiver {
    state: Option<Live>,
}

struct Live {
    rt: Arc<Rt>,
    events: Arc<PeerEvents>,
    /// The wait for the next event, kept across a dropped `recv` future.
    pending: Option<Pending>,
}

impl PeerEventReceiver {
    pub(crate) fn new(rt: Arc<Rt>, events: PeerEvents) -> Self {
        PeerEventReceiver {
            state: Some(Live {
                rt,
                events: Arc::new(events),
                pending: None,
            }),
        }
    }

    /// A receiver that has ended: the server was stopping when it was asked for.
    pub(crate) fn ended() -> Self {
        PeerEventReceiver { state: None }
    }

    /// The next event. `Err(Lagged(n))` means `n` events were dropped because the receiver fell
    /// behind: its view is stale, so take a new snapshot with `peer_events()` and rebuild.
    /// `Err(Closed)` once the server ended. Cancel-safe: a dropped future loses no event.
    pub async fn recv(&mut self) -> std::result::Result<PeerEvent, RecvError> {
        loop {
            let Some(live) = self.state.as_mut() else {
                return Err(RecvError::Closed);
            };
            let pending = live.pending.get_or_insert_with(|| {
                let (rt, events) = (live.rt.clone(), live.events.clone());
                let raw = events.raw();
                let runtime: Runtime = rt.abi().clone();
                Box::pin(async move {
                    // Releasing the receiver wakes a poll that is still parked, with
                    // `NOT_FOUND`; the abandon runs only when this wait is dropped while the
                    // worker is inside the poll, that is, when the receiver itself is dropped.
                    let spec = Spec::read(0).abandon_with(move || {
                        crate::abi::manual::peer_events_release(raw);
                    });
                    rt.blocking(spec, Context::Other, move || {
                        runtime.peer_events_poll(&events, u32::MAX)
                    })
                    .await
                })
            });
            let polled = pending.as_mut().await;
            live.pending = None;
            let bytes = match polled {
                Ok(bytes) => bytes,
                Err(e) => {
                    // A `TIMEOUT` is no event yet; anything else (the receiver or server is
                    // gone, the runtime closed) ends the stream.
                    if e.abi_failure()
                        .is_some_and(|f| f.status == "ASTER_STATUS_TIMEOUT")
                    {
                        continue;
                    }
                    self.state = None;
                    return Err(RecvError::Closed);
                }
            };
            return match serde_json::from_slice::<EventJson>(&bytes) {
                Ok(EventJson::Connected {
                    peer,
                    alpn,
                    identity,
                }) => Ok(PeerEvent::Connected {
                    peer,
                    alpn: alpn.into_bytes(),
                    identity,
                }),
                Ok(EventJson::Disconnected { peer, reason }) => {
                    Ok(PeerEvent::Disconnected { peer, reason })
                }
                Ok(EventJson::Lagged { missed }) => Err(RecvError::Lagged(missed)),
                Err(_) => {
                    self.state = None;
                    Err(RecvError::Closed)
                }
            };
        }
    }
}
