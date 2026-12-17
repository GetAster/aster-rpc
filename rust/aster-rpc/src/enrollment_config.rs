//! The `[trust]` and `[enrollment]` settings as typed values, and their builder forms
//! (and the trust fields of [`AsterConfig`](crate::AsterConfig)).
//!
//! The library is the parser and the validator. A configuration loaded from a file or the
//! environment arrives as the library's trust JSON (`aster_config_enrollment_from_toml` /
//! `_from_env`), which is read into these types; a configuration built in code is turned into
//! the same JSON, so there is one path to the library and the library checks the
//! whole plan before anything starts (an error is `InvalidArgument` naming the setting, and
//! nothing runs open). Enrollment stays declarative here: custom
//! `AdmissionPolicy` implementations are not supported.
//!
//! `[foreign]` is carried through as the library printed it (a loaded configuration keeps it,
//! a built one has none): it has no typed form in this release.

use std::collections::BTreeMap;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::config::AsterConfig;
use crate::error::{Error, Result};
use crate::id::PublicKey;

/// The default claim attribute whose comma-separated value lists the peer's roles
/// (`aster.role`, the attribute Gate 3 reads).
pub const DEFAULT_ROLE_ATTRIBUTE: &str = "aster.role";

/// Enrollment for an `AsterServer` or `AsterClient`: which root to trust, this node's credential,
/// where policy comes from, who is admitted, and how verified claims become Gate-3 roles.
///
/// Off unless [`AsterConfig::is_enrollment_enabled`]. Once enabled, every value is validated when
/// the server or client starts and any error stops the start: enrollment never degrades to an
/// open node.
///
/// What belongs to the root and to this node's identity lives in `[trust]`, on
/// [`AsterConfig`]: the trusted root (`root_pubkey` / `root_pubkey_file`), its rotation pin
/// (`next_root_commitment`, `root_seq`, `root_rotations`) and this node's credential
/// (`enrollment_credential_file` / `enrollment_credential_chain`). This section holds the rest.
#[derive(Clone, Default, PartialEq)]
pub struct EnrollmentConfig {
    /// Force enrollment on or off. `None` (the default) enables it exactly when
    /// [`audience`](Self::audience), [`fleet_namespace`](Self::fleet_namespace), the issuer
    /// delegation, an invite or a credential (`[trust]`) is set, so a half-written configuration
    /// fails validation rather than running open.
    ///
    /// TOML `enabled`; env `ASTER_ENROLLMENT_ENABLED`.
    pub enabled: Option<bool>,
    /// The fleet audience the verifier and policy stores pin; credentials must name it.
    /// Required. TOML `audience`; env `ASTER_ENROLLMENT_AUDIENCE`.
    pub audience: Option<String>,
    /// The fleet policy namespace (64 hex characters). Required. TOML `fleet_namespace`; env
    /// `ASTER_ENROLLMENT_FLEET_NAMESPACE`.
    pub fleet_namespace: Option<String>,
    /// Durable policy state (denials and revision watermarks). Default:
    /// `<storage path>/enrollment.json` on a persistent node. A server with neither refuses to
    /// start; a client uses a temporary file. TOML `state_path`.
    pub state_path: Option<PathBuf>,
    /// Policy replicas to enroll with and synchronize the fleet namespace from at start:
    /// `aster1…` tickets or 64-hex node ids. Empty on a server means it holds the fleet
    /// namespace itself. TOML `replicas`; env `ASTER_ENROLLMENT_REPLICAS` (comma-separated).
    pub replicas: Vec<String>,
    /// A file holding the fleet read ticket to synchronize from when a replica admits this node
    /// but offers none. Needs `replicas`. TOML `policy_ticket_file`.
    pub policy_ticket_file: Option<PathBuf>,
    /// Admission policy, as the `PolicyConfig` tree (`"tolerate_stale_policy"`,
    /// `{ all_of = [{ scope = "ops" }, "tolerate_stale_policy"] }`, …), kept as JSON. `None`
    /// admits any peer with a valid credential from the root, subject to every known
    /// revocation. TOML `policy`; env `ASTER_ENROLLMENT_POLICY` (JSON).
    pub policy: Option<Value>,
    /// Refuse to start on a clock the kernel reports unsynchronized (Linux).
    pub require_synchronized_clock: bool,
    /// Activation leeway for `iat`/`nbf` in seconds (default 60, at most 300).
    pub activation_leeway_secs: Option<u64>,
    /// Handshake, policy and synchronization limits (`[enrollment.limits]`).
    pub limits: EnrollmentLimits,
    /// How verified claims become Gate-3 attributes (`[enrollment.roles]`).
    pub roles: RoleMappingConfig,
    /// Serve `aster.enrollment.IssuerV1` as a delegated issuer holding this delegation chain.
    /// Server only. TOML `[enrollment.issuer] delegation_file`.
    pub issuer_delegation_file: Option<PathBuf>,
    /// Lifetime of the credentials this issuer signs, in seconds (default 24 h, shortened to the
    /// delegation). TOML `[enrollment.issuer] lifetime`.
    pub issuer_lifetime_secs: Option<u64>,
    /// The issuer this node renews its credential from: an `aster1…` ticket or 64-hex node id.
    pub renew_from: Option<String>,
    /// Renewal switch. `None` renews from [`renew_from`](Self::renew_from) when set, and
    /// otherwise a client renews from the server it connects to when that server signed its
    /// credential. `Some(false)` never renews.
    pub renew: Option<bool>,
    /// Client only: synchronize the fleet namespace the server offers after enrolling (default
    /// `true`).
    pub synchronize: Option<bool>,
    /// Server only: named invite profiles, `[enrollment.invites.<name>]` (needs the issuer
    /// delegation). TOML only.
    pub invites: BTreeMap<String, InviteProfileConfig>,
    /// An `aster1…` invite ticket, for a client or a server joining a fleet. With no credential
    /// held, the node redeems it with the ticket's node before enrolling.
    pub invite: Option<String>,
}

/// Every field, except that an invite ticket (a bearer secret) is redacted.
impl std::fmt::Debug for EnrollmentConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("EnrollmentConfig")
            .field("enabled", &self.enabled)
            .field("audience", &self.audience)
            .field("fleet_namespace", &self.fleet_namespace)
            .field("state_path", &self.state_path)
            .field("replicas", &self.replicas)
            .field("policy_ticket_file", &self.policy_ticket_file)
            .field("policy", &self.policy)
            .field(
                "require_synchronized_clock",
                &self.require_synchronized_clock,
            )
            .field("activation_leeway_secs", &self.activation_leeway_secs)
            .field("limits", &self.limits)
            .field("roles", &self.roles)
            .field("issuer_delegation_file", &self.issuer_delegation_file)
            .field("issuer_lifetime_secs", &self.issuer_lifetime_secs)
            .field("renew_from", &self.renew_from)
            .field("renew", &self.renew)
            .field("synchronize", &self.synchronize)
            .field("invites", &self.invites)
            .field("invite", &self.invite.as_ref().map(|_| "<redacted>"))
            .finish()
    }
}

impl EnrollmentConfig {
    /// Whether this section sets a value that only means something with enrollment on.
    pub(crate) fn defines_enrollment(&self) -> bool {
        self.audience.is_some()
            || self.fleet_namespace.is_some()
            || self.issuer_delegation_file.is_some()
            || self.invite.is_some()
    }
}

/// A claim attribute value in an invite profile (the typed attribute an issued credential
/// carries).
#[derive(Clone, Debug, PartialEq)]
pub enum InviteAttributeValue {
    Bool(bool),
    Int(i64),
    Float(f64),
    String(String),
}

/// `[enrollment.invites.<name>]`: what an invite created from this profile issues. Claims listed
/// here are complete sets: an absent `scopes` is no scopes, not unknown.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct InviteProfileConfig {
    pub scopes: Vec<String>,
    pub tags: Vec<String>,
    pub attributes: BTreeMap<String, InviteAttributeValue>,
    /// `"ephemeral"` (default) or `"persistent"`.
    pub registration: Option<String>,
    pub ttl_secs: Option<u64>,
    pub uses: Option<u32>,
    pub route_name: bool,
}

/// `[enrollment.issuer.naming]`: the issuer's route-name allocator, held in
/// [`AsterConfig::issuer_naming`]. Server only; needs the issuer delegation, which must grant the
/// attribute key `aster.route.name`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct IssuerNamingConfig {
    /// The naming scope, a DNS label (default `default`).
    pub scope: Option<String>,
    /// Seconds a renamed node's old name stays reserved (default 7 days).
    pub rename_grace_secs: Option<u64>,
    /// Seconds a removed node's name stays reserved (default 30 days).
    pub remove_cooldown_secs: Option<u64>,
    /// Names no node may hold, added to the built-in list.
    pub reserved: Vec<String>,
}

/// `[enrollment.limits]`: overrides of the Enrollment defaults; omitted values keep them.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct EnrollmentLimits {
    pub handshake_timeout_ms: Option<u64>,
    pub step_timeout_ms: Option<u64>,
    pub policy_timeout_ms: Option<u64>,
    /// How often established sessions are re-evaluated against the fleet policy (default
    /// 15 000).
    pub reconciliation_interval_ms: Option<u64>,
    pub max_admitted_peers: Option<u64>,
    /// Bound on synchronizing the fleet namespace from a replica (default 15 000).
    pub sync_timeout_ms: Option<u64>,
    /// Opt-in start budget for a restart that holds a local fleet copy; absent
    /// or 0 is off.
    pub local_copy_start_budget_ms: Option<u64>,
}

/// `[enrollment.roles]`: how a peer's verified claims become the attributes Gate 3 checks
/// `requires` against.
///
/// The peer's roles are the union of the comma-separated value of the string claim attribute
/// [`attribute`](Self::attribute) (default `aster.role`), every verified scope when
/// [`scopes_as_roles`](Self::scopes_as_roles), and the roles [`scopes`](Self::scopes) and
/// [`tags`](Self::tags) map each verified scope or tag to.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RoleMappingConfig {
    /// Claim attribute listing roles; an empty string disables it.
    pub attribute: String,
    /// Treat each verified scope as a role.
    pub scopes_as_roles: bool,
    /// Scope → roles. TOML `[enrollment.roles.scopes]`.
    pub scopes: BTreeMap<String, Vec<String>>,
    /// Tag → roles. TOML `[enrollment.roles.tags]`.
    pub tags: BTreeMap<String, Vec<String>>,
    /// Pass the other claim attributes through.
    pub include_attributes: bool,
}

impl Default for RoleMappingConfig {
    fn default() -> Self {
        Self {
            attribute: DEFAULT_ROLE_ATTRIBUTE.into(),
            scopes_as_roles: false,
            scopes: BTreeMap::new(),
            tags: BTreeMap::new(),
            include_attributes: true,
        }
    }
}

// ------------------------------------------------------------------ the JSON --

/// The library's trust JSON (`ffi/src/enrollment.rs`, `TrustJson`): every field optional,
/// unknown fields refused.
#[derive(Serialize, Deserialize, Default, Debug, PartialEq)]
#[serde(default, deny_unknown_fields)]
struct TrustJson {
    root_pubkey: Option<String>,
    root_pubkey_file: Option<String>,
    next_root_commitment: Option<String>,
    root_seq: u64,
    root_rotations: Vec<String>,
    enrollment_credential_file: Option<String>,
    enrollment_credential_chain: Option<String>,
    enrollment: EnrollmentJson,
    /// Carried as the library printed it.
    #[serde(skip_serializing_if = "Option::is_none")]
    foreign: Option<Value>,
}

#[derive(Serialize, Deserialize, Default, Debug, PartialEq)]
#[serde(default, deny_unknown_fields)]
struct EnrollmentJson {
    enabled: Option<bool>,
    audience: Option<String>,
    fleet_namespace: Option<String>,
    state_path: Option<String>,
    replicas: Vec<String>,
    policy_ticket_file: Option<String>,
    policy: Option<Value>,
    require_synchronized_clock: bool,
    activation_leeway_secs: Option<u64>,
    limits: LimitsJson,
    roles: RolesJson,
    issuer_delegation_file: Option<String>,
    issuer_lifetime_secs: Option<u64>,
    issuer_naming: Option<IssuerNamingJson>,
    renew_from: Option<String>,
    renew: Option<bool>,
    synchronize: Option<bool>,
    invites: BTreeMap<String, InviteProfileJson>,
    invite: Option<String>,
}

#[derive(Serialize, Deserialize, Default, Debug, PartialEq)]
#[serde(default, deny_unknown_fields)]
struct InviteProfileJson {
    scopes: Vec<String>,
    tags: Vec<String>,
    attributes: BTreeMap<String, Value>,
    registration: Option<String>,
    ttl_secs: Option<u64>,
    uses: Option<u32>,
    route_name: bool,
}

#[derive(Serialize, Deserialize, Default, Debug, PartialEq)]
#[serde(default, deny_unknown_fields)]
struct IssuerNamingJson {
    scope: Option<String>,
    rename_grace_secs: Option<u64>,
    remove_cooldown_secs: Option<u64>,
    reserved: Vec<String>,
}

#[derive(Serialize, Deserialize, Default, Debug, PartialEq)]
#[serde(default, deny_unknown_fields)]
struct LimitsJson {
    handshake_timeout_ms: Option<u64>,
    step_timeout_ms: Option<u64>,
    policy_timeout_ms: Option<u64>,
    reconciliation_interval_ms: Option<u64>,
    max_admitted_peers: Option<u64>,
    sync_timeout_ms: Option<u64>,
    local_copy_start_budget_ms: Option<u64>,
}

#[derive(Serialize, Deserialize, Default, Debug, PartialEq)]
#[serde(default, deny_unknown_fields)]
struct RolesJson {
    attribute: Option<String>,
    scopes_as_roles: bool,
    scopes: BTreeMap<String, Vec<String>>,
    tags: BTreeMap<String, Vec<String>>,
    include_attributes: Option<bool>,
}

fn opt_path(path: &Option<String>) -> Option<PathBuf> {
    path.as_deref()
        .map(str::trim)
        .filter(|p| !p.is_empty())
        .map(PathBuf::from)
}

fn opt_text(text: &Option<String>) -> Option<String> {
    text.as_deref()
        .map(str::trim)
        .filter(|t| !t.is_empty())
        .map(str::to_string)
}

fn path_text(path: &Option<PathBuf>) -> Option<String> {
    path.as_ref().map(|p| p.display().to_string())
}

fn attribute_json(value: &InviteAttributeValue) -> Value {
    match value {
        InviteAttributeValue::Bool(v) => json!(v),
        InviteAttributeValue::Int(v) => json!(v),
        InviteAttributeValue::Float(v) => json!(v),
        InviteAttributeValue::String(v) => json!(v),
    }
}

fn attribute_from_json(profile: &str, key: &str, value: Value) -> Result<InviteAttributeValue> {
    Ok(match value {
        Value::Bool(v) => InviteAttributeValue::Bool(v),
        Value::String(v) => InviteAttributeValue::String(v),
        Value::Number(n) => match (n.as_i64(), n.as_f64()) {
            (Some(v), _) => InviteAttributeValue::Int(v),
            (None, Some(v)) => InviteAttributeValue::Float(v),
            _ => {
                return Err(Error::InvalidArgument(format!(
                    "invites.{profile}: attribute {key:?} is out of range"
                )))
            }
        },
        _ => {
            return Err(Error::InvalidArgument(format!(
                "invites.{profile}: attribute {key:?} must be a boolean, number or string"
            )))
        }
    })
}

impl TrustJson {
    fn from_config(config: &AsterConfig) -> Self {
        let e = &config.enrollment;
        let l = &e.limits;
        Self {
            root_pubkey: config.root_pubkey.as_ref().map(PublicKey::to_hex),
            root_pubkey_file: path_text(&config.root_pubkey_file),
            next_root_commitment: config.next_root_commitment.clone(),
            root_seq: config.root_seq,
            root_rotations: config.root_rotations.clone(),
            enrollment_credential_file: path_text(&config.enrollment_credential_file),
            enrollment_credential_chain: config.enrollment_credential_chain.clone(),
            foreign: config.foreign_json.clone(),
            enrollment: EnrollmentJson {
                enabled: e.enabled,
                audience: e.audience.clone(),
                fleet_namespace: e.fleet_namespace.clone(),
                state_path: path_text(&e.state_path),
                replicas: e.replicas.clone(),
                policy_ticket_file: path_text(&e.policy_ticket_file),
                policy: e.policy.clone(),
                require_synchronized_clock: e.require_synchronized_clock,
                activation_leeway_secs: e.activation_leeway_secs,
                limits: LimitsJson {
                    handshake_timeout_ms: l.handshake_timeout_ms,
                    step_timeout_ms: l.step_timeout_ms,
                    policy_timeout_ms: l.policy_timeout_ms,
                    reconciliation_interval_ms: l.reconciliation_interval_ms,
                    max_admitted_peers: l.max_admitted_peers,
                    sync_timeout_ms: l.sync_timeout_ms,
                    local_copy_start_budget_ms: l.local_copy_start_budget_ms,
                },
                roles: RolesJson {
                    attribute: Some(e.roles.attribute.clone()),
                    scopes_as_roles: e.roles.scopes_as_roles,
                    scopes: e.roles.scopes.clone(),
                    tags: e.roles.tags.clone(),
                    include_attributes: Some(e.roles.include_attributes),
                },
                issuer_delegation_file: path_text(&e.issuer_delegation_file),
                issuer_lifetime_secs: e.issuer_lifetime_secs,
                issuer_naming: config.issuer_naming.as_ref().map(|n| IssuerNamingJson {
                    scope: n.scope.clone(),
                    rename_grace_secs: n.rename_grace_secs,
                    remove_cooldown_secs: n.remove_cooldown_secs,
                    reserved: n.reserved.clone(),
                }),
                renew_from: e.renew_from.clone(),
                renew: e.renew,
                synchronize: e.synchronize,
                invites: e
                    .invites
                    .iter()
                    .map(|(name, p)| {
                        (
                            name.clone(),
                            InviteProfileJson {
                                scopes: p.scopes.clone(),
                                tags: p.tags.clone(),
                                attributes: p
                                    .attributes
                                    .iter()
                                    .map(|(k, v)| (k.clone(), attribute_json(v)))
                                    .collect(),
                                registration: p.registration.clone(),
                                ttl_secs: p.ttl_secs,
                                uses: p.uses,
                                route_name: p.route_name,
                            },
                        )
                    })
                    .collect(),
                invite: e.invite.clone(),
            },
        }
    }

    /// Replace `config`'s trust and enrollment settings with these.
    fn apply(self, config: &mut AsterConfig) -> Result<()> {
        config.root_pubkey = match opt_text(&self.root_pubkey) {
            None => None,
            Some(hex) => Some(PublicKey::from_hex(&hex).map_err(|_| {
                Error::InvalidArgument("root_pubkey: expected 64 hex characters".into())
            })?),
        };
        config.root_pubkey_file = opt_path(&self.root_pubkey_file);
        config.next_root_commitment = opt_text(&self.next_root_commitment);
        config.root_seq = self.root_seq;
        config.root_rotations = self.root_rotations;
        config.enrollment_credential_file = opt_path(&self.enrollment_credential_file);
        // Not trimmed to empty-means-unset: the library refuses a non-chain value with a hint,
        // and an empty one is "no credential".
        config.enrollment_credential_chain = self
            .enrollment_credential_chain
            .filter(|chain| !chain.trim().is_empty());
        config.foreign_json = self.foreign;
        let e = self.enrollment;
        let l = e.limits;
        let defaults = RoleMappingConfig::default();
        config.issuer_naming = e.issuer_naming.map(|n| IssuerNamingConfig {
            scope: opt_text(&n.scope),
            rename_grace_secs: n.rename_grace_secs,
            remove_cooldown_secs: n.remove_cooldown_secs,
            reserved: n
                .reserved
                .into_iter()
                .map(|r| r.trim().to_string())
                .filter(|r| !r.is_empty())
                .collect(),
        });
        let mut invites = BTreeMap::new();
        for (name, profile) in e.invites {
            let mut attributes = BTreeMap::new();
            for (key, value) in profile.attributes {
                let value = attribute_from_json(&name, &key, value)?;
                attributes.insert(key, value);
            }
            invites.insert(
                name,
                InviteProfileConfig {
                    scopes: profile.scopes,
                    tags: profile.tags,
                    attributes,
                    registration: opt_text(&profile.registration),
                    ttl_secs: profile.ttl_secs,
                    uses: profile.uses,
                    route_name: profile.route_name,
                },
            );
        }
        config.enrollment = EnrollmentConfig {
            enabled: e.enabled,
            audience: opt_text(&e.audience),
            fleet_namespace: opt_text(&e.fleet_namespace),
            state_path: opt_path(&e.state_path),
            replicas: e
                .replicas
                .into_iter()
                .map(|r| r.trim().to_string())
                .filter(|r| !r.is_empty())
                .collect(),
            policy_ticket_file: opt_path(&e.policy_ticket_file),
            policy: e.policy.filter(|p| !p.is_null()),
            require_synchronized_clock: e.require_synchronized_clock,
            activation_leeway_secs: e.activation_leeway_secs,
            limits: EnrollmentLimits {
                handshake_timeout_ms: l.handshake_timeout_ms,
                step_timeout_ms: l.step_timeout_ms,
                policy_timeout_ms: l.policy_timeout_ms,
                reconciliation_interval_ms: l.reconciliation_interval_ms,
                max_admitted_peers: l.max_admitted_peers,
                sync_timeout_ms: l.sync_timeout_ms,
                local_copy_start_budget_ms: l.local_copy_start_budget_ms,
            },
            roles: RoleMappingConfig {
                attribute: e
                    .roles
                    .attribute
                    .map(|a| a.trim().to_string())
                    .unwrap_or(defaults.attribute),
                scopes_as_roles: e.roles.scopes_as_roles,
                scopes: e.roles.scopes,
                tags: e.roles.tags,
                include_attributes: e
                    .roles
                    .include_attributes
                    .unwrap_or(defaults.include_attributes),
            },
            issuer_delegation_file: opt_path(&e.issuer_delegation_file),
            issuer_lifetime_secs: e.issuer_lifetime_secs,
            renew_from: opt_text(&e.renew_from),
            renew: e.renew,
            synchronize: e.synchronize,
            invites,
            invite: opt_text(&e.invite),
        };
        Ok(())
    }
}

impl AsterConfig {
    /// Read the library's trust JSON (what a file or the environment resolved to) into this
    /// configuration's trust and enrollment settings.
    pub(crate) fn apply_trust_json(&mut self, bytes: &[u8]) -> Result<()> {
        let trust: TrustJson = serde_json::from_slice(bytes).map_err(|e| {
            Error::Transport(anyhow::anyhow!(
                "the library's trust JSON did not parse: {e}"
            ))
        })?;
        trust.apply(self)
    }

    /// The `[trust]` / `[enrollment]` plan for the library (`aster_node_start_enrolled`): `None`
    /// when no setting differs from the defaults, so a node of a plain configuration starts as
    /// `aster_node_start` does.
    pub(crate) fn trust_json(&self) -> Option<Vec<u8>> {
        let now = TrustJson::from_config(self);
        let plain = AsterConfig {
            foreign_json: self.foreign_json.clone(),
            ..AsterConfig::default()
        };
        if now == TrustJson::from_config(&plain) {
            return None;
        }
        serde_json::to_vec(&now).ok()
    }

    /// Whether enrollment is on: [`EnrollmentConfig::enabled`] when set, otherwise whether a
    /// credential, an audience, a fleet namespace, an issuer delegation or an invite is
    /// configured. A half-configured enrollment is therefore an error at start, never an open
    /// node.
    pub fn is_enrollment_enabled(&self) -> bool {
        self.enrollment.enabled.unwrap_or(
            self.enrollment.defines_enrollment()
                || self.issuer_naming.is_some()
                || self.enrollment_credential_chain.is_some()
                || self.enrollment_credential_file.is_some(),
        )
    }
}

#[cfg(test)]
#[allow(clippy::field_reassign_with_default)]
mod tests {
    use super::*;

    #[test]
    fn a_plain_configuration_has_no_trust_plan_and_enrollment_is_off() {
        let config = AsterConfig::default();
        assert!(config.trust_json().is_none());
        assert!(!config.is_enrollment_enabled());
    }

    #[test]
    fn the_json_round_trips_every_setting_through_the_typed_form() {
        let mut config = AsterConfig::default();
        config.root_pubkey = Some(PublicKey::from_bytes([7; 32]));
        config.next_root_commitment = Some("ab".repeat(32));
        config.root_seq = 3;
        config.root_rotations = vec!["r1".into(), "r2".into()];
        config.enrollment_credential_chain = Some("chain".into());
        config.enrollment.audience = Some("fleet".into());
        config.enrollment.fleet_namespace = Some("cd".repeat(32));
        config.enrollment.replicas = vec!["aster1x".into()];
        config.enrollment.policy = Some(json!({ "all_of": [{ "scope": "ops" }] }));
        config.enrollment.limits.max_admitted_peers = Some(9);
        config.enrollment.roles.scopes_as_roles = true;
        config
            .enrollment
            .roles
            .scopes
            .insert("ops".into(), vec!["exec.run".into()]);
        config.enrollment.invites.insert(
            "agent".into(),
            InviteProfileConfig {
                scopes: vec!["exec".into()],
                attributes: BTreeMap::from([
                    ("a".into(), InviteAttributeValue::Bool(true)),
                    ("b".into(), InviteAttributeValue::Int(-4)),
                    ("c".into(), InviteAttributeValue::Float(1.5)),
                    ("d".into(), InviteAttributeValue::String("x".into())),
                ]),
                ttl_secs: Some(900),
                uses: Some(1),
                ..InviteProfileConfig::default()
            },
        );
        config.enrollment.invite = Some("aster1invite".into());
        config.issuer_naming = Some(IssuerNamingConfig {
            scope: Some("edge".into()),
            reserved: vec!["admin".into()],
            ..IssuerNamingConfig::default()
        });
        let json = config.trust_json().expect("a plan");
        let mut back = AsterConfig::default();
        back.apply_trust_json(&json).expect("reads back");
        assert_eq!(back.root_pubkey, config.root_pubkey);
        assert_eq!(back.next_root_commitment, config.next_root_commitment);
        assert_eq!(back.root_seq, 3);
        assert_eq!(back.root_rotations, config.root_rotations);
        assert_eq!(
            back.enrollment_credential_chain,
            config.enrollment_credential_chain
        );
        assert_eq!(back.enrollment, config.enrollment);
        assert_eq!(back.issuer_naming, config.issuer_naming);
        assert!(back.is_enrollment_enabled());
        assert_eq!(back.trust_json().expect("again"), json);
    }

    #[test]
    fn an_invite_ticket_is_redacted_in_debug_output() {
        let mut e = EnrollmentConfig::default();
        e.invite = Some("aster1secret".into());
        assert!(!format!("{e:?}").contains("aster1secret"));
    }

    #[test]
    fn a_bad_attribute_is_refused_when_reading_the_json() {
        let bad = br#"{"enrollment": {"invites": {"x": {"attributes": {"a": [1]}}}}}"#;
        assert!(AsterConfig::default().apply_trust_json(bad).is_err());
    }
}
