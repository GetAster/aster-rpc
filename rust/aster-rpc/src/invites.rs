//! Invites and policy replicas of a server's issuer: [`Invite`], [`CreatedInvite`],
//! [`InviteRedemption`] and [`ReplicaAttachment`], over `aster_enrollment_invite_create`,
//! `aster_enrollment_next_redemption` and `aster_enrollment_replace_replicas`.
//!
//! The shapes are native's (`aster::enrollment`). **Differs:** the redemption receiver is
//! [`InviteRedemptions`] (native hands out a `tokio::sync::broadcast::Receiver`); the library
//! queues redemptions from the moment the node starts, so the first receiver of a server also
//! sees the ones made before it subscribed (native's start from the subscription); a missed
//! count is `RecvError::Lagged(n)`, from the library's own counter or from this receiver's.

use std::time::Duration;

use serde_json::{json, Value};
use tokio::sync::broadcast;

pub use tokio::sync::broadcast::error::{RecvError, TryRecvError};

use crate::enrollment::{AdmissionClaims, Registration};
use crate::error::{Error, Result};
use crate::ticket::{Credential, Ticket};

/// What to create an invite for: claims, how long and how often it redeems. Defaults (the
/// library's): ephemeral registration, no route name, 15 minutes, one use.
#[derive(Clone, Debug, PartialEq)]
pub struct Invite {
    claims: AdmissionClaims,
    registration: Registration,
    route_name: Option<Option<String>>,
    ttl: Option<Duration>,
    uses: Option<u32>,
    profile: Option<String>,
}

impl Invite {
    /// An invite for `claims`.
    pub fn new(claims: AdmissionClaims) -> Self {
        Self {
            claims,
            registration: Registration::Ephemeral,
            route_name: None,
            ttl: None,
            uses: None,
            profile: None,
        }
    }

    pub fn registration(mut self, registration: Registration) -> Self {
        self.registration = registration;
        self
    }

    /// How long the invite can be redeemed (the library bounds it).
    pub fn expires_in(mut self, ttl: Duration) -> Self {
        self.ttl = Some(ttl);
        self
    }

    /// How many redemptions it allows (the library bounds it).
    pub fn uses(mut self, uses: u32) -> Self {
        self.uses = Some(uses);
        self
    }

    /// Give each redeemer a route name: `requested`, or the name the subject already holds, or a
    /// fresh one. Needs an issuer with route names.
    pub fn route_name(mut self, requested: Option<&str>) -> Self {
        self.route_name = Some(requested.map(str::to_owned));
        self
    }

    /// The configuration profile this invite came from, reported with its redemptions.
    pub fn profile(mut self, name: impl Into<String>) -> Self {
        self.profile = Some(name.into());
        self
    }

    pub(crate) fn to_json(&self) -> Result<Vec<u8>> {
        let mut request = json!({
            "claims": self.claims,
            "registration": self.registration,
        });
        let map = request.as_object_mut().expect("an object");
        if let Some(ttl) = self.ttl {
            map.insert("ttl_secs".into(), ttl.as_secs().into());
        }
        if let Some(uses) = self.uses {
            map.insert("uses".into(), uses.into());
        }
        if let Some(requested) = &self.route_name {
            map.insert("route_name".into(), json!({ "requested": requested }));
        }
        if let Some(profile) = &self.profile {
            map.insert("profile".into(), profile.clone().into());
        }
        serde_json::to_vec(&request).map_err(|e| Error::Transport(e.into()))
    }
}

/// An invite just created: the token is the secret the ticket carries.
#[derive(Clone)]
pub struct CreatedInvite {
    id: String,
    token: [u8; 32],
    ticket: String,
    expires_at: u64,
    uses: u32,
}

impl std::fmt::Debug for CreatedInvite {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CreatedInvite")
            .field("id", &self.id)
            .field("expires_at", &self.expires_at)
            .field("uses", &self.uses)
            .finish_non_exhaustive()
    }
}

impl CreatedInvite {
    /// The invite's id: the hex hash of its token, which redeems nothing.
    pub fn id(&self) -> &str {
        &self.id
    }

    /// The `aster1…` ticket: this node's address and the invite token. A secret until the invite
    /// is used up or expires.
    pub fn ticket(&self) -> &str {
        &self.ticket
    }

    /// The token alone (read from the ticket the library returned).
    pub fn token(&self) -> &[u8; 32] {
        &self.token
    }

    /// Unix seconds after which it no longer redeems.
    pub fn expires_at(&self) -> u64 {
        self.expires_at
    }

    pub fn uses(&self) -> u32 {
        self.uses
    }

    pub(crate) fn from_json(body: &[u8]) -> Result<Self> {
        let value: Value = serde_json::from_slice(body).map_err(|e| Error::Transport(e.into()))?;
        let text = |key: &str| {
            value[key].as_str().map(str::to_owned).ok_or_else(|| {
                Error::Transport(anyhow::anyhow!("the library's invite has no {key}"))
            })
        };
        let ticket = text("ticket")?;
        let token = match Ticket::from_base58(&ticket)?.credential() {
            Credential::Invite(token) => token,
            _ => {
                return Err(Error::Transport(anyhow::anyhow!(
                    "the library's invite ticket carries no invite token"
                )))
            }
        };
        Ok(Self {
            id: text("id")?,
            token,
            ticket,
            expires_at: value["expires_at"].as_u64().unwrap_or(0),
            uses: value["uses"].as_u64().unwrap_or(0) as u32,
        })
    }
}

/// One redemption of an invite, as the issuer recorded it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InviteRedemptionRecord {
    /// The redeemer's node key: the subject of the credential it was issued.
    pub subject: [u8; 32],
    /// The issued credential's `jti`.
    pub credential_id: String,
    pub redeemed_at: u64,
    pub route_name: Option<String>,
}

/// The issuer's record of one invite (`aster_enrollment_invites`; native `Issuer::invites`,
/// `InviteRecordV1`). It never carries the token or the ticket: `id` is the token's hash, which
/// redeems nothing.
#[derive(Clone, Debug, PartialEq)]
pub struct InviteRecord {
    /// The invite's id: [`CreatedInvite::id`] of the invite it records.
    pub id: String,
    /// The configuration profile the invite was created from, if any.
    pub profile: Option<String>,
    /// The claims every redeemer is issued.
    pub claims: AdmissionClaims,
    pub registration: Registration,
    /// `Some(requested)` when each redeemer gets a route name (`requested` `None`: the name the
    /// subject holds, or a fresh one); `None` when the invite names no route.
    pub route_name: Option<Option<String>>,
    pub created_at: u64,
    /// Unix seconds after which it no longer redeems.
    pub expires_at: u64,
    /// How many redemptions it allowed when created.
    pub uses: u32,
    /// How many remain; `0` is used up.
    pub uses_left: u32,
    /// Each redemption, in the order recorded.
    pub redemptions: Vec<InviteRedemptionRecord>,
}

impl InviteRecord {
    /// Read `{"invites": [...]}` as the library writes it.
    pub(crate) fn list_from_json(body: &[u8]) -> Result<Vec<Self>> {
        let bad =
            |what: &str| Error::Transport(anyhow::anyhow!("the library's invite list: {what}"));
        let value: Value = serde_json::from_slice(body).map_err(|e| Error::Transport(e.into()))?;
        value["invites"]
            .as_array()
            .ok_or_else(|| bad("no invites array"))?
            .iter()
            .map(|record| {
                let text = |key: &str| record[key].as_str().map(str::to_owned);
                let number = |key: &str| {
                    record[key]
                        .as_u64()
                        .ok_or_else(|| bad(&format!("a record has no {key}")))
                };
                let redemptions = record["redemptions"]
                    .as_array()
                    .map(|all| {
                        all.iter()
                            .map(|r| {
                                let subject = r["subject"]
                                    .as_str()
                                    .and_then(|hex| hex::decode(hex).ok())
                                    .and_then(|bytes| <[u8; 32]>::try_from(bytes).ok())
                                    .ok_or_else(|| bad("a redemption has no subject"))?;
                                Ok(InviteRedemptionRecord {
                                    subject,
                                    credential_id: r["credential_id"]
                                        .as_str()
                                        .unwrap_or_default()
                                        .to_owned(),
                                    redeemed_at: r["redeemed_at"].as_u64().unwrap_or(0),
                                    route_name: r["route_name"].as_str().map(str::to_owned),
                                })
                            })
                            .collect::<Result<Vec<_>>>()
                    })
                    .transpose()?
                    .unwrap_or_default();
                Ok(Self {
                    // The library keys the record by its token hash, which is the invite's id.
                    id: text("token_hash").ok_or_else(|| bad("a record has no token_hash"))?,
                    profile: text("profile"),
                    claims: serde_json::from_value(record["claims"].clone())
                        .map_err(|_| bad("a record has unreadable claims"))?,
                    registration: serde_json::from_value(record["registration"].clone())
                        .map_err(|_| bad("a record has an unreadable registration"))?,
                    route_name: record
                        .get("route_name")
                        .filter(|r| !r.is_null())
                        .map(|r| r["requested"].as_str().map(str::to_owned)),
                    created_at: number("created_at")?,
                    expires_at: number("expires_at")?,
                    uses: number("uses")? as u32,
                    uses_left: number("uses_left")? as u32,
                    redemptions,
                })
            })
            .collect()
    }
}

/// Reported once per successful redemption, after its record is written.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InviteRedemption {
    /// The invite's id.
    pub invite: String,
    /// The profile the invite was created from, if any.
    pub profile: Option<String>,
    /// The new credential's subject: the redeemer's node key.
    pub subject: [u8; 32],
    pub credential_id: String,
    pub route_name: Option<String>,
    pub expires_at: u64,
}

/// One item of the redemption queue: a redemption, or how many the library's queue dropped.
#[derive(Clone, Debug)]
pub(crate) enum Redemption {
    Served(InviteRedemption),
    Lagged(u64),
}

impl Redemption {
    pub(crate) fn from_json(body: &[u8]) -> Result<Self> {
        let value: Value = serde_json::from_slice(body).map_err(|e| Error::Transport(e.into()))?;
        if let Some(missed) = value["lagged"].as_u64() {
            return Ok(Self::Lagged(missed));
        }
        let text = |key: &str| value[key].as_str().map(str::to_owned);
        let subject = text("subject")
            .and_then(|hex| hex::decode(hex).ok())
            .and_then(|bytes| <[u8; 32]>::try_from(bytes).ok())
            .ok_or_else(|| Error::Transport(anyhow::anyhow!("a redemption has no subject")))?;
        Ok(Self::Served(InviteRedemption {
            invite: text("invite").unwrap_or_default(),
            profile: text("profile"),
            subject,
            credential_id: text("credential_id").unwrap_or_default(),
            route_name: text("route_name"),
            expires_at: value["expires_at"].as_u64().unwrap_or(0),
        }))
    }
}

/// How many redemptions a receiver holds before it lags (native's channel capacity is the
/// issuer's; this is the SDK queue behind the library's).
pub(crate) const REDEMPTION_CAPACITY: usize = 64;

/// Successful invite redemptions, for polling instead of `on_invite_redeemed`.
pub struct InviteRedemptions {
    rx: broadcast::Receiver<Redemption>,
}

impl InviteRedemptions {
    pub(crate) fn new(rx: broadcast::Receiver<Redemption>) -> Self {
        Self { rx }
    }

    /// The next redemption. `Err(Lagged(n))` says `n` were missed (dropped by the library's
    /// queue or by this receiver falling behind); `Err(Closed)` when the server has stopped.
    pub async fn recv(&mut self) -> std::result::Result<InviteRedemption, RecvError> {
        match self.rx.recv().await? {
            Redemption::Served(redemption) => Ok(redemption),
            Redemption::Lagged(missed) => Err(RecvError::Lagged(missed)),
        }
    }

    /// The next redemption if one is queued.
    pub fn try_recv(&mut self) -> std::result::Result<InviteRedemption, TryRecvError> {
        match self.rx.try_recv()? {
            Redemption::Served(redemption) => Ok(redemption),
            Redemption::Lagged(missed) => Err(TryRecvError::Lagged(missed)),
        }
    }
}

/// What [`AsterServer::replace_policy_replicas`](crate::rpc::AsterServer::replace_policy_replicas)
/// attached policy from.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ReplicaAttachment {
    /// The fleet namespace was synchronized from this replica, which holds an ordinary admitted
    /// session.
    Synchronized([u8; 32]),
    /// No replica completed; this node serves admission from the root-authored records it
    /// already held. `error` is the last replica's failure.
    LocalCopy { error: String },
}

impl ReplicaAttachment {
    pub(crate) fn from_json(body: &[u8]) -> Result<Self> {
        let value: Value = serde_json::from_slice(body).map_err(|e| Error::Transport(e.into()))?;
        match value["attachment"].as_str() {
            Some("synchronized") => value["replica"]
                .as_str()
                .and_then(|hex| hex::decode(hex).ok())
                .and_then(|bytes| <[u8; 32]>::try_from(bytes).ok())
                .map(Self::Synchronized)
                .ok_or_else(|| {
                    Error::Transport(anyhow::anyhow!("a replica attachment has no replica"))
                }),
            Some("local_copy") => Ok(Self::LocalCopy {
                error: value["error"].as_str().unwrap_or_default().to_owned(),
            }),
            other => Err(Error::Transport(anyhow::anyhow!(
                "the library's replica attachment is {other:?}"
            ))),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_redemption_and_the_librarys_missed_count_are_both_read() {
        let subject = hex::encode([7u8; 32]);
        let body = format!(
            r#"{{"invite":"abc","profile":null,"subject":"{subject}","credential_id":"jti","route_name":"r1","expires_at":9}}"#
        );
        match Redemption::from_json(body.as_bytes()).unwrap() {
            Redemption::Served(r) => {
                assert_eq!(r.invite, "abc");
                assert_eq!(r.profile, None);
                assert_eq!(r.subject, [7u8; 32]);
                assert_eq!(r.credential_id, "jti");
                assert_eq!(r.route_name.as_deref(), Some("r1"));
                assert_eq!(r.expires_at, 9);
            }
            other => panic!("{other:?}"),
        }
        assert!(matches!(
            Redemption::from_json(br#"{"lagged":5}"#).unwrap(),
            Redemption::Lagged(5)
        ));
        assert!(
            Redemption::from_json(br#"{"invite":"x"}"#).is_err(),
            "no subject"
        );
    }

    #[tokio::test]
    async fn the_receiver_reports_the_librarys_missed_count_and_its_own() {
        let (tx, rx) = broadcast::channel(2);
        let mut receiver = InviteRedemptions::new(rx);
        tx.send(Redemption::Lagged(3)).unwrap();
        assert!(matches!(receiver.recv().await, Err(RecvError::Lagged(3))));
        assert!(matches!(receiver.try_recv(), Err(TryRecvError::Empty)));
        let item = |n: u8| {
            Redemption::Served(InviteRedemption {
                invite: n.to_string(),
                profile: None,
                subject: [n; 32],
                credential_id: String::new(),
                route_name: None,
                expires_at: 0,
            })
        };
        for n in 1..=4 {
            tx.send(item(n)).unwrap();
        }
        // Two fit; the receiver fell behind by two.
        assert!(matches!(receiver.recv().await, Err(RecvError::Lagged(2))));
        assert_eq!(receiver.recv().await.unwrap().invite, "3");
        drop(tx);
        assert_eq!(receiver.recv().await.unwrap().invite, "4");
        assert!(matches!(receiver.recv().await, Err(RecvError::Closed)));
    }

    #[test]
    fn the_replica_attachment_reads_both_outcomes() {
        let replica = hex::encode([9u8; 32]);
        assert_eq!(
            ReplicaAttachment::from_json(
                format!(r#"{{"attachment":"synchronized","replica":"{replica}"}}"#).as_bytes()
            )
            .unwrap(),
            ReplicaAttachment::Synchronized([9u8; 32])
        );
        assert_eq!(
            ReplicaAttachment::from_json(br#"{"attachment":"local_copy","error":"boom"}"#).unwrap(),
            ReplicaAttachment::LocalCopy {
                error: "boom".into()
            }
        );
        assert!(ReplicaAttachment::from_json(br#"{"attachment":"?"}"#).is_err());
    }

    #[test]
    fn an_invite_sends_only_what_was_set() {
        let request: Value =
            serde_json::from_slice(&Invite::new(AdmissionClaims::default()).to_json().unwrap())
                .unwrap();
        let keys: Vec<_> = request.as_object().unwrap().keys().cloned().collect();
        assert_eq!(
            keys,
            ["claims", "registration"],
            "the library's defaults apply"
        );
        let request: Value = serde_json::from_slice(
            &Invite::new(AdmissionClaims::default())
                .uses(3)
                .expires_in(Duration::from_secs(90))
                .route_name(Some("r"))
                .profile("p")
                .to_json()
                .unwrap(),
        )
        .unwrap();
        assert_eq!(request["uses"], 3);
        assert_eq!(request["ttl_secs"], 90);
        assert_eq!(request["route_name"]["requested"], "r");
        assert_eq!(request["profile"], "p");
    }
}
