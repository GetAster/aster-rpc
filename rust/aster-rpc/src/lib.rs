#![doc = include_str!("../README.md")]
// The README's build script is a whole `build.rs`, so its `fn main` is the point.
#![allow(clippy::needless_doctest_main)]
#![deny(unsafe_op_in_unsafe_fn)]

// Lets `#[derive(aster::AsterType)]` (which emits `::aster::...` paths) be used on types defined
// inside this crate itself, like `rpc::Empty`.
extern crate self as aster;

/// This crate's version.
pub const VERSION: &str = env!("CARGO_PKG_VERSION");

#[doc = include_str!("../GUARANTEES.md")]
pub mod guarantees {}

// The handle layer is reached through the safe types above it.
#[allow(dead_code)]
mod abi;
pub mod audit_outbox;
pub mod authority;
mod bridge;
pub mod composition;
mod config;
pub mod connect;
mod connect_config;
pub mod delegation;
mod docs;
pub mod enrollment;
mod enrollment_config;
mod error;
pub mod gate;
pub mod grants;
mod id;
mod identity_config;
mod invites;
mod net;
mod node;
pub mod ops;
pub mod rpc;
pub mod select;
mod ticket;

pub use bridge::{blocking_pool_stats, configure_blocking_pool, PoolConfig, PoolStats};
pub use config::{
    AsterConfig, AsterConfigBuilder, DiscoveryMode, HookFailureMode, KeyExchangePolicy, RelayMode,
    DEFAULT_BLOB_ZSTD_LEVEL, DEFAULT_ENDPOINT_LEASE_REFRESH, DEFAULT_ENDPOINT_LEASE_TTL,
    DEFAULT_HLC_MAX_OFFSET, DEFAULT_METRICS_PEER_LABEL_CAP,
};
pub use connect::{
    BreakerConfig, CallPolicy, CandidateSource, ConnectConfig, Failover, HolderVia, RankBy,
    ResolvedTarget, RetryConfig, TargetConfig, DEFAULT_ATTEMPT_TIMEOUT, DEFAULT_BACKOFF,
    DEFAULT_BREAKER_AFTER_FAILURES, DEFAULT_BREAKER_FOR, DEFAULT_MAX_ATTEMPTS, DEFAULT_MAX_BACKOFF,
};
pub use docs::{
    AuthorityFingerprint, AuthorityReport, ContentPending, Doc, DocEntry, Docs, DownloadStatus,
    LocalAccess, RootAuthor, RootRecordRead, RootRecordReader, ShareMode,
};
pub use enrollment_config::{
    EnrollmentConfig, EnrollmentLimits, InviteAttributeValue, InviteProfileConfig,
    IssuerNamingConfig, RoleMappingConfig, DEFAULT_ROLE_ATTRIBUTE,
};
pub use error::{
    AbiFailure, Error, Result, DRAINING_DETAIL_KEY, NOT_DISPATCHED_DETAIL_KEY,
    SERVER_CLOSED_DETAIL_KEY,
};
pub use grants::NamespaceCapability;
pub use id::{
    AuthorId, Hash, NamespaceId, NamespaceSecret, NodeAddr, NodeId, PublicKey, SecretKey,
};
pub use identity_config::{
    CallerBinding, TrustedIssuer, DEFAULT_CLOCK_LEEWAY_SECS, DEFAULT_EDGE_TOKEN_MAX_LIFETIME_SECS,
    DEFAULT_MAX_KEY_SET_AGE_SECS, DEFAULT_PROVIDER_TOKEN_LIFETIME_SECS,
};
pub use net::{PathInfo, PathRemote};
pub use node::{Node, DIAL_DEADLINE_REASON, RPC_ALPN};
pub use ticket::{Credential, Ticket};

// Convenience: `#[aster::service]` and `#[derive(aster::AsterType)]` at the crate root (both
// also available under `aster::rpc`).
pub use rpc::{service, AsterServer, AsterType};
