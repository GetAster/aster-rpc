//! Node configuration: [`AsterConfig`] from TOML, the environment or a builder, mapped to the C
//! ABI's `aster_config_t` and its sections.
//!
//! Build one with `AsterConfig::default()`, `AsterConfig::builder()`, `from_env()` or
//! `from_file(path)`. Loading from the environment or a
//! TOML file is done by the library (`aster_config_from_env`, `aster_config_from_toml`: defaults,
//! then the file, then `ASTER_*` variables), and the result is read back into this struct, so
//! there is one parser.
//!
//! # What is in this build
//!
//! The settings the ABI carries in `aster_config_t` and its network, hlc, metrics, storage and
//! registry sections, and `[runtime] max_inflight_operations` (the library runtime's operation
//! budget, see [`RuntimeOptions`](crate::composition::RuntimeOptions)). Not included, with the
//! reason:
//!
//! * `transport_congestion_controller`: Rust only; it has no TOML key, environment variable, C
//!   ABI field or binding setting.
//! * `online_timeout_ms`, `log_format`, `log_mask`: their effect lives in components this crate
//!   does not contain, so parsing them here achieves nothing.
//! * The env-map helpers (`from_env_vars`, `from_file_with_env_vars`, `apply_env_from`): the library's parser reads the process environment only, no ABI entry takes a map, so
//!   they are not offered. `apply_env`, `apply_file` and the builder's
//!   `load_env` / `load_file` overlay onto an existing configuration, which the library cannot
//!   express, and are not offered either.
//! * Not yet typed: `[identity]`, `[connect]` (on `AsterConfig`; the channel's `ConnectConfig` is
//!   in `connect`), `[health]`, `[expose]`, `[foreign]`. A configuration loaded from a file or the
//!   environment keeps its `[trust]` / `[enrollment]` plan as the library's JSON, which
//!   `AsterServer::start` passes back to the library.

use std::path::{Path, PathBuf};
use std::time::Duration;

use aster_sys as sys;

use crate::abi::core::{ready, Owned};
use crate::abi::generated::{
    config_answer_calls_on_dialed_connections, config_connect, config_enrollment_from_env,
    config_enrollment_from_toml, config_from_env, config_from_toml, config_health, config_hlc,
    config_identity, config_init, config_key_exchange, config_max_inflight_operations,
    config_metrics, config_network, config_peer_addrs, config_registry,
    config_response_buffer_bytes, config_set_answer_calls_on_dialed_connections,
    config_set_connect, config_set_health, config_set_hlc, config_set_identity,
    config_set_key_exchange, config_set_metrics, config_set_network, config_set_peer_addrs,
    config_set_registry, config_set_response_buffer_bytes, config_set_storage, config_storage,
    connect_validate,
};
use crate::connect_config::{ConnectConfig, TargetConfig};
use crate::enrollment_config::{EnrollmentConfig, IssuerNamingConfig};
use crate::error::{translate, Context, Error, Result};
use crate::id::{PublicKey, SecretKey};
use crate::identity_config::{
    TrustedIssuer, DEFAULT_CLOCK_LEEWAY_SECS, DEFAULT_EDGE_TOKEN_MAX_LIFETIME_SECS,
    DEFAULT_MAX_KEY_SET_AGE_SECS,
};

/// Default for [`AsterConfig::endpoint_lease_refresh`].
pub const DEFAULT_ENDPOINT_LEASE_REFRESH: Duration = Duration::from_secs(60);
/// Default for [`AsterConfig::endpoint_lease_ttl`].
pub const DEFAULT_ENDPOINT_LEASE_TTL: Duration = Duration::from_secs(180);
/// The default zstd level for blob transport.
pub const DEFAULT_BLOB_ZSTD_LEVEL: u8 = 3;
/// The default tolerated clock offset when the hybrid logical clock is on.
pub const DEFAULT_HLC_MAX_OFFSET: Duration = Duration::from_millis(500);
/// The default cap of peers that get their own `aster.peer` metric series.
pub const DEFAULT_METRICS_PEER_LABEL_CAP: usize = 64;

/// How the node uses relay servers.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub enum RelayMode {
    /// Use the default (n0) relay servers.
    #[default]
    Default,
    /// Use a specific set of relay URLs.
    Custom(Vec<String>),
    /// Use the staging relay servers.
    Staging,
    /// Disable relays entirely (direct connections only).
    Disabled,
}

/// How the node publishes its addresses and finds a peer from a bare node ID.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum DiscoveryMode {
    /// n0 pkarr publish/resolve and DNS lookup at `iroh.link`.
    #[default]
    Default,
    /// No address lookup at all: peers are dialed by full address.
    None,
    /// No global lookup; local-network mDNS only.
    Local,
    /// Only `discovery_dns_origin` and `discovery_pkarr_relays`.
    Custom,
}

impl DiscoveryMode {
    /// The config spelling: `default`, `none`, `local` or `custom`.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Default => "default",
            Self::None => "none",
            Self::Local => "local",
            Self::Custom => "custom",
        }
    }

    /// Parse the config spelling (case-insensitive).
    pub fn parse(value: &str) -> Result<Self> {
        match value.trim().to_ascii_lowercase().as_str() {
            "default" => Ok(Self::Default),
            "none" => Ok(Self::None),
            "local" => Ok(Self::Local),
            "custom" => Ok(Self::Custom),
            other => Err(Error::InvalidArgument(format!(
                "discovery: expected default, none, local or custom, got {other:?}"
            ))),
        }
    }
}

/// Whether a TLS leg that may fall back to classical key exchange does so.
///
/// Connections between Aster endpoints always require the post-quantum hybrid
/// `X25519MLKEM768` and have no setting; this covers the legs to servers outside the
/// deployment (see [`AsterConfig::infrastructure_key_exchange`] and
/// [`AsterConfig::http_key_exchange`]).
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum KeyExchangePolicy {
    /// Offer the hybrid first and accept `X25519` from a server that has none.
    #[default]
    Prefer,
    /// Offer and accept only the hybrid.
    Require,
}

impl KeyExchangePolicy {
    /// The config spelling: `prefer` or `require`.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Prefer => "prefer",
            Self::Require => "require",
        }
    }

    /// Parse the config spelling (case-insensitive); an empty value is `prefer`.
    pub fn parse(value: &str) -> Result<Self> {
        match value.trim().to_ascii_lowercase().as_str() {
            "" | "prefer" => Ok(Self::Prefer),
            "require" => Ok(Self::Require),
            other => Err(Error::InvalidArgument(format!(
                "key exchange: expected prefer or require, got {other:?}"
            ))),
        }
    }

    fn to_abi(self) -> sys::aster_key_exchange_policy_t {
        match self {
            Self::Prefer => sys::ASTER_KEY_EXCHANGE_PREFER,
            Self::Require => sys::ASTER_KEY_EXCHANGE_REQUIRE,
        }
    }

    fn from_abi(value: sys::aster_key_exchange_policy_t) -> Self {
        if value == sys::ASTER_KEY_EXCHANGE_REQUIRE {
            Self::Require
        } else {
            Self::Prefer
        }
    }
}

/// What a hook does when it times out or fails.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum HookFailureMode {
    FailOpen,
    FailClosed,
}

/// Node configuration.
#[derive(Clone, Debug)]
pub struct AsterConfig {
    /// Answer calls on connections this node dialed (reverse calls), chosen per connection when
    /// it is dialed.
    pub answer_calls_on_dialed_connections: bool,
    /// Persistent data directory; `None` = an in-memory node.
    pub storage_path: Option<PathBuf>,
    /// Blob GC interval; `None` = no GC.
    pub gc_interval: Option<Duration>,
    /// zstd level for blob transport; `None` turns compression off.
    pub blob_zstd_level: Option<u8>,
    /// Documents' page-cache bound in bytes.
    pub docs_cache_bytes: Option<u64>,
    /// Blobs' page-cache bound in bytes.
    pub blobs_cache_bytes: Option<u64>,
    /// How often a server rewrites its endpoint lease.
    pub endpoint_lease_refresh: Option<Duration>,
    /// How long an endpoint lease lives.
    pub endpoint_lease_ttl: Option<Duration>,
    /// The node's secret key; `None` = a fresh one (or the file's).
    pub secret_key: Option<SecretKey>,
    /// A secret-key file (64 hex characters): loaded if it exists, else created at start.
    pub secret_key_file: Option<PathBuf>,
    pub relay_mode: RelayMode,
    /// Local bind address, e.g. `127.0.0.1:0`; `None` = the transport default.
    pub bind_addr: Option<String>,
    pub bind_addr_v6: Option<String>,
    pub advertise_addrs: Vec<String>,
    /// Address tickets (`aster1...`, Open credential) of peers this node may dial, loaded while
    /// its endpoint is built, before enrollment, docs sync or a voter dials (`[network]
    /// peer_addrs`, `ASTER_PEER_ADDRS`). Routing hints only: they never admit a peer. An invalid
    /// entry fails the start by position, without echoing it.
    pub peer_addrs: Vec<String>,
    pub relay_ca_certs: Vec<PathBuf>,
    pub relay_ca_only: bool,
    /// Whether TLS to relays, DNS and pkarr (not to peers) may fall back to classical `X25519`
    /// key exchange (`[network] infrastructure_key_exchange`,
    /// `ASTER_INFRASTRUCTURE_KEY_EXCHANGE`, C ABI 9.38). `Require` fails the start while the node
    /// still uses n0's relays or n0's address lookup.
    pub infrastructure_key_exchange: KeyExchangePolicy,
    /// Whether the HTTP, HTTP/3 and WebTransport listeners also serve classical key exchange
    /// (`[network] http_key_exchange`, `ASTER_HTTP_KEY_EXCHANGE`, C ABI 9.38). `Require` refuses
    /// a client without the hybrid, and TLS 1.2 clients, on every listener.
    pub http_key_exchange: KeyExchangePolicy,
    pub discovery: DiscoveryMode,
    pub discovery_dns_origin: Option<String>,
    pub discovery_pkarr_relays: Vec<String>,
    /// Re-bind the last UDP ports of a persistent node.
    pub reuse_last_port: bool,
    /// mDNS local discovery.
    pub local_discovery: bool,
    pub enable_monitoring: bool,
    /// Raise admission events (needed for `take_admission`).
    pub enable_hooks: bool,
    pub hook_timeout_ms: u64,
    pub hook_failure_mode: HookFailureMode,
    /// Relay-only.
    pub clear_ip_transports: bool,
    /// Direct-only.
    pub clear_relay_transports: bool,
    /// `None` = the default, `Some("disabled")` = off, anything else = on.
    pub portmapper_config: Option<String>,
    pub proxy_url: Option<String>,
    pub proxy_from_env: bool,
    pub transport_max_concurrent_bidi_streams: Option<u64>,
    pub transport_max_concurrent_uni_streams: Option<u64>,
    pub transport_stream_receive_window: Option<u64>,
    pub transport_receive_window: Option<u64>,
    pub transport_send_window: Option<u64>,
    pub transport_max_idle_timeout_ms: Option<u64>,
    pub transport_keep_alive_interval_ms: Option<u64>,
    pub transport_initial_mtu: Option<u16>,
    pub transport_mtu_discovery_upper_bound: Option<u16>,
    pub transport_datagram_receive_buffer_size: Option<usize>,
    pub transport_datagram_send_buffer_size: Option<usize>,
    pub transport_send_fairness: Option<bool>,
    pub transport_enable_segmentation_offload: Option<bool>,
    /// Label `aster.peer.bytes` per peer.
    pub metrics_peer_labels: bool,
    pub metrics_peer_label_cap: usize,
    /// Stamp docs entries from the node's hybrid logical clock.
    pub hlc_enabled: bool,
    pub hlc_max_offset: Duration,
    /// `[runtime] max_inflight_operations` (env `ASTER_RUNTIME_MAX_INFLIGHT_OPERATIONS`): the
    /// operation budget of the library runtime a [`Node`](crate::Node),
    /// [`AsterClient`](crate::rpc::AsterClient) or [`AsterServer`](crate::rpc::AsterServer)
    /// creates for itself. `None` = [`DEFAULT_MAX_INFLIGHT_OPERATIONS`](crate::composition::DEFAULT_MAX_INFLIGHT_OPERATIONS)
    /// (4096); a positive count otherwise, validated before the runtime is created (zero and
    /// values above [`MAX_INFLIGHT_OPERATIONS`](crate::composition::MAX_INFLIGHT_OPERATIONS) are
    /// refused, never clamped). A node started on a runtime that already exists (`on_runtime`,
    /// an audit outbox's) inherits that runtime's budget: this must then be `None` or equal to
    /// it. See [`RuntimeOptions`](crate::composition::RuntimeOptions).
    pub runtime_max_inflight_operations: Option<u32>,
    /// `[rpc] response_buffer_bytes` (env `ASTER_RESPONSE_BUFFER_BYTES`): the most encoded
    /// response bytes one served call may hold queued or in flight. `None` = 128 MiB, which is also the maximum; it only tightens. A server's
    /// [`response_buffer_bytes`](crate::rpc::AsterServerBuilder::response_buffer_bytes)
    /// overrides it and a method's `#[rpc(response_buffer_bytes = ..)]` tightens it further.
    /// Zero or a value above 128 MiB is refused when the node starts.
    pub response_buffer_bytes: Option<u64>,
    /// Extra inbound ALPNs next to blobs, docs and gossip.
    pub alpns: Vec<Vec<u8>>,
    /// The one server a client connects to (`aster1…` ticket): TOML `[connect] endpoint_addr`,
    /// env `ASTER_ENDPOINT_ADDR`. With no other `[connect]` selection setting it is one static
    /// candidate, not selection. The ticket supplies routing only: the invite a client redeems
    /// for its credential belongs in `[enrollment] invite`, independently of this address.
    pub endpoint_addr: Option<String>,
    /// `[connect]`: peer selection and the call policy of a channel.
    pub connect: ConnectConfig,
    /// Port of the health/readiness/metrics HTTP listener (`aster::ops`). `0` (the default)
    /// means disabled unless [`health_enabled`](Self::health_enabled) is `Some(true)`, in which
    /// case an ephemeral port is bound. See [`is_health_enabled`](Self::is_health_enabled).
    /// Env: `ASTER_HEALTH_PORT`; TOML: `[health] port`.
    pub health_port: u16,
    /// Bind host of the health listener. Default `127.0.0.1` (localhost only); a pod needs
    /// `0.0.0.0`. Env: `ASTER_HEALTH_HOST`; TOML: `[health] host`.
    pub health_host: String,
    /// Force the health listener on (`Some(true)`) or off (`Some(false)`). `None` (the default)
    /// enables it exactly when `health_port != 0`. Env: `ASTER_HEALTH_ENABLED`; TOML:
    /// `[health] enabled`.
    pub health_enabled: Option<bool>,
    /// `[identity] accept_on_behalf_of`: honour an `aster-on-behalf-of` entry a gateway forwards.
    /// Default `false`. Env: `ASTER_IDENTITY_ACCEPT_ON_BEHALF_OF`.
    pub identity_accept_on_behalf_of: bool,
    /// `[[identity.trusted_issuers]]`: the token issuers a gateway may forward the tokens of.
    /// Env: `ASTER_IDENTITY_TRUSTED_ISSUERS` (JSON).
    pub identity_trusted_issuers: Vec<TrustedIssuer>,
    /// `[identity] edge_token_max_lifetime_secs`, 1..=300. Default 300.
    pub identity_edge_token_max_lifetime_secs: u64,
    /// `[identity] clock_leeway_secs`, 0..=300, applied to `iat` and `nbf` only. Default 60.
    pub identity_clock_leeway_secs: u64,
    /// `[identity] max_key_set_age_secs`, 60..=2592000. Default 172800 (48 hours).
    pub identity_max_key_set_age_secs: u64,
    /// `[remote_config] enabled`: whether `aster.ops.NodeConfig` is served. Default `true`.
    pub remote_config_enabled: bool,
    /// `[remote_config] lock`: section names NodeConfig may not override.
    pub remote_config_lock: Vec<String>,
    /// A `.aster-identity` credential file (carried for round-trips; the library does not use
    /// it). TOML `identity_file`.
    pub identity_file: Option<PathBuf>,
    /// `[identity.publisher]` as the library printed it for a loaded configuration (its typed
    /// form is later, spec decision 21).
    pub(crate) identity_publisher_json: Option<Vec<u8>>,
    /// `[trust]`: the deployment's root public key. TOML `root_pubkey`; env `ASTER_ROOT_PUBKEY`.
    pub root_pubkey: Option<PublicKey>,
    /// A file holding the root public key. If it exists it must agree with `root_pubkey`. TOML
    /// `root_pubkey_file`; env `ASTER_ROOT_PUBKEY_FILE`.
    pub root_pubkey_file: Option<PathBuf>,
    /// The commitment to the next root (rotation pin). TOML `next_root_commitment`; env
    /// `ASTER_NEXT_ROOT_COMMITMENT`.
    pub next_root_commitment: Option<String>,
    /// The rotation sequence number of the current root. TOML `root_seq`; env `ASTER_ROOT_SEQ`.
    pub root_seq: u64,
    /// The rotation statements already applied to reach the current root. TOML
    /// `root_rotations`; env `ASTER_ROOT_ROTATIONS`.
    pub root_rotations: Vec<String>,
    /// This node's enrollment credential, as a file. TOML `enrollment_credential_file`; env
    /// `ASTER_ENROLLMENT_CREDENTIAL`.
    pub enrollment_credential_file: Option<PathBuf>,
    /// This node's enrollment credential chain, inline. TOML `enrollment_credential_chain`; env
    /// `ASTER_ENROLLMENT_CREDENTIAL_CHAIN`.
    pub enrollment_credential_chain: Option<String>,
    /// `[enrollment]` (see [`EnrollmentConfig`]).
    pub enrollment: EnrollmentConfig,
    /// `[enrollment.issuer.naming]`: route names for the enrollment issuer; `None` = off.
    pub issuer_naming: Option<IssuerNamingConfig>,
    /// `[foreign]` as the library printed it for a loaded configuration (its typed form is
    /// later, spec decision 21).
    pub(crate) foreign_json: Option<serde_json::Value>,
}

impl Default for AsterConfig {
    fn default() -> Self {
        Self {
            answer_calls_on_dialed_connections: false,
            storage_path: None,
            gc_interval: None,
            blob_zstd_level: Some(DEFAULT_BLOB_ZSTD_LEVEL),
            docs_cache_bytes: None,
            blobs_cache_bytes: None,
            endpoint_lease_refresh: None,
            endpoint_lease_ttl: None,
            secret_key: None,
            secret_key_file: None,
            relay_mode: RelayMode::Default,
            bind_addr: None,
            bind_addr_v6: None,
            advertise_addrs: Vec::new(),
            peer_addrs: Vec::new(),
            relay_ca_certs: Vec::new(),
            relay_ca_only: false,
            infrastructure_key_exchange: KeyExchangePolicy::Prefer,
            http_key_exchange: KeyExchangePolicy::Prefer,
            discovery: DiscoveryMode::Default,
            discovery_dns_origin: None,
            discovery_pkarr_relays: Vec::new(),
            reuse_last_port: true,
            local_discovery: false,
            enable_monitoring: false,
            enable_hooks: false,
            hook_timeout_ms: 5000,
            hook_failure_mode: HookFailureMode::FailClosed,
            clear_ip_transports: false,
            clear_relay_transports: false,
            portmapper_config: None,
            proxy_url: None,
            proxy_from_env: false,
            transport_max_concurrent_bidi_streams: None,
            transport_max_concurrent_uni_streams: None,
            transport_stream_receive_window: None,
            transport_receive_window: None,
            transport_send_window: None,
            transport_max_idle_timeout_ms: None,
            transport_keep_alive_interval_ms: None,
            transport_initial_mtu: None,
            transport_mtu_discovery_upper_bound: None,
            transport_datagram_receive_buffer_size: None,
            transport_datagram_send_buffer_size: None,
            transport_send_fairness: None,
            transport_enable_segmentation_offload: None,
            metrics_peer_labels: false,
            metrics_peer_label_cap: DEFAULT_METRICS_PEER_LABEL_CAP,
            hlc_enabled: false,
            hlc_max_offset: DEFAULT_HLC_MAX_OFFSET,
            runtime_max_inflight_operations: None,
            response_buffer_bytes: None,
            alpns: Vec::new(),
            endpoint_addr: None,
            connect: ConnectConfig::default(),
            identity_accept_on_behalf_of: false,
            identity_trusted_issuers: Vec::new(),
            identity_edge_token_max_lifetime_secs: DEFAULT_EDGE_TOKEN_MAX_LIFETIME_SECS,
            identity_clock_leeway_secs: DEFAULT_CLOCK_LEEWAY_SECS,
            identity_max_key_set_age_secs: DEFAULT_MAX_KEY_SET_AGE_SECS,
            remote_config_enabled: true,
            remote_config_lock: Vec::new(),
            identity_file: None,
            identity_publisher_json: None,
            health_port: 0,
            health_host: crate::ops::DEFAULT_HEALTH_HOST.into(),
            health_enabled: None,
            root_pubkey: None,
            root_pubkey_file: None,
            next_root_commitment: None,
            root_seq: 0,
            root_rotations: Vec::new(),
            enrollment_credential_file: None,
            enrollment_credential_chain: None,
            enrollment: EnrollmentConfig::default(),
            issuer_naming: None,
            foreign_json: None,
        }
    }
}

impl AsterConfig {
    /// The options of the library runtime this configuration starts: the operation budget.
    pub fn runtime_options(&self) -> crate::composition::RuntimeOptions {
        crate::composition::RuntimeOptions {
            max_inflight_operations: self.runtime_max_inflight_operations,
        }
    }
}

// ---------------------------------------------------------------- loading --

impl AsterConfig {
    /// A fluent builder starting from the defaults.
    pub fn builder() -> AsterConfigBuilder {
        AsterConfigBuilder {
            config: AsterConfig::default(),
        }
    }

    /// Continue from this configuration with a builder.
    pub fn into_builder(self) -> AsterConfigBuilder {
        AsterConfigBuilder { config: self }
    }

    /// Defaults overlaid with the `ASTER_*` environment variables.
    pub fn from_env() -> Result<Self> {
        ready().map_err(|e| translate(e, Context::Start))?;
        let loaded = config_from_env().map_err(|e| translate(e, Context::Start))?;
        let trust = config_enrollment_from_env().map_err(|e| translate(e, Context::Start))?;
        Self::from_loaded(&loaded, Some(trust))
    }

    /// Defaults, then an `aster.toml` file, then the `ASTER_*` environment variables.
    pub fn from_file(path: impl AsRef<Path>) -> Result<Self> {
        ready().map_err(|e| translate(e, Context::Start))?;
        let path = path.as_ref().to_string_lossy().into_owned();
        let loaded = config_from_toml(path.as_bytes()).map_err(|e| translate(e, Context::Start))?;
        let trust = config_enrollment_from_toml(path.as_bytes())
            .map_err(|e| translate(e, Context::Start))?;
        Self::from_loaded(&loaded, Some(trust))
    }

    /// Read what the library loaded back into this struct.
    fn from_loaded(loaded: &Owned<sys::aster_config_t>, trust: Option<Vec<u8>>) -> Result<Self> {
        let wrap = |e| translate(e, Context::Start);
        let c: &sys::aster_config_t = loaded;
        let text =
            |b: sys::aster_bytes_t| -> String { String::from_utf8_lossy(&view(b)).into_owned() };
        let opt_text = |b: sys::aster_bytes_t| -> Option<String> {
            let s = text(b);
            (!s.is_empty()).then_some(s)
        };
        let opt_path = |b: sys::aster_bytes_t| opt_text(b).map(PathBuf::from);
        let list = |l: sys::aster_bytes_list_t| -> Vec<Vec<u8>> { view_list(l) };
        let strings = |l: sys::aster_bytes_list_t| -> Vec<String> {
            view_list(l)
                .into_iter()
                .map(|b| String::from_utf8_lossy(&b).into_owned())
                .collect()
        };
        let mut config = AsterConfig {
            relay_mode: match c.relay_mode {
                sys::ASTER_RELAY_MODE_CUSTOM => RelayMode::Custom(strings(c.relay_urls)),
                sys::ASTER_RELAY_MODE_DISABLED => RelayMode::Disabled,
                sys::ASTER_RELAY_MODE_STAGING => RelayMode::Staging,
                _ => RelayMode::Default,
            },
            secret_key: {
                let mut copy = view(c.secret_key);
                let key = <[u8; 32]>::try_from(copy.as_slice())
                    .ok()
                    .map(SecretKey::from_bytes);
                wipe(&mut copy);
                key
            },
            secret_key_file: opt_path(c.secret_key_file),
            identity_file: opt_path(c.identity_file),
            storage_path: opt_path(c.storage_path),
            gc_interval: (c.gc_interval_ms != 0).then(|| Duration::from_millis(c.gc_interval_ms)),
            bind_addr: opt_text(c.bind_addr),
            alpns: list(c.alpns),
            proxy_url: opt_text(c.proxy_url),
            hook_timeout_ms: c.hook_timeout_ms,
            hook_failure_mode: if c.hook_failure_mode == sys::ASTER_HOOK_FAILURE_FAIL_OPEN {
                HookFailureMode::FailOpen
            } else {
                HookFailureMode::FailClosed
            },
            enable_hooks: c.enable_hooks != 0,
            enable_monitoring: c.enable_monitoring != 0,
            local_discovery: c.local_discovery != 0,
            clear_ip_transports: c.clear_ip_transports != 0,
            clear_relay_transports: c.clear_relay_transports != 0,
            portmapper_config: match c.portmapper {
                sys::ASTER_PORTMAPPER_DISABLED => Some("disabled".into()),
                sys::ASTER_PORTMAPPER_ENABLED => Some("enabled".into()),
                _ => None,
            },
            proxy_from_env: c.proxy_from_env != 0,
            blob_zstd_level: match c.blob_zstd_level {
                sys::ASTER_BLOB_ZSTD_LEVEL_OFF => None,
                0 => Some(DEFAULT_BLOB_ZSTD_LEVEL),
                n => Some(n.clamp(1, sys::ASTER_BLOB_ZSTD_LEVEL_MAX as i32) as u8),
            },
            reuse_last_port: c.reuse_last_port != sys::ASTER_REUSE_LAST_PORT_DISABLED,
            ..AsterConfig::default()
        };
        let set = |bit: u32| c.transport_set & bit != 0;
        let transport = &mut config;
        if set(sys::ASTER_TRANSPORT_MAX_CONCURRENT_BIDI_STREAMS) {
            transport.transport_max_concurrent_bidi_streams =
                Some(c.transport_max_concurrent_bidi_streams);
        }
        if set(sys::ASTER_TRANSPORT_MAX_CONCURRENT_UNI_STREAMS) {
            transport.transport_max_concurrent_uni_streams =
                Some(c.transport_max_concurrent_uni_streams);
        }
        if set(sys::ASTER_TRANSPORT_STREAM_RECEIVE_WINDOW) {
            transport.transport_stream_receive_window = Some(c.transport_stream_receive_window);
        }
        if set(sys::ASTER_TRANSPORT_RECEIVE_WINDOW) {
            transport.transport_receive_window = Some(c.transport_receive_window);
        }
        if set(sys::ASTER_TRANSPORT_SEND_WINDOW) {
            transport.transport_send_window = Some(c.transport_send_window);
        }
        if set(sys::ASTER_TRANSPORT_MAX_IDLE_TIMEOUT_MS) {
            transport.transport_max_idle_timeout_ms = Some(c.transport_max_idle_timeout_ms);
        }
        if set(sys::ASTER_TRANSPORT_KEEP_ALIVE_INTERVAL_MS) {
            transport.transport_keep_alive_interval_ms = Some(c.transport_keep_alive_interval_ms);
        }
        if set(sys::ASTER_TRANSPORT_INITIAL_MTU) {
            transport.transport_initial_mtu = u16::try_from(c.transport_initial_mtu).ok();
        }
        if set(sys::ASTER_TRANSPORT_MTU_DISCOVERY_UPPER_BOUND) {
            transport.transport_mtu_discovery_upper_bound =
                u16::try_from(c.transport_mtu_discovery_upper_bound).ok();
        }
        if set(sys::ASTER_TRANSPORT_DATAGRAM_RECEIVE_BUFFER_SIZE) {
            transport.transport_datagram_receive_buffer_size =
                Some(c.transport_datagram_receive_buffer_size as usize);
        }
        if set(sys::ASTER_TRANSPORT_DATAGRAM_SEND_BUFFER_SIZE) {
            transport.transport_datagram_send_buffer_size =
                Some(c.transport_datagram_send_buffer_size as usize);
        }
        if set(sys::ASTER_TRANSPORT_SEND_FAIRNESS) {
            transport.transport_send_fairness = Some(c.transport_send_fairness != 0);
        }
        if set(sys::ASTER_TRANSPORT_ENABLE_SEGMENTATION_OFFLOAD) {
            transport.transport_enable_segmentation_offload =
                Some(c.transport_enable_segmentation_offload != 0);
        }

        let mut answer = 0u32;
        config_answer_calls_on_dialed_connections_into(c, &mut answer).map_err(wrap)?;
        config.answer_calls_on_dialed_connections = answer != 0;

        let network = config_network(c).map_err(wrap)?;
        config.discovery = match network.discovery {
            sys::ASTER_DISCOVERY_NONE => DiscoveryMode::None,
            sys::ASTER_DISCOVERY_LOCAL => DiscoveryMode::Local,
            sys::ASTER_DISCOVERY_CUSTOM => DiscoveryMode::Custom,
            _ => DiscoveryMode::Default,
        };
        config.bind_addr_v6 = opt_text(network.bind_addr_v6);
        config.advertise_addrs = strings(network.advertise_addrs);
        config.peer_addrs = strings(config_peer_addrs(c).map_err(wrap)?);
        config.relay_ca_certs = strings(network.relay_ca_certs)
            .into_iter()
            .map(PathBuf::from)
            .collect();
        config.relay_ca_only = network.relay_ca_only != 0;
        let (infrastructure, http) = config_key_exchange(c).map_err(wrap)?;
        config.infrastructure_key_exchange = KeyExchangePolicy::from_abi(infrastructure);
        config.http_key_exchange = KeyExchangePolicy::from_abi(http);
        config.discovery_dns_origin = opt_text(network.discovery_dns_origin);
        config.discovery_pkarr_relays = strings(network.discovery_pkarr_relays);

        let metrics = config_metrics(c).map_err(wrap)?;
        config.metrics_peer_labels = metrics.peer_labels != 0;
        if metrics.peer_label_cap != 0 {
            config.metrics_peer_label_cap = metrics.peer_label_cap as usize;
        }
        let hlc = config_hlc(c).map_err(wrap)?;
        config.hlc_enabled = hlc.enabled != 0;
        if hlc.max_offset_ms != 0 {
            config.hlc_max_offset = Duration::from_millis(u64::from(hlc.max_offset_ms));
        }
        // 0 = not set (the library's default); the loader refused every invalid value.
        let budget = config_max_inflight_operations(c).map_err(wrap)?;
        config.runtime_max_inflight_operations = (budget != 0).then_some(budget);
        // 0 = not set (128 MiB); the loader refused every invalid value.
        let response = config_response_buffer_bytes(c).map_err(wrap)?;
        config.response_buffer_bytes = (response != 0).then_some(response);
        let storage = config_storage(c).map_err(wrap)?;
        if storage.set & sys::ASTER_STORAGE_DOCS_CACHE_BYTES != 0 {
            config.docs_cache_bytes = Some(storage.docs_cache_bytes);
        }
        if storage.set & sys::ASTER_STORAGE_BLOBS_CACHE_BYTES != 0 {
            config.blobs_cache_bytes = Some(storage.blobs_cache_bytes);
        }
        let registry = config_registry(c).map_err(wrap)?;
        if registry.set & sys::ASTER_REGISTRY_ENDPOINT_LEASE_REFRESH_MS != 0 {
            config.endpoint_lease_refresh =
                Some(Duration::from_millis(registry.endpoint_lease_refresh_ms));
        }
        if registry.set & sys::ASTER_REGISTRY_ENDPOINT_LEASE_TTL_MS != 0 {
            config.endpoint_lease_ttl = Some(Duration::from_millis(registry.endpoint_lease_ttl_ms));
        }
        let connect: serde_json::Value = serde_json::from_slice(&config_connect(c).map_err(wrap)?)
            .map_err(|e| Error::Transport(anyhow::anyhow!("the library's [connect] JSON: {e}")))?;
        let health = config_health(c).map_err(wrap)?;
        config.health_port = health.port;
        let host = text(health.host);
        if !host.is_empty() {
            config.health_host = host;
        }
        config.health_enabled = match health.enabled {
            sys::ASTER_HEALTH_ENABLED_OFF => Some(false),
            sys::ASTER_HEALTH_ENABLED_ON => Some(true),
            _ => None,
        };
        let identity = config_identity(c).map_err(wrap)?;
        config.identity_accept_on_behalf_of = identity.accept_on_behalf_of != 0;
        let set = |bit: u32| identity.set & bit != 0;
        if set(sys::ASTER_IDENTITY_SET_EDGE_TOKEN_MAX_LIFETIME) {
            config.identity_edge_token_max_lifetime_secs = identity.edge_token_max_lifetime_secs;
        }
        if set(sys::ASTER_IDENTITY_SET_CLOCK_LEEWAY) {
            config.identity_clock_leeway_secs = identity.clock_leeway_secs;
        }
        if set(sys::ASTER_IDENTITY_SET_MAX_KEY_SET_AGE) {
            config.identity_max_key_set_age_secs = identity.max_key_set_age_secs;
        }
        config.remote_config_enabled = identity.remote_config_disabled == 0;
        config.remote_config_lock = strings(identity.remote_config_lock);
        let issuers = view(identity.trusted_issuers_json);
        if !issuers.is_empty() {
            config.identity_trusted_issuers = serde_json::from_slice(&issuers).map_err(|e| {
                Error::Transport(anyhow::anyhow!(
                    "the library's [[identity.trusted_issuers]] JSON did not parse: {e}"
                ))
            })?;
        }
        let publisher = view(identity.publisher_json);
        config.identity_publisher_json = (!publisher.is_empty()).then_some(publisher);
        let (connect, endpoint_addr) = ConnectConfig::from_library_json(&connect)?;
        config.connect = connect;
        config.endpoint_addr = endpoint_addr;
        if let Some(trust) = trust {
            config.apply_trust_json(&trust)?;
        }
        Ok(config)
    }
}

impl AsterConfig {
    /// Whether this configuration selects a persistent node.
    pub fn is_persistent(&self) -> bool {
        self.storage_path.is_some()
    }

    /// Whether the health listener should run: [`health_enabled`](Self::health_enabled) when
    /// set, else `health_port != 0`.
    pub fn is_health_enabled(&self) -> bool {
        self.health_enabled.unwrap_or(self.health_port != 0)
    }

    /// The health listener's bind config, or `None` when disabled (see
    /// [`is_health_enabled`](Self::is_health_enabled)). The per-peer metric labels are the
    /// library's, from `metrics_peer_labels` (see [`crate::ops`]).
    pub fn health_config(&self) -> Option<crate::ops::HealthConfig> {
        self.is_health_enabled()
            .then(|| crate::ops::HealthConfig::new(self.health_host.clone(), self.health_port))
    }
}

fn config_answer_calls_on_dialed_connections_into(
    config: &sys::aster_config_t,
    out: &mut u32,
) -> crate::abi::core::Result<()> {
    *out = config_answer_calls_on_dialed_connections(config)?;
    Ok(())
}

fn view(b: sys::aster_bytes_t) -> Vec<u8> {
    if b.ptr.is_null() || b.len == 0 {
        Vec::new()
    } else {
        // SAFETY: a view into the loaded config's library storage, which the caller holds
        // until it has copied the bytes out here.
        unsafe { std::slice::from_raw_parts(b.ptr, b.len) }.to_vec()
    }
}

fn view_list(l: sys::aster_bytes_list_t) -> Vec<Vec<u8>> {
    if l.items.is_null() || l.len == 0 {
        return Vec::new();
    }
    // SAFETY: as `view`; `items` is `len` views in the same storage.
    unsafe { std::slice::from_raw_parts(l.items, l.len) }
        .iter()
        .map(|b| view(*b))
        .collect()
}

// ------------------------------------------------------------ ABI mapping --

/// A configuration in the library's layout, with the memory its views point into.
pub(crate) struct AbiConfig {
    owned: Owned<sys::aster_config_t>,
    _strings: Wiped,
    _lists: Vec<Box<[sys::aster_bytes_t]>>,
}

// SAFETY: `owned` holds a plain struct whose pointers lead to the library's heap storage (a boxed
// value with no thread affinity, released by `aster_config_release` from any thread) and to the
// `Box`es this struct also owns; nothing in it is shared with another thread. Moving it between
// threads (a start future held across an await) is sound; it is never used from two at once.
unsafe impl Send for AbiConfig {}

impl AbiConfig {
    pub(crate) fn config(&self) -> &sys::aster_config_t {
        &self.owned
    }

    /// Mutable access for setters that ride the config's library storage
    /// (`aster_config_set_strict_admission_gate`).
    pub(crate) fn owned_mut(&mut self) -> &mut Owned<sys::aster_config_t> {
        &mut self.owned
    }
}

/// The byte copies a configuration's views point into. They may hold a secret key, so they are
/// overwritten when dropped (`SecretKey` does the same for its own bytes).
#[derive(Default)]
struct Wiped(Vec<Box<[u8]>>);

impl Wiped {
    fn wipe_all(&mut self) {
        for bytes in &mut self.0 {
            wipe(bytes);
        }
    }
}

impl Drop for Wiped {
    fn drop(&mut self) {
        self.wipe_all();
    }
}

/// Overwrite `bytes` with zeros in a way the compiler may not remove as a dead store.
pub(crate) fn wipe(bytes: &mut [u8]) {
    for byte in bytes.iter_mut() {
        // SAFETY: a valid, aligned, exclusive reference to one byte.
        unsafe { std::ptr::write_volatile(byte, 0) };
    }
}

struct Views {
    strings: Wiped,
    lists: Vec<Box<[sys::aster_bytes_t]>>,
}

impl Views {
    fn bytes(&mut self, data: &[u8]) -> sys::aster_bytes_t {
        if data.is_empty() {
            return sys::aster_bytes_t {
                ptr: std::ptr::null(),
                len: 0,
            };
        }
        let boxed: Box<[u8]> = data.into();
        let view = sys::aster_bytes_t {
            ptr: boxed.as_ptr(),
            len: boxed.len(),
        };
        self.strings.0.push(boxed);
        view
    }

    fn list<I, B>(&mut self, items: I) -> sys::aster_bytes_list_t
    where
        I: IntoIterator<Item = B>,
        B: AsRef<[u8]>,
    {
        let views: Vec<sys::aster_bytes_t> = items
            .into_iter()
            .map(|item| {
                let item = item.as_ref();
                // An empty item still needs a non-null view the library can read as empty.
                if item.is_empty() {
                    sys::aster_bytes_t {
                        ptr: std::ptr::null(),
                        len: 0,
                    }
                } else {
                    self.bytes(item)
                }
            })
            .collect();
        if views.is_empty() {
            return sys::aster_bytes_list_t {
                items: std::ptr::null(),
                len: 0,
            };
        }
        let boxed: Box<[sys::aster_bytes_t]> = views.into_boxed_slice();
        let list = sys::aster_bytes_list_t {
            items: boxed.as_ptr(),
            len: boxed.len(),
        };
        self.lists.push(boxed);
        list
    }
}

fn path_text(path: &Path) -> String {
    path.to_string_lossy().into_owned()
}

impl AsterConfig {
    /// Check `[connect]` before a node starts, as native `AsterClientBuilder::connect_inner` does
    /// (`ConnectConfig::validate`, then `validate_trust`): `address` is the one server the
    /// client was given (the configuration's own `endpoint_addr` when `None`). The checks are
    /// the library's (`aster_connect_validate`, ABI 9.26): pure, no node, no dial.
    /// `admission_configured` is whether the node will start with enrollment; the trust rule
    /// (published node fields need admission) is the only check it affects.
    pub(crate) fn validate_connect(
        &self,
        address: Option<&str>,
        admission_configured: bool,
    ) -> Result<()> {
        let abi = self.to_abi(&[])?;
        connect_validate(
            abi.config(),
            address.unwrap_or_default().as_bytes(),
            u8::from(admission_configured),
        )
        .map_err(|e| translate(e, Context::Start))
    }

    /// This configuration in the library's layout. `extra_alpns` are added to the config's own.
    pub(crate) fn to_abi(&self, extra_alpns: &[Vec<u8>]) -> Result<AbiConfig> {
        let wrap = |e| translate(e, Context::Start);
        ready().map_err(wrap)?;
        let mut owned = config_init().map_err(wrap)?;
        let mut views = Views {
            strings: Wiped::default(),
            lists: Vec::new(),
        };
        let mut alpns = self.alpns.clone();
        for alpn in extra_alpns {
            if !alpns.contains(alpn) {
                alpns.push(alpn.clone());
            }
        }
        let (relay_mode, relay_urls) = match &self.relay_mode {
            RelayMode::Default => (sys::ASTER_RELAY_MODE_DEFAULT, Vec::new()),
            RelayMode::Custom(urls) => (sys::ASTER_RELAY_MODE_CUSTOM, urls.clone()),
            RelayMode::Staging => (sys::ASTER_RELAY_MODE_STAGING, Vec::new()),
            RelayMode::Disabled => (sys::ASTER_RELAY_MODE_DISABLED, Vec::new()),
        };
        let mut transport_set = 0u32;
        let mut take = |bit: u32, value: Option<u64>| match value {
            Some(v) => {
                transport_set |= bit;
                v
            }
            None => 0,
        };
        let bidi = take(
            sys::ASTER_TRANSPORT_MAX_CONCURRENT_BIDI_STREAMS,
            self.transport_max_concurrent_bidi_streams,
        );
        let uni = take(
            sys::ASTER_TRANSPORT_MAX_CONCURRENT_UNI_STREAMS,
            self.transport_max_concurrent_uni_streams,
        );
        let stream_window = take(
            sys::ASTER_TRANSPORT_STREAM_RECEIVE_WINDOW,
            self.transport_stream_receive_window,
        );
        let receive_window = take(
            sys::ASTER_TRANSPORT_RECEIVE_WINDOW,
            self.transport_receive_window,
        );
        let send_window = take(sys::ASTER_TRANSPORT_SEND_WINDOW, self.transport_send_window);
        let idle = take(
            sys::ASTER_TRANSPORT_MAX_IDLE_TIMEOUT_MS,
            self.transport_max_idle_timeout_ms,
        );
        let keep_alive = take(
            sys::ASTER_TRANSPORT_KEEP_ALIVE_INTERVAL_MS,
            self.transport_keep_alive_interval_ms,
        );
        let mtu = take(
            sys::ASTER_TRANSPORT_INITIAL_MTU,
            self.transport_initial_mtu.map(u64::from),
        );
        let mtu_upper = take(
            sys::ASTER_TRANSPORT_MTU_DISCOVERY_UPPER_BOUND,
            self.transport_mtu_discovery_upper_bound.map(u64::from),
        );
        let datagram_receive = take(
            sys::ASTER_TRANSPORT_DATAGRAM_RECEIVE_BUFFER_SIZE,
            self.transport_datagram_receive_buffer_size
                .map(|v| v as u64),
        );
        let datagram_send = take(
            sys::ASTER_TRANSPORT_DATAGRAM_SEND_BUFFER_SIZE,
            self.transport_datagram_send_buffer_size.map(|v| v as u64),
        );
        let fairness = take(
            sys::ASTER_TRANSPORT_SEND_FAIRNESS,
            self.transport_send_fairness.map(u64::from),
        );
        let offload = take(
            sys::ASTER_TRANSPORT_ENABLE_SEGMENTATION_OFFLOAD,
            self.transport_enable_segmentation_offload.map(u64::from),
        );
        let mut secret = self.secret_key.as_ref().map(|k| k.to_bytes());

        // SAFETY: only caller-set views and numbers are written, each from memory `views` keeps
        // alive until the config is released; the library copies them at `aster_node_start`. No
        // field the library filled (the storage pointer) is touched.
        unsafe {
            let f = owned.fields_mut();
            f.relay_mode = relay_mode;
            f.relay_urls = views.list(&relay_urls);
            f.secret_key = views.bytes(secret.as_ref().map_or(&[][..], |k| &k[..]));
            f.secret_key_file = views.bytes(
                self.secret_key_file
                    .as_deref()
                    .map(path_text)
                    .unwrap_or_default()
                    .as_bytes(),
            );
            f.storage_path = views.bytes(
                self.storage_path
                    .as_deref()
                    .map(path_text)
                    .unwrap_or_default()
                    .as_bytes(),
            );
            f.gc_interval_ms = self.gc_interval.map_or(0, |d| d.as_millis() as u64);
            f.bind_addr = views.bytes(self.bind_addr.as_deref().unwrap_or("").as_bytes());
            f.alpns = views.list(&alpns);
            f.proxy_url = views.bytes(self.proxy_url.as_deref().unwrap_or("").as_bytes());
            f.hook_timeout_ms = self.hook_timeout_ms;
            f.hook_failure_mode = match self.hook_failure_mode {
                HookFailureMode::FailOpen => sys::ASTER_HOOK_FAILURE_FAIL_OPEN,
                HookFailureMode::FailClosed => sys::ASTER_HOOK_FAILURE_FAIL_CLOSED,
            };
            f.enable_hooks = u32::from(self.enable_hooks);
            f.enable_monitoring = u32::from(self.enable_monitoring);
            f.local_discovery = u32::from(self.local_discovery);
            f.clear_ip_transports = u32::from(self.clear_ip_transports);
            f.clear_relay_transports = u32::from(self.clear_relay_transports);
            f.portmapper = match self.portmapper_config.as_deref() {
                None => sys::ASTER_PORTMAPPER_DEFAULT,
                Some("disabled") => sys::ASTER_PORTMAPPER_DISABLED,
                Some(_) => sys::ASTER_PORTMAPPER_ENABLED,
            };
            f.proxy_from_env = u32::from(self.proxy_from_env);
            f.transport_set = transport_set;
            f.transport_initial_mtu = mtu as u32;
            f.transport_send_fairness = fairness as u32;
            f.transport_enable_segmentation_offload = offload as u32;
            f.transport_max_concurrent_bidi_streams = bidi;
            f.transport_max_concurrent_uni_streams = uni;
            f.transport_stream_receive_window = stream_window;
            f.transport_receive_window = receive_window;
            f.transport_send_window = send_window;
            f.transport_max_idle_timeout_ms = idle;
            f.transport_keep_alive_interval_ms = keep_alive;
            f.transport_datagram_receive_buffer_size = datagram_receive;
            f.transport_datagram_send_buffer_size = datagram_send;
            f.blob_zstd_level = self
                .blob_zstd_level
                .map_or(sys::ASTER_BLOB_ZSTD_LEVEL_OFF, i32::from);
            f.reuse_last_port = if self.reuse_last_port {
                sys::ASTER_REUSE_LAST_PORT_ENABLED
            } else {
                sys::ASTER_REUSE_LAST_PORT_DISABLED
            };
            f.transport_mtu_discovery_upper_bound = mtu_upper as u32;
        }

        // The stack copy of the key is no longer needed: the view owns its own.
        if let Some(copy) = secret.as_mut() {
            wipe(copy);
        }

        // The sections beside `aster_config_t`: copied into the library's storage, so their
        // views need only outlive each call.
        let network = sys::aster_network_config_t {
            struct_size: std::mem::size_of::<sys::aster_network_config_t>() as u32,
            discovery: match self.discovery {
                DiscoveryMode::Default => sys::ASTER_DISCOVERY_DEFAULT,
                DiscoveryMode::None => sys::ASTER_DISCOVERY_NONE,
                DiscoveryMode::Local => sys::ASTER_DISCOVERY_LOCAL,
                DiscoveryMode::Custom => sys::ASTER_DISCOVERY_CUSTOM,
            },
            bind_addr_v6: views.bytes(self.bind_addr_v6.as_deref().unwrap_or("").as_bytes()),
            advertise_addrs: views.list(&self.advertise_addrs),
            relay_ca_certs: views.list(self.relay_ca_certs.iter().map(|p| path_text(p))),
            relay_ca_only: u32::from(self.relay_ca_only),
            reserved: 0,
            discovery_dns_origin: views.bytes(
                self.discovery_dns_origin
                    .as_deref()
                    .unwrap_or("")
                    .as_bytes(),
            ),
            discovery_pkarr_relays: views.list(&self.discovery_pkarr_relays),
        };
        config_set_network(&mut owned, Some(&network)).map_err(wrap)?;
        // After the network section: that call keeps the list, and this one sets it.
        config_set_peer_addrs(&mut owned, &views.list(&self.peer_addrs)).map_err(wrap)?;
        // Both default: nothing is set, so the library allocates no storage for them.
        if self.infrastructure_key_exchange != KeyExchangePolicy::Prefer
            || self.http_key_exchange != KeyExchangePolicy::Prefer
        {
            config_set_key_exchange(
                &mut owned,
                self.infrastructure_key_exchange.to_abi(),
                self.http_key_exchange.to_abi(),
            )
            .map_err(wrap)?;
        }
        config_set_metrics(
            &mut owned,
            Some(&sys::aster_metrics_config_t {
                struct_size: std::mem::size_of::<sys::aster_metrics_config_t>() as u32,
                peer_labels: u32::from(self.metrics_peer_labels),
                peer_label_cap: self.metrics_peer_label_cap as u32,
                reserved: 0,
            }),
        )
        .map_err(wrap)?;
        config_set_hlc(
            &mut owned,
            Some(&sys::aster_hlc_config_t {
                struct_size: std::mem::size_of::<sys::aster_hlc_config_t>() as u32,
                enabled: u32::from(self.hlc_enabled),
                max_offset_ms: self.hlc_max_offset.as_millis().min(u128::from(u32::MAX)) as u32,
                reserved: 0,
            }),
        )
        .map_err(wrap)?;
        let mut storage = sys::aster_storage_config_t {
            struct_size: std::mem::size_of::<sys::aster_storage_config_t>() as u32,
            ..Default::default()
        };
        if let Some(bytes) = self.docs_cache_bytes {
            storage.set |= sys::ASTER_STORAGE_DOCS_CACHE_BYTES;
            storage.docs_cache_bytes = bytes;
        }
        if let Some(bytes) = self.blobs_cache_bytes {
            storage.set |= sys::ASTER_STORAGE_BLOBS_CACHE_BYTES;
            storage.blobs_cache_bytes = bytes;
        }
        config_set_storage(&mut owned, Some(&storage)).map_err(wrap)?;
        if let Some(bytes) = self.response_buffer_bytes {
            config_set_response_buffer_bytes(&mut owned, bytes).map_err(wrap)?;
        }
        let mut registry = sys::aster_registry_config_t {
            struct_size: std::mem::size_of::<sys::aster_registry_config_t>() as u32,
            ..Default::default()
        };
        if let Some(refresh) = self.endpoint_lease_refresh {
            registry.set |= sys::ASTER_REGISTRY_ENDPOINT_LEASE_REFRESH_MS;
            registry.endpoint_lease_refresh_ms = refresh.as_millis() as u64;
        }
        if let Some(ttl) = self.endpoint_lease_ttl {
            registry.set |= sys::ASTER_REGISTRY_ENDPOINT_LEASE_TTL_MS;
            registry.endpoint_lease_ttl_ms = ttl.as_millis() as u64;
        }
        config_set_registry(&mut owned, Some(&registry)).map_err(wrap)?;
        config_set_answer_calls_on_dialed_connections(
            &mut owned,
            u32::from(self.answer_calls_on_dialed_connections),
        )
        .map_err(wrap)?;
        let issuers = if self.identity_trusted_issuers.is_empty() {
            Vec::new()
        } else {
            serde_json::to_vec(&self.identity_trusted_issuers).expect("issuers serialize")
        };
        let mut identity = sys::aster_identity_config_t {
            struct_size: std::mem::size_of::<sys::aster_identity_config_t>() as u32,
            accept_on_behalf_of: u32::from(self.identity_accept_on_behalf_of),
            remote_config_disabled: u32::from(!self.remote_config_enabled),
            edge_token_max_lifetime_secs: self.identity_edge_token_max_lifetime_secs,
            clock_leeway_secs: self.identity_clock_leeway_secs,
            max_key_set_age_secs: self.identity_max_key_set_age_secs,
            trusted_issuers_json: views.bytes(&issuers),
            publisher_json: views.bytes(self.identity_publisher_json.as_deref().unwrap_or(&[])),
            remote_config_lock: views.list(&self.remote_config_lock),
            ..Default::default()
        };
        for (bit, value, default) in [
            (
                sys::ASTER_IDENTITY_SET_EDGE_TOKEN_MAX_LIFETIME,
                self.identity_edge_token_max_lifetime_secs,
                DEFAULT_EDGE_TOKEN_MAX_LIFETIME_SECS,
            ),
            (
                sys::ASTER_IDENTITY_SET_CLOCK_LEEWAY,
                self.identity_clock_leeway_secs,
                DEFAULT_CLOCK_LEEWAY_SECS,
            ),
            (
                sys::ASTER_IDENTITY_SET_MAX_KEY_SET_AGE,
                self.identity_max_key_set_age_secs,
                DEFAULT_MAX_KEY_SET_AGE_SECS,
            ),
        ] {
            if value != default {
                identity.set |= bit;
            }
        }
        config_set_identity(&mut owned, Some(&identity)).map_err(wrap)?;
        let host = self.health_host.clone().into_bytes();
        let health = sys::aster_health_settings_t {
            struct_size: std::mem::size_of::<sys::aster_health_settings_t>() as u32,
            port: self.health_port,
            _p: 0,
            host: views.bytes(&host),
            enabled: match self.health_enabled {
                None => sys::ASTER_HEALTH_ENABLED_UNSET,
                Some(false) => sys::ASTER_HEALTH_ENABLED_OFF,
                Some(true) => sys::ASTER_HEALTH_ENABLED_ON,
            },
            reserved: 0,
        };
        config_set_health(&mut owned, Some(&health)).map_err(wrap)?;
        // `[connect]` and `endpoint_addr` in the TOML shape; `{}` clears both.
        let mut connect = self.connect.to_json();
        if let (Some(addr), Some(object)) = (&self.endpoint_addr, connect.as_object_mut()) {
            object.insert("endpoint_addr".into(), addr.clone().into());
        }
        config_set_connect(
            &mut owned,
            &serde_json::to_vec(&connect).expect("a JSON value"),
        )
        .map_err(wrap)?;
        Ok(AbiConfig {
            owned,
            _strings: views.strings,
            _lists: views.lists,
        })
    }
}

// ----------------------------------------------------------------- builder --

/// Fluent builder for [`AsterConfig`].
#[derive(Clone, Debug)]
pub struct AsterConfigBuilder {
    config: AsterConfig,
}

macro_rules! setter {
    ($(#[$doc:meta])* $name:ident, $field:ident: $ty:ty) => {
        $(#[$doc])*
        pub fn $name(mut self, value: $ty) -> Self {
            self.config.$field = value;
            self
        }
    };
}

impl AsterConfigBuilder {
    setter!(
        /// Answer calls on connections this node dials (chosen per connection when dialed).
        answer_calls_on_dialed_connections, answer_calls_on_dialed_connections: bool
    );
    setter!(
        /// Set the relay mode.
        relay, relay_mode: RelayMode
    );
    setter!(
        /// Bind address, e.g. `127.0.0.1:0`.
        bind_addr_opt, bind_addr: Option<String>
    );
    setter!(
        /// Enable mDNS local discovery.
        discovery, local_discovery: bool
    );
    setter!(
        /// Enable monitoring.
        monitoring, enable_monitoring: bool
    );
    setter!(
        /// Raise admission events.
        hooks, enable_hooks: bool
    );
    setter!(
        /// The admission hook timeout in milliseconds.
        hook_timeout_ms, hook_timeout_ms: u64
    );
    setter!(
        /// What a hook that fails or times out does.
        hook_failure_mode, hook_failure_mode: HookFailureMode
    );
    setter!(
        /// Relay-only.
        clear_ip_transports, clear_ip_transports: bool
    );
    setter!(
        /// Direct-only.
        clear_relay_transports, clear_relay_transports: bool
    );
    setter!(
        /// Read `HTTP(S)_PROXY`.
        proxy_from_env, proxy_from_env: bool
    );
    setter!(
        /// Re-bind the last UDP ports of a persistent node.
        reuse_last_port, reuse_last_port: bool
    );
    setter!(
        /// Discovery mode.
        discovery_mode, discovery: DiscoveryMode
    );
    setter!(
        /// Relay CA-only trust.
        relay_ca_only, relay_ca_only: bool
    );
    setter!(
        /// Key exchange for TLS to relays, DNS and pkarr.
        infrastructure_key_exchange, infrastructure_key_exchange: KeyExchangePolicy
    );
    setter!(
        /// Key exchange for the HTTP, HTTP/3 and WebTransport listeners.
        http_key_exchange, http_key_exchange: KeyExchangePolicy
    );
    setter!(
        /// Stamp docs entries from the hybrid logical clock.
        hlc_enabled, hlc_enabled: bool
    );
    setter!(
        /// Tolerated clock offset when the hybrid logical clock is on.
        hlc_max_offset, hlc_max_offset: Duration
    );
    /// The operation budget of the library runtime the node, client or server creates: a
    /// positive count (default 4096), validated when the runtime is created. See
    /// [`AsterConfig::runtime_max_inflight_operations`].
    pub fn runtime_max_inflight_operations(mut self, max: u32) -> Self {
        self.config.runtime_max_inflight_operations = Some(max);
        self
    }
    /// Cap each served call's queued plus in-flight response bytes. See
    /// [`AsterConfig::response_buffer_bytes`]; zero is refused when the node starts.
    pub fn response_buffer_bytes(mut self, bytes: u64) -> Self {
        self.config.response_buffer_bytes = Some(bytes);
        self
    }
    setter!(
        /// Peers that get their own `aster.peer` metric series.
        metrics_peer_labels_cap, metrics_peer_label_cap: usize
    );
    setter!(
        /// Initial QUIC MTU.
        transport_initial_mtu, transport_initial_mtu: Option<u16>
    );
    setter!(
        /// QUIC MTU discovery upper bound.
        transport_mtu_discovery_upper_bound, transport_mtu_discovery_upper_bound: Option<u16>
    );
    setter!(
        /// Send fairness.
        transport_send_fairness, transport_send_fairness: Option<bool>
    );
    setter!(
        /// Segmentation offload.
        transport_enable_segmentation_offload, transport_enable_segmentation_offload: Option<bool>
    );

    /// The one server a client connects to (an `aster1…` ticket); see
    /// [`AsterConfig::endpoint_addr`]. The ticket supplies routing only; an invite to redeem
    /// belongs in `[enrollment] invite` ([`enrollment_invite`](Self::enrollment_invite)), not
    /// here.
    pub fn endpoint_addr(mut self, ticket: impl Into<String>) -> Self {
        self.config.endpoint_addr = Some(ticket.into());
        self
    }

    /// Peer selection settings (see [`ConnectConfig`]); replaces any loaded from TOML or the
    /// environment.
    pub fn connect(mut self, connect: ConnectConfig) -> Self {
        self.config.connect = connect;
        self
    }

    /// `[connect] selector`: which candidates are acceptable for every service. Fails on a
    /// malformed selector (the library's parser).
    pub fn connect_selector(mut self, selector: &str) -> Result<Self> {
        self.config.connect.selector =
            Some(selector.parse().map_err(|e| {
                Error::InvalidArgument(format!("connect selector {selector:?}: {e}"))
            })?);
        Ok(self)
    }

    /// `[connect] registry`: the registry doc's ticket.
    pub fn connect_registry(mut self, registry: impl Into<String>) -> Self {
        self.config.connect.registry = Some(registry.into());
        self
    }

    /// `[connect.targets.<name>]`: settings for the services it lists.
    pub fn connect_target(mut self, name: impl Into<String>, target: TargetConfig) -> Self {
        self.config.connect.targets.insert(name.into(), target);
        self
    }

    /// Honour an `aster-on-behalf-of` entry a gateway forwards (see
    /// [`AsterConfig::identity_accept_on_behalf_of`]).
    pub fn accept_on_behalf_of(mut self, accept: bool) -> Self {
        self.config.identity_accept_on_behalf_of = accept;
        self
    }

    /// Trust a token issuer (`[[identity.trusted_issuers]]`, repeatable).
    pub fn trusted_issuer(mut self, issuer: TrustedIssuer) -> Self {
        self.config.identity_trusted_issuers.push(issuer);
        self
    }

    /// Replace the trusted token issuers.
    pub fn trusted_issuers(mut self, issuers: impl IntoIterator<Item = TrustedIssuer>) -> Self {
        self.config.identity_trusted_issuers = issuers.into_iter().collect();
        self
    }

    /// `[identity] edge_token_max_lifetime_secs`.
    pub fn edge_token_max_lifetime_secs(mut self, secs: u64) -> Self {
        self.config.identity_edge_token_max_lifetime_secs = secs;
        self
    }

    /// `[identity] clock_leeway_secs`.
    pub fn clock_leeway_secs(mut self, secs: u64) -> Self {
        self.config.identity_clock_leeway_secs = secs;
        self
    }

    /// `[identity] max_key_set_age_secs`.
    pub fn max_key_set_age_secs(mut self, secs: u64) -> Self {
        self.config.identity_max_key_set_age_secs = secs;
        self
    }

    /// `[remote_config] enabled`: serve `aster.ops.NodeConfig` (default `true`).
    pub fn remote_config(mut self, enabled: bool) -> Self {
        self.config.remote_config_enabled = enabled;
        self
    }

    /// `[remote_config] lock`: section names NodeConfig may not override.
    pub fn remote_config_lock<I, S>(mut self, sections: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        self.config.remote_config_lock = sections.into_iter().map(Into::into).collect();
        self
    }

    /// A `.aster-identity` credential file (carried for round-trips; see
    /// [`AsterConfig::identity_file`]).
    pub fn identity_file(mut self, path: impl Into<PathBuf>) -> Self {
        self.config.identity_file = Some(path.into());
        self
    }

    /// Force the health/metrics HTTP listener on or off (see [`AsterConfig::health_enabled`]).
    /// On with port `0` binds an ephemeral port.
    pub fn health(mut self, enabled: bool) -> Self {
        self.config.health_enabled = Some(enabled);
        self
    }

    /// Health listener port; non-zero enables it (see [`AsterConfig::health_port`]).
    pub fn health_port(mut self, port: u16) -> Self {
        self.config.health_port = port;
        self
    }

    /// Health listener bind host (see [`AsterConfig::health_host`]).
    pub fn health_host(mut self, host: impl Into<String>) -> Self {
        self.config.health_host = host.into();
        self
    }

    /// Pin the deployment's **ROOT** public key: the in-code form of `ASTER_ROOT_PUBKEY` and
    /// `[trust] root_pubkey`.
    pub fn root_pubkey(mut self, key: PublicKey) -> Self {
        self.config.root_pubkey = Some(key);
        self
    }

    /// A file holding the root public key (see [`AsterConfig::root_pubkey_file`]).
    pub fn root_pubkey_file(mut self, path: impl Into<PathBuf>) -> Self {
        self.config.root_pubkey_file = Some(path.into());
        self
    }

    /// This node's enrollment credential chain, inline (see
    /// [`AsterConfig::enrollment_credential_chain`]).
    pub fn enrollment_credential_chain(mut self, chain: impl Into<String>) -> Self {
        self.config.enrollment_credential_chain = Some(chain.into());
        self
    }

    /// This node's enrollment credential file (see
    /// [`AsterConfig::enrollment_credential_file`]).
    pub fn enrollment_credential_file(mut self, path: impl Into<PathBuf>) -> Self {
        self.config.enrollment_credential_file = Some(path.into());
        self
    }

    /// Pin the next root (see [`AsterConfig::next_root_commitment`]), with the rotations
    /// already applied to reach the current root and their statements, as an `aster trust`
    /// profile records them.
    pub fn root_rotation(
        mut self,
        next_root_commitment: impl Into<String>,
        root_seq: u64,
        root_rotations: Vec<String>,
    ) -> Self {
        self.config.next_root_commitment = Some(next_root_commitment.into());
        self.config.root_seq = root_seq;
        self.config.root_rotations = root_rotations;
        self
    }

    /// Enrollment settings (see [`EnrollmentConfig`]); replaces any loaded from TOML or the
    /// environment.
    pub fn enrollment(mut self, enrollment: EnrollmentConfig) -> Self {
        self.config.enrollment = enrollment;
        self
    }

    /// Add (or replace) the invite profile `name` (`[enrollment.invites.<name>]`, see
    /// [`InviteProfileConfig`](crate::InviteProfileConfig)).
    pub fn enrollment_invite_profile(
        mut self,
        name: impl Into<String>,
        profile: crate::enrollment_config::InviteProfileConfig,
    ) -> Self {
        self.config.enrollment.invites.insert(name.into(), profile);
        self
    }

    /// The invite ticket a client redeems when it holds no credential (`[enrollment] invite`).
    pub fn enrollment_invite(mut self, ticket: impl Into<String>) -> Self {
        self.config.enrollment.invite = Some(ticket.into());
        self
    }

    /// Route names for the enrollment issuer (see [`IssuerNamingConfig`]).
    pub fn issuer_naming(mut self, naming: IssuerNamingConfig) -> Self {
        self.config.issuer_naming = Some(naming);
        self
    }

    /// Persist the node's state under `dir`.
    pub fn persistent(mut self, dir: impl Into<PathBuf>) -> Self {
        self.config.storage_path = Some(dir.into());
        self
    }

    /// Run blob GC every `interval`.
    pub fn gc_interval(mut self, interval: Duration) -> Self {
        self.config.gc_interval = Some(interval);
        self
    }

    /// zstd level for blob transport (1 to 19).
    pub fn blob_zstd_level(mut self, level: u8) -> Self {
        self.config.blob_zstd_level = Some(level);
        self
    }

    /// Documents' page-cache bound in bytes.
    pub fn docs_cache_bytes(mut self, bytes: u64) -> Self {
        self.config.docs_cache_bytes = Some(bytes);
        self
    }

    /// Blobs' page-cache bound in bytes.
    pub fn blobs_cache_bytes(mut self, bytes: u64) -> Self {
        self.config.blobs_cache_bytes = Some(bytes);
        self
    }

    /// How often a server rewrites its endpoint lease.
    pub fn endpoint_lease_refresh(mut self, interval: Duration) -> Self {
        self.config.endpoint_lease_refresh = Some(interval);
        self
    }

    /// How long an endpoint lease lives.
    pub fn endpoint_lease_ttl(mut self, ttl: Duration) -> Self {
        self.config.endpoint_lease_ttl = Some(ttl);
        self
    }

    /// Pin the node's identity to `key`.
    pub fn secret_key(mut self, key: SecretKey) -> Self {
        self.config.secret_key = Some(key);
        self
    }

    /// Keep the node's secret key in `path` (64 hex characters); created on first start.
    pub fn secret_key_file(mut self, path: impl Into<PathBuf>) -> Self {
        self.config.secret_key_file = Some(path.into());
        self
    }

    /// Bind address, e.g. `127.0.0.1:0`.
    pub fn bind_addr(mut self, addr: impl Into<String>) -> Self {
        self.config.bind_addr = Some(addr.into());
        self
    }

    /// IPv6 bind address.
    pub fn bind_addr_v6(mut self, addr: impl Into<String>) -> Self {
        self.config.bind_addr_v6 = Some(addr.into());
        self
    }

    /// A peer's address ticket to load as a routing hint while the endpoint is built (repeatable).
    pub fn peer_addr(mut self, ticket: impl Into<String>) -> Self {
        self.config.peer_addrs.push(ticket.into());
        self
    }

    /// An address to advertise besides the bound ones.
    pub fn advertise_addr(mut self, addr: impl Into<String>) -> Self {
        self.config.advertise_addrs.push(addr.into());
        self
    }

    /// Relay URLs; selects [`RelayMode::Custom`].
    pub fn relay_urls<I, S>(mut self, urls: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        self.config.relay_mode = RelayMode::Custom(urls.into_iter().map(Into::into).collect());
        self
    }

    /// Trust this CA certificate for relays.
    pub fn relay_ca_cert(mut self, path: impl Into<PathBuf>) -> Self {
        self.config.relay_ca_certs.push(path.into());
        self
    }

    /// An extra inbound ALPN.
    pub fn alpn(mut self, alpn: impl Into<Vec<u8>>) -> Self {
        self.config.alpns.push(alpn.into());
        self
    }

    /// The DNS origin of a self-hosted discovery server.
    pub fn discovery_dns_origin(mut self, origin: impl Into<String>) -> Self {
        self.config.discovery_dns_origin = Some(origin.into());
        self
    }

    /// A pkarr relay of a self-hosted discovery server.
    pub fn discovery_pkarr_relay(mut self, url: impl Into<String>) -> Self {
        self.config.discovery_pkarr_relays.push(url.into());
        self
    }

    /// Turn the port mapper on or off.
    pub fn portmapper(mut self, enabled: bool) -> Self {
        self.config.portmapper_config = Some(if enabled { "enabled" } else { "disabled" }.into());
        self
    }

    /// An HTTP/SOCKS proxy URL.
    pub fn proxy_url(mut self, url: impl Into<String>) -> Self {
        self.config.proxy_url = Some(url.into());
        self
    }

    /// Cap concurrent bidirectional streams.
    pub fn transport_max_concurrent_bidi_streams(mut self, n: u64) -> Self {
        self.config.transport_max_concurrent_bidi_streams = Some(n);
        self
    }

    /// Cap concurrent unidirectional streams.
    pub fn transport_max_concurrent_uni_streams(mut self, n: u64) -> Self {
        self.config.transport_max_concurrent_uni_streams = Some(n);
        self
    }

    /// Per-stream receive window in bytes.
    pub fn transport_stream_receive_window(mut self, bytes: u64) -> Self {
        self.config.transport_stream_receive_window = Some(bytes);
        self
    }

    /// Connection receive window in bytes.
    pub fn transport_receive_window(mut self, bytes: u64) -> Self {
        self.config.transport_receive_window = Some(bytes);
        self
    }

    /// Connection send window in bytes.
    pub fn transport_send_window(mut self, bytes: u64) -> Self {
        self.config.transport_send_window = Some(bytes);
        self
    }

    /// Idle timeout in milliseconds.
    pub fn transport_max_idle_timeout_ms(mut self, ms: u64) -> Self {
        self.config.transport_max_idle_timeout_ms = Some(ms);
        self
    }

    /// Keep-alive interval in milliseconds.
    pub fn transport_keep_alive_interval_ms(mut self, ms: u64) -> Self {
        self.config.transport_keep_alive_interval_ms = Some(ms);
        self
    }

    /// Datagram receive buffer size.
    pub fn transport_datagram_receive_buffer_size(mut self, bytes: usize) -> Self {
        self.config.transport_datagram_receive_buffer_size = Some(bytes);
        self
    }

    /// Datagram send buffer size.
    pub fn transport_datagram_send_buffer_size(mut self, bytes: usize) -> Self {
        self.config.transport_datagram_send_buffer_size = Some(bytes);
        self
    }

    /// Label `aster.peer.bytes` per peer, for up to `cap` peers.
    pub fn metrics_peer_labels(mut self, cap: usize) -> Self {
        self.config.metrics_peer_labels = true;
        self.config.metrics_peer_label_cap = cap;
        self
    }

    /// Finish.
    pub fn build(self) -> AsterConfig {
        self.config
    }
}

#[cfg(test)]
mod wipe_tests {
    use super::*;

    #[test]
    fn the_copies_a_configuration_keeps_are_overwritten() {
        let mut copies = Wiped::default();
        let mut views = Views {
            strings: Wiped::default(),
            lists: Vec::new(),
        };
        let view = views.bytes(&[0xAB; 32]);
        copies.0.append(&mut views.strings.0);
        let before = unsafe { std::slice::from_raw_parts(view.ptr, view.len) }.to_vec();
        assert_eq!(before, vec![0xAB; 32]);
        // What `Drop` runs, observed while the memory is still ours.
        copies.wipe_all();
        // SAFETY: `copies` still owns the allocation `view` points into.
        let after = unsafe { std::slice::from_raw_parts(view.ptr, view.len) };
        assert_eq!(after, &[0u8; 32]);
    }
}

#[cfg(all(test, aster_sdk_linked))]
mod tests {
    use super::*;

    #[test]
    fn the_defaults_are_the_native_facades() {
        let c = AsterConfig::default();
        assert_eq!(c.blob_zstd_level, Some(3));
        assert!(c.reuse_last_port);
        assert_eq!(c.hook_timeout_ms, 5000);
        assert_eq!(c.hook_failure_mode, HookFailureMode::FailClosed);
        assert_eq!(c.relay_mode, RelayMode::Default);
        assert_eq!(c.metrics_peer_label_cap, 64);
        assert_eq!(c.hlc_max_offset, Duration::from_millis(500));
    }

    /// A well-formed Open address ticket (node id 0x11 x32, one direct address).
    const PEER_TICKET: &str = "aster16Yqsf3goQEuWFBv9Khj53eQ8vUiHT1DHqjcmacPT45b2HAwS72tZGrehkmy9";

    #[test]
    fn a_built_config_survives_the_library_layout_and_back() {
        let built = AsterConfig::builder()
            .persistent("/tmp/aster-sdk-config-test")
            .relay(RelayMode::Disabled)
            .bind_addr("127.0.0.1:0")
            .bind_addr_v6("[::1]:0")
            .gc_interval(Duration::from_secs(30))
            .blob_zstd_level(7)
            .docs_cache_bytes(1 << 20)
            .endpoint_lease_ttl(Duration::from_secs(90))
            .alpn(b"my/alpn".to_vec())
            .advertise_addr("203.0.113.5:4433")
            .peer_addr(PEER_TICKET)
            .infrastructure_key_exchange(KeyExchangePolicy::Require)
            .hlc_enabled(true)
            .hlc_max_offset(Duration::from_millis(250))
            .transport_max_idle_timeout_ms(12_000)
            .transport_send_fairness(Some(false))
            .portmapper(false)
            .metrics_peer_labels(8)
            .answer_calls_on_dialed_connections(true)
            .build();
        let abi = built
            .to_abi(&[b"aster/1".to_vec()])
            .expect("to the library's layout");
        let back = AsterConfig::from_loaded(&abi.owned, None).expect("read back");
        assert_eq!(back.storage_path, built.storage_path);
        assert_eq!(back.relay_mode, RelayMode::Disabled);
        assert_eq!(back.bind_addr.as_deref(), Some("127.0.0.1:0"));
        assert_eq!(back.bind_addr_v6.as_deref(), Some("[::1]:0"));
        assert_eq!(back.gc_interval, built.gc_interval);
        assert_eq!(back.blob_zstd_level, Some(7));
        assert_eq!(back.docs_cache_bytes, Some(1 << 20));
        assert_eq!(back.blobs_cache_bytes, None);
        assert_eq!(back.endpoint_lease_ttl, Some(Duration::from_secs(90)));
        assert_eq!(back.alpns, vec![b"my/alpn".to_vec(), b"aster/1".to_vec()]);
        assert_eq!(back.advertise_addrs, vec!["203.0.113.5:4433".to_string()]);
        assert_eq!(back.peer_addrs, vec![PEER_TICKET.to_string()]);
        assert_eq!(back.infrastructure_key_exchange, KeyExchangePolicy::Require);
        assert_eq!(back.http_key_exchange, KeyExchangePolicy::Prefer);
        assert!(back.hlc_enabled);
        assert_eq!(back.hlc_max_offset, Duration::from_millis(250));
        assert_eq!(back.transport_max_idle_timeout_ms, Some(12_000));
        assert_eq!(back.transport_send_fairness, Some(false));
        assert_eq!(back.transport_receive_window, None);
        assert_eq!(back.portmapper_config.as_deref(), Some("disabled"));
        assert!(back.metrics_peer_labels);
        assert_eq!(back.metrics_peer_label_cap, 8);
        assert!(back.answer_calls_on_dialed_connections);
    }
}
