//! The forwarded identity of a call a gateway made on behalf of a user
//! ([`CallContext::on_behalf_of`](super::CallContext::on_behalf_of)), as the library verified it.
//!
//! The library reads it (`aster_dispatch_on_behalf_of`): a call that was not forwarded has none, and the library produces one only for a token that
//! passed verification (issuer, signature, audience, lifetime). The SDK never reads identity
//! from the call's metadata. The principal is `iss|sub` (a wire contract); who
//! *acted* for it is [`actor`](ForwardedIdentity::actor), which for a gateway-forwarded call is
//! the gateway and for a caller-bound token the token's `act.sub` or the peer, not the
//! principal. Only what the library reports is here: issuers, settings and token minting
//! types are not included in this release.

/// The metadata key a forwarded user token travels in .
pub const ON_BEHALF_OF_METADATA: &str = "aster-on-behalf-of";

use std::sync::Arc;

use serde_json::{Map, Value};

/// A forwarded user identity, verified for one call.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ForwardedIdentity {
    principal: String,
    actor: String,
    actor_vouched_by: Option<String>,
    actor_asserted: bool,
    caller_bound: bool,
    issuer: String,
    subject: String,
    roles: Vec<String>,
    auth_methods: Vec<String>,
    jti: String,
    expires_at: u64,
    claims: Arc<Map<String, Value>>,
}

impl ForwardedIdentity {
    /// Read the library's k/v list (`iss`, `sub`, `jti`, `exp`, then `binding`, `actor`,
    /// `actor_vouched_by`, `actor_asserted`, one `amr` per sign-in method, `claims`). `roles` are
    /// the call's `aster.role` attribute, which is what the token's roles became. A reader
    /// ignores keys it does not know; a list without `iss` or `sub` is not a forwarded identity.
    pub(crate) fn from_kv(kv: &[(String, String)], roles: Vec<String>) -> Option<Self> {
        let get = |key: &str| kv.iter().find(|(k, _)| k == key).map(|(_, v)| v.as_str());
        let (issuer, subject) = (get("iss")?, get("sub")?);
        let claims = get("claims")
            .and_then(|c| serde_json::from_str::<Map<String, Value>>(c).ok())
            .unwrap_or_default();
        Some(ForwardedIdentity {
            principal: format!("{issuer}|{subject}"),
            actor: get("actor").unwrap_or_default().to_owned(),
            actor_vouched_by: get("actor_vouched_by").map(str::to_owned),
            actor_asserted: get("actor_asserted") == Some("1"),
            caller_bound: get("binding") == Some("caller"),
            issuer: issuer.to_owned(),
            subject: subject.to_owned(),
            roles,
            auth_methods: kv
                .iter()
                .filter(|(k, _)| k == "amr")
                .map(|(_, v)| v.clone())
                .collect(),
            jti: get("jti").unwrap_or_default().to_owned(),
            expires_at: get("exp").and_then(|e| e.parse().ok()).unwrap_or(0),
            claims: Arc::new(claims),
        })
    }

    /// Every claim of the verified token, as signed. Shared, not copied per call; read-only.
    pub fn claims(&self) -> &Map<String, Value> {
        &self.claims
    }
    /// `iss|sub`: the user's stable identity.
    pub fn principal(&self) -> &str {
        &self.principal
    }
    /// Who acted for the principal. Forwarded by a gateway: the gateway (its node id, the
    /// transport peer). Caller-bound: the token's `act.sub`, or the peer's node id when the
    /// token names no actor.
    pub fn actor(&self) -> &str {
        &self.actor
    }
    /// Caller-bound tokens: the client that obtained the token for the actor and so vouched for
    /// it. The actor is recorded as vouched for, never as verified.
    pub fn actor_vouched_by(&self) -> Option<&str> {
        self.actor_vouched_by.as_deref()
    }
    /// Caller-bound tokens: the actor was named by the client rather than proven by an actor
    /// token.
    pub fn actor_asserted(&self) -> bool {
        self.actor_asserted
    }
    /// Whether the token was bound to the calling peer's key rather than forwarded by a gateway.
    pub fn caller_bound(&self) -> bool {
        self.caller_bound
    }
    /// `"caller"` or `"gateway"`: how the identity reached this call, for the audit.
    pub fn binding(&self) -> &'static str {
        if self.caller_bound {
            "caller"
        } else {
            "gateway"
        }
    }
    /// The token's `iss`. For an edge-minted token, the edge's node id.
    pub fn issuer(&self) -> &str {
        &self.issuer
    }
    /// The token's `sub`.
    pub fn subject(&self) -> &str {
        &self.subject
    }
    /// The token's roles, sorted: what Gate 3 checked.
    pub fn roles(&self) -> &[String] {
        &self.roles
    }
    /// The token's `amr`: how the user signed in.
    pub fn auth_methods(&self) -> &[String] {
        &self.auth_methods
    }
    /// The token's `jti`.
    pub fn jti(&self) -> &str {
        &self.jti
    }
    /// The token's `exp`, in Unix seconds.
    pub fn expires_at(&self) -> u64 {
        self.expires_at
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn kv(pairs: &[(&str, &str)]) -> Vec<(String, String)> {
        pairs
            .iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect()
    }

    #[test]
    fn a_gateway_forwarded_list_names_the_gateway_as_actor_and_iss_sub_as_principal() {
        let id = ForwardedIdentity::from_kv(
            &kv(&[
                ("iss", "https://idp.example"),
                ("sub", "alice"),
                ("jti", ""),
                ("exp", "1800000000"),
                ("binding", "gateway"),
                ("actor", "gatewaynodeid"),
                ("actor_asserted", "0"),
                ("amr", "webauthn"),
                ("amr", "pwd"),
                ("claims", r#"{"tenant":"t1"}"#),
                ("added_later", "ignored"),
            ]),
            vec!["ops.read".into()],
        )
        .expect("a forwarded identity");
        assert_eq!(id.principal(), "https://idp.example|alice");
        assert_eq!(id.actor(), "gatewaynodeid");
        assert_eq!(id.binding(), "gateway");
        assert!(!id.caller_bound() && !id.actor_asserted());
        assert_eq!(id.actor_vouched_by(), None);
        assert_eq!(id.auth_methods(), ["webauthn", "pwd"]);
        assert_eq!(id.expires_at(), 1_800_000_000);
        assert_eq!(id.claims()["tenant"], "t1");
        assert_eq!(id.roles(), ["ops.read"]);
    }

    #[test]
    fn a_caller_bound_list_names_the_token_actor_and_who_vouched_for_it() {
        let id = ForwardedIdentity::from_kv(
            &kv(&[
                ("iss", "i"),
                ("sub", "s"),
                ("jti", "j1"),
                ("exp", "5"),
                ("binding", "caller"),
                ("actor", "agent:a@node"),
                ("actor_vouched_by", "client-1"),
                ("actor_asserted", "1"),
            ]),
            Vec::new(),
        )
        .expect("a forwarded identity");
        assert_eq!(id.binding(), "caller");
        assert!(id.caller_bound() && id.actor_asserted());
        assert_eq!(id.actor(), "agent:a@node");
        assert_eq!(id.actor_vouched_by(), Some("client-1"));
        assert_eq!(id.jti(), "j1");
        // The principal is not the actor.
        assert_ne!(id.principal(), id.actor());
    }

    #[test]
    fn a_list_without_an_issuer_and_subject_is_not_a_forwarded_identity() {
        assert!(ForwardedIdentity::from_kv(&[], Vec::new()).is_none());
        assert!(ForwardedIdentity::from_kv(&kv(&[("iss", "i")]), Vec::new()).is_none());
    }
}
