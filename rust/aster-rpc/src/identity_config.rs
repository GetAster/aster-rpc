//! The `[identity]` and `[remote_config]` settings of `AsterConfig`: who may forward a user's
//! identity to this node, which token issuers it trusts, and the limits on both (native:
//! `AsterConfig::identity_*`, `TrustedIssuer`).
//!
//! The library is the parser and the validator: a configuration loaded from a file or the
//! environment arrives through `aster_config_identity` (the section's ABI struct), and a built one
//! is written with `aster_config_set_identity`. The values are validated as a whole (issuer
//! audiences and ranges) when a server starts on the node, as `AsterServer` does natively, so a
//! wrong value is `InvalidArgument` at start.
//!
//! Not here: `[identity.publisher]` (the issuer-key publisher; carried through a loaded
//! configuration as the library's JSON, with no typed form until `rpc::identity` is in scope,
//! spec decision 21), `identity_file` beyond the path, `ConfigSource` and the `SETTING_*` keys
//! (what `aster.ops.NodeConfig` `get` reports: `node_config` is later, decision 21), and the
//! `[metrics] client_peer_labels` switch (the ABI's metrics section has no slot for it).

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

/// The default longest `exp - iat` a trusted issuer's tokens may have: one hour.
pub const DEFAULT_PROVIDER_TOKEN_LIFETIME_SECS: u64 = 3600;
/// The default longest lifetime of an edge-minted token: five minutes.
pub const DEFAULT_EDGE_TOKEN_MAX_LIFETIME_SECS: u64 = 300;
/// The default clock leeway applied to `iat` and `nbf`: 60 seconds.
pub const DEFAULT_CLOCK_LEEWAY_SECS: u64 = 60;
/// The default oldest key set a node accepts from a publisher: 48 hours.
pub const DEFAULT_MAX_KEY_SET_AGE_SECS: u64 = 172_800;

fn default_provider_token_lifetime() -> u64 {
    DEFAULT_PROVIDER_TOKEN_LIFETIME_SECS
}

/// An external token issuer (an identity provider) whose tokens a gateway may forward to this
/// node. Same JSON as `[[identity.trusted_issuers]]` / `ASTER_IDENTITY_TRUSTED_ISSUERS`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TrustedIssuer {
    /// The exact `iss` claim.
    pub iss: String,
    /// Accepted `aud` values. Required: an issuer without one fails start-up.
    pub audiences: Vec<String>,
    /// The claim roles are read from: an array of strings, or one string of space-separated
    /// values (e.g. `scope`). Unset: the issuer's tokens grant no roles.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub roles_claim: Option<String>,
    /// Claim value → Aster role. Values without a mapping are dropped.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub role_map: BTreeMap<String, String>,
    /// Longest `exp - iat` accepted.
    #[serde(default = "default_provider_token_lifetime")]
    pub max_token_lifetime_secs: u64,
    /// Whether this issuer's tokens may be bound to the caller (`cnf.jkt`) instead of forwarded
    /// by a gateway.
    #[serde(default, skip_serializing_if = "CallerBinding::is_off")]
    pub caller_binding: CallerBinding,
}

/// How a trusted issuer's caller-bound tokens are treated. A token is caller-bound when its
/// `cnf.jkt` is the RFC 7638 thumbprint of the transport-authenticated peer's node key.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum CallerBinding {
    /// Every token needs a gateway (and a bound one must be bound to it).
    #[default]
    Off,
    /// Bound tokens are accepted from their key; unbound ones need a gateway.
    Accept,
    /// Only tokens bound to the calling peer are accepted.
    Require,
}

impl CallerBinding {
    fn is_off(&self) -> bool {
        *self == Self::Off
    }
}

impl TrustedIssuer {
    /// An issuer `iss` whose tokens are accepted for `audiences`, with no role mapping.
    pub fn new<I, S>(iss: impl Into<String>, audiences: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        Self {
            iss: iss.into(),
            audiences: audiences.into_iter().map(Into::into).collect(),
            roles_claim: None,
            role_map: BTreeMap::new(),
            max_token_lifetime_secs: DEFAULT_PROVIDER_TOKEN_LIFETIME_SECS,
            caller_binding: CallerBinding::Off,
        }
    }

    /// Whether this issuer's tokens may be bound to the caller.
    pub fn caller_binding(mut self, mode: CallerBinding) -> Self {
        self.caller_binding = mode;
        self
    }

    /// The claim roles are read from.
    pub fn roles_claim(mut self, claim: impl Into<String>) -> Self {
        self.roles_claim = Some(claim.into());
        self
    }

    /// Map a claim value to an Aster role.
    pub fn map_role(mut self, claim_value: impl Into<String>, role: impl Into<String>) -> Self {
        self.role_map.insert(claim_value.into(), role.into());
        self
    }

    /// The longest `exp - iat` accepted.
    pub fn max_token_lifetime_secs(mut self, secs: u64) -> Self {
        self.max_token_lifetime_secs = secs;
        self
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The JSON the native facade reads and writes for an issuer.
    #[test]
    fn an_issuer_is_the_native_json_and_its_defaults_are_left_out() {
        let issuer = TrustedIssuer::new("https://idp", ["client"])
            .roles_claim("scope")
            .map_role("admin", "ops.admin")
            .caller_binding(CallerBinding::Accept);
        let json = serde_json::to_value(&issuer).expect("serializes");
        assert_eq!(
            json,
            serde_json::json!({
                "iss": "https://idp",
                "audiences": ["client"],
                "roles_claim": "scope",
                "role_map": { "admin": "ops.admin" },
                "max_token_lifetime_secs": 3600,
                "caller_binding": "accept",
            })
        );
        let plain = serde_json::to_value(TrustedIssuer::new("i", ["a"])).expect("serializes");
        assert!(plain.get("caller_binding").is_none() && plain.get("roles_claim").is_none());
        let back: TrustedIssuer = serde_json::from_value(json).expect("reads");
        assert_eq!(back, issuer);
        assert!(
            serde_json::from_str::<TrustedIssuer>(r#"{"iss":"i","audiences":[],"x":1}"#).is_err()
        );
    }
}
