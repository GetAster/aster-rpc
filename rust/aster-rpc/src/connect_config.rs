//! The `[connect]` section: which nodes a client may call for each service and how it fails
//! over between them.
//!
//! Plain data. The library is the parser and the validator: this type is built from, and turned
//! into, the JSON `aster_config_set_connect` takes (the TOML shape), and the library checks the
//! whole of it when a channel is made (`aster_channel_select`). So validation and the resolved
//! call policy are read from the library's [`SelectionReport`](crate::connect::SelectionReport)
//! instead of being computed again here. The live-override surface for a running node's
//! `[connect]` settings is not included in this release.

use std::collections::BTreeMap;
use std::time::Duration;

use serde_json::{json, Map, Value};

use crate::error::{Error, Result};
use crate::select::{Selector, TrustPublished};

/// Default [`RetryConfig::attempt_timeout`] with peer selection: 2 s.
pub const DEFAULT_ATTEMPT_TIMEOUT: Duration = Duration::from_millis(2000);
/// Default [`RetryConfig::max_attempts`].
pub const DEFAULT_MAX_ATTEMPTS: u32 = 3;
/// Default [`BreakerConfig::after_failures`] with peer selection.
pub const DEFAULT_BREAKER_AFTER_FAILURES: u32 = 5;
/// Default [`BreakerConfig::open_for`]: 30 s.
pub const DEFAULT_BREAKER_FOR: Duration = Duration::from_millis(30_000);
/// Default [`RetryConfig::backoff`]: 100 ms.
pub const DEFAULT_BACKOFF: Duration = Duration::from_millis(100);
/// Default [`RetryConfig::max_backoff`]: 5 s.
pub const DEFAULT_MAX_BACKOFF: Duration = Duration::from_millis(5000);

/// Where a target's candidates come from.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum CandidateSource {
    /// The explicit addresses in `endpoint_addrs` (and `endpoint_addr`).
    Static,
    /// Nodes with a fresh endpoint lease for the service in the registry doc.
    Registry,
    /// Origins that registered a route with aster-expose (edge only).
    Registered,
}

impl CandidateSource {
    fn parse(value: &str) -> Result<Self> {
        match value {
            "static" => Ok(Self::Static),
            "registry" => Ok(Self::Registry),
            "registered" => Ok(Self::Registered),
            _ => Err(Error::InvalidArgument(format!(
                "unknown candidate source {value:?} (expected static, registry or registered)"
            ))),
        }
    }

    /// The configuration spelling.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Static => "static",
            Self::Registry => "registry",
            Self::Registered => "registered",
        }
    }
}

/// What the client does when an attempt fails.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Failover {
    /// Move to another candidate (any method on an explicit refusal; only idempotent methods
    /// after the request may have been delivered). On one connection it is the same node.
    #[default]
    Any,
    /// Retry the same node only.
    SameNode,
    /// No retry: the first failure goes to the caller.
    None,
}

impl Failover {
    /// The configuration spelling.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Any => "any",
            Self::SameNode => "same-node",
            Self::None => "none",
        }
    }

    pub(crate) fn parse(value: &str) -> Result<Self> {
        match value {
            "any" => Ok(Self::Any),
            "same-node" => Ok(Self::SameNode),
            "none" => Ok(Self::None),
            _ => Err(Error::InvalidArgument(format!(
                "unknown failover {value:?} (expected any, same-node or none)"
            ))),
        }
    }
}

/// One ranking criterion in `[connect.rank] prefer`, in order.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RankBy {
    /// Same verified zone, then same verified region.
    Locality,
    /// What this client observes: in flight, latency, errors.
    Observed,
    /// Published load, as a tie-break only.
    Load,
}

impl RankBy {
    /// The configuration spelling.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Locality => "locality",
            Self::Observed => "observed",
            Self::Load => "load",
        }
    }

    fn parse(value: &str) -> Result<Self> {
        match value {
            "locality" => Ok(Self::Locality),
            "observed" => Ok(Self::Observed),
            "load" => Ok(Self::Load),
            _ => Err(Error::InvalidArgument(format!(
                "unknown rank criterion {value:?} (expected locality, observed or load)"
            ))),
        }
    }
}

/// Where a target looks up the holder of a lease (`holder_via`): the authority a `holder=` term
/// is resolved against.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum HolderVia {
    /// `grantor:<target name>`: an `aster.lease.Grantor` reached through that
    /// `[connect.targets]` entry.
    Grantor(String),
    /// `coordination:<group hex>/<namespace>`: an aster-coordination group and the namespace a
    /// resource string is a key in.
    Coordination { group: [u8; 32], namespace: String },
}

impl HolderVia {
    /// `grantor:<target name>` or `coordination:<64 hex>/<namespace>`.
    pub fn parse(value: &str) -> Result<Self> {
        let bad = |why: &str| {
            Error::InvalidArgument(format!(
                "holder_via {value:?}: {why} (expected \"grantor:<target name>\" or \
                 \"coordination:<group hex>/<namespace>\")"
            ))
        };
        if let Some(name) = value.strip_prefix("grantor:") {
            if name.trim().is_empty() {
                return Err(bad("the grantor target name is empty"));
            }
            return Ok(Self::Grantor(name.trim().to_string()));
        }
        if let Some(rest) = value.strip_prefix("coordination:") {
            let (group, namespace) = rest
                .split_once('/')
                .ok_or_else(|| bad("missing /<namespace>"))?;
            let group: [u8; 32] = hex::decode(group)
                .ok()
                .and_then(|b| b.try_into().ok())
                .ok_or_else(|| bad("the group id is not 32-byte hex"))?;
            if namespace.is_empty() {
                return Err(bad("the namespace is empty"));
            }
            return Ok(Self::Coordination {
                group,
                namespace: namespace.to_string(),
            });
        }
        Err(bad("unknown authority"))
    }

    /// The configuration spelling.
    pub fn as_string(&self) -> String {
        match self {
            Self::Grantor(name) => format!("grantor:{name}"),
            Self::Coordination { group, namespace } => {
                format!("coordination:{}/{namespace}", hex::encode(group))
            }
        }
    }
}

/// `[connect.retry]`: one attempt's timeout, how many attempts a call makes and the backoff
/// between them. In a target, unset fields inherit `[connect.retry]`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RetryConfig {
    /// One attempt's timeout, separate from the call deadline; zero means none. Default 2 s
    /// with peer selection, none on one connection.
    pub attempt_timeout: Option<Duration>,
    /// Attempts per call, at least 1. Default 3.
    pub max_attempts: Option<u32>,
    /// The first backoff before another attempt, doubling up to `max_backoff`. Default 100 ms.
    pub backoff: Option<Duration>,
    /// The longest backoff. Default 5 s.
    pub max_backoff: Option<Duration>,
}

/// `[connect.breaker]`: eject a node after consecutive failures. In a target, unset fields
/// inherit `[connect.breaker]`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct BreakerConfig {
    /// Consecutive failures that eject a node; zero turns the breaker off. Default 5 with peer
    /// selection, off on one connection.
    pub after_failures: Option<u32>,
    /// How long it stays ejected. Default 30 s.
    pub open_for: Option<Duration>,
}

/// `[connect.targets.<name>]`: settings for the services it lists. Every field left unset
/// inherits `[connect]`; `retry` and `breaker` inherit field by field.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct TargetConfig {
    /// Exact service names or a trailing `*` (`orders.*`). The longest match wins.
    pub services: Vec<String>,
    /// ANDed with `[connect] selector`, unless [`selector_replaces`](Self::selector_replaces).
    pub selector: Option<Selector>,
    /// The target's selector replaces the default instead of narrowing it.
    pub selector_replaces: bool,
    pub sources: Option<Vec<CandidateSource>>,
    pub endpoint_addrs: Option<Vec<String>>,
    pub failover: Option<Failover>,
    pub warm_connections: Option<u32>,
    pub rank: Option<Vec<RankBy>>,
    /// The call deadline for these services; zero means none.
    pub deadline: Option<Duration>,
    pub retry: RetryConfig,
    pub breaker: BreakerConfig,
    /// Where a `holder=` term is resolved.
    pub holder_via: Option<HolderVia>,
    /// Seed tickets for a `coordination:` authority.
    pub holder_seeds: Option<Vec<String>>,
}

/// `[connect]`: the defaults for every service a client calls, plus named targets that adjust
/// them.
///
/// A configuration with only `endpoint_addr` (on [`AsterConfig`](crate::AsterConfig)) is one
/// static candidate: no registry, no selection.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ConnectConfig {
    /// Which candidates are acceptable. TOML `selector`; env `ASTER_CONNECT_SELECTOR`.
    pub selector: Option<Selector>,
    /// Candidate sources. Default: `static` when there are endpoint addresses, `registry` when
    /// a registry is set. TOML `sources`; env `ASTER_CONNECT_SOURCES` (comma-separated).
    pub sources: Option<Vec<CandidateSource>>,
    /// The registry doc: a docs ticket, or the 64-character hex id of a namespace already on
    /// this node. TOML `registry`; env `ASTER_CONNECT_REGISTRY`.
    pub registry: Option<String>,
    /// Static candidates (`aster1…` tickets), with `endpoint_addr`. TOML `endpoint_addrs`; env
    /// `ASTER_CONNECT_ENDPOINT_ADDRS` (comma-separated).
    pub endpoint_addrs: Vec<String>,
    /// When published fields (`node.*`) count. TOML `trust_published`; env
    /// `ASTER_CONNECT_TRUST_PUBLISHED`.
    pub trust_published: TrustPublished,
    /// TOML `failover`; env `ASTER_CONNECT_FAILOVER`.
    pub failover: Failover,
    /// Keep the next N ranked nodes connected. TOML `warm_connections`; env
    /// `ASTER_CONNECT_WARM_CONNECTIONS`.
    pub warm_connections: u32,
    /// `[connect.rank] prefer`. Default locality, then observed.
    pub rank: Option<Vec<RankBy>>,
    /// The default call deadline: the whole budget of a call (dialing, every attempt and the
    /// backoff between them) unless the call sets its own. Zero means none, the default.
    pub deadline: Option<Duration>,
    /// `[connect.retry]`.
    pub retry: RetryConfig,
    /// `[connect.breaker]`.
    pub breaker: BreakerConfig,
    /// `[connect.targets.<name>]`; env `ASTER_CONNECT_TARGETS` (a JSON object of the same
    /// tables).
    pub targets: BTreeMap<String, TargetConfig>,
}

fn millis(d: Duration) -> u64 {
    d.as_millis().min(u128::from(u64::MAX)) as u64
}

fn retry_json(retry: &RetryConfig) -> Map<String, Value> {
    let mut o = Map::new();
    if let Some(t) = retry.attempt_timeout {
        o.insert("attempt_timeout_ms".into(), json!(millis(t)));
    }
    if let Some(n) = retry.max_attempts {
        o.insert("max_attempts".into(), json!(n));
    }
    if let Some(t) = retry.backoff {
        o.insert("backoff_ms".into(), json!(millis(t)));
    }
    if let Some(t) = retry.max_backoff {
        o.insert("max_backoff_ms".into(), json!(millis(t)));
    }
    o
}

fn breaker_json(breaker: &BreakerConfig) -> Map<String, Value> {
    let mut o = Map::new();
    if let Some(n) = breaker.after_failures {
        o.insert("after_failures".into(), json!(n));
    }
    if let Some(t) = breaker.open_for {
        o.insert("for_ms".into(), json!(millis(t)));
    }
    o
}

fn names<T: Copy>(values: &[T], name: fn(T) -> &'static str) -> Value {
    json!(values.iter().map(|v| name(*v)).collect::<Vec<_>>())
}

impl TargetConfig {
    fn to_json(&self) -> Value {
        let mut o = Map::new();
        o.insert("services".into(), json!(self.services));
        if let Some(s) = &self.selector {
            o.insert("selector".into(), json!(s.to_string()));
        }
        if self.selector_replaces {
            o.insert("selector_replaces".into(), json!(true));
        }
        if let Some(v) = &self.sources {
            o.insert("sources".into(), names(v, CandidateSource::as_str));
        }
        if let Some(v) = &self.endpoint_addrs {
            o.insert("endpoint_addrs".into(), json!(v));
        }
        if let Some(v) = self.failover {
            o.insert("failover".into(), json!(v.as_str()));
        }
        if let Some(v) = self.warm_connections {
            o.insert("warm_connections".into(), json!(v));
        }
        if let Some(v) = &self.rank {
            o.insert("rank".into(), json!({ "prefer": names(v, RankBy::as_str) }));
        }
        if let Some(d) = self.deadline {
            o.insert("deadline_ms".into(), json!(millis(d)));
        }
        if self.retry != RetryConfig::default() {
            o.insert("retry".into(), Value::Object(retry_json(&self.retry)));
        }
        if self.breaker != BreakerConfig::default() {
            o.insert("breaker".into(), Value::Object(breaker_json(&self.breaker)));
        }
        if let Some(via) = &self.holder_via {
            o.insert("holder_via".into(), json!(via.as_string()));
        }
        if let Some(seeds) = &self.holder_seeds {
            o.insert("holder_seeds".into(), json!(seeds));
        }
        Value::Object(o)
    }

    fn from_json(label: &str, value: &Value, check: bool) -> Result<Self> {
        let o = object(label, value)?;
        reject_unknown(
            label,
            o,
            &[
                "services",
                "selector",
                "selector_replaces",
                "sources",
                "endpoint_addrs",
                "failover",
                "warm_connections",
                "rank",
                "deadline_ms",
                "retry",
                "breaker",
                "holder_via",
                "holder_seeds",
            ],
        )?;
        let services = o
            .get("services")
            .map(|v| strings(label, "services", v))
            .transpose()?
            .ok_or_else(|| Error::InvalidArgument(format!("{label}: services is required")))?
            .into_iter()
            .map(|s| s.trim().to_string())
            .collect();
        Ok(Self {
            services,
            selector: optional_selector(label, o, check)?,
            selector_replaces: o
                .get("selector_replaces")
                .map(|v| boolean(label, "selector_replaces", v))
                .transpose()?
                .unwrap_or(false),
            sources: o.get("sources").map(|v| sources(label, v)).transpose()?,
            endpoint_addrs: o
                .get("endpoint_addrs")
                .map(|v| strings(label, "endpoint_addrs", v))
                .transpose()?,
            failover: o
                .get("failover")
                .map(|v| text(label, "failover", v).and_then(|s| Failover::parse(&s)))
                .transpose()?,
            warm_connections: o
                .get("warm_connections")
                .map(|v| uint32(label, "warm_connections", v))
                .transpose()?,
            rank: o.get("rank").map(|v| rank(label, v)).transpose()?,
            deadline: o
                .get("deadline_ms")
                .map(|v| unsigned(label, "deadline_ms", v).map(Duration::from_millis))
                .transpose()?,
            retry: o
                .get("retry")
                .map(|v| retry_from_json(label, v))
                .transpose()?
                .unwrap_or_default(),
            breaker: o
                .get("breaker")
                .map(|v| breaker_from_json(label, v))
                .transpose()?
                .unwrap_or_default(),
            holder_via: o
                .get("holder_via")
                .map(|v| text(label, "holder_via", v))
                .transpose()?
                .filter(|v| !v.trim().is_empty())
                .map(|v| HolderVia::parse(v.trim()))
                .transpose()?,
            holder_seeds: o
                .get("holder_seeds")
                .map(|v| strings(label, "holder_seeds", v))
                .transpose()?,
        })
    }
}

fn object<'a>(label: &str, value: &'a Value) -> Result<&'a Map<String, Value>> {
    value
        .as_object()
        .ok_or_else(|| Error::InvalidArgument(format!("{label}: expected a JSON object")))
}

fn reject_unknown(label: &str, o: &Map<String, Value>, known: &[&str]) -> Result<()> {
    match o.keys().find(|k| !known.contains(&k.as_str())) {
        Some(key) => Err(Error::InvalidArgument(format!(
            "{label}: unknown key {key}"
        ))),
        None => Ok(()),
    }
}

fn text(label: &str, key: &str, value: &Value) -> Result<String> {
    value
        .as_str()
        .map(str::to_string)
        .ok_or_else(|| Error::InvalidArgument(format!("{label}: {key} must be a string")))
}

fn boolean(label: &str, key: &str, value: &Value) -> Result<bool> {
    value
        .as_bool()
        .ok_or_else(|| Error::InvalidArgument(format!("{label}: {key} must be a boolean")))
}

fn unsigned(label: &str, key: &str, value: &Value) -> Result<u64> {
    value.as_u64().ok_or_else(|| {
        Error::InvalidArgument(format!("{label}: {key} must be a non-negative integer"))
    })
}

fn uint32(label: &str, key: &str, value: &Value) -> Result<u32> {
    u32::try_from(unsigned(label, key, value)?)
        .map_err(|_| Error::InvalidArgument(format!("{label}: {key} is out of range")))
}

fn strings(label: &str, key: &str, value: &Value) -> Result<Vec<String>> {
    value
        .as_array()
        .and_then(|items| {
            items
                .iter()
                .map(|v| v.as_str().map(str::to_string))
                .collect::<Option<Vec<_>>>()
        })
        .ok_or_else(|| Error::InvalidArgument(format!("{label}: {key} must be a list of strings")))
}

fn sources(label: &str, value: &Value) -> Result<Vec<CandidateSource>> {
    strings(label, "sources", value)?
        .iter()
        .map(|s| CandidateSource::parse(s).map_err(|e| prefixed(label, e)))
        .collect()
}

fn rank(label: &str, value: &Value) -> Result<Vec<RankBy>> {
    let o = object(label, value)?;
    reject_unknown(label, o, &["prefer"])?;
    strings(
        label,
        "rank.prefer",
        o.get("prefer").unwrap_or(&Value::Array(Vec::new())),
    )?
    .iter()
    .map(|s| RankBy::parse(s).map_err(|e| prefixed(label, e)))
    .collect()
}

fn prefixed(label: &str, error: Error) -> Error {
    match error {
        Error::InvalidArgument(why) => Error::InvalidArgument(format!("{label}: {why}")),
        other => other,
    }
}

fn retry_from_json(label: &str, value: &Value) -> Result<RetryConfig> {
    let label = &format!("{label}.retry");
    let o = object(label, value)?;
    reject_unknown(
        label,
        o,
        &[
            "attempt_timeout_ms",
            "max_attempts",
            "backoff_ms",
            "max_backoff_ms",
        ],
    )?;
    let duration = |key: &str| -> Result<Option<Duration>> {
        o.get(key)
            .map(|v| unsigned(label, key, v).map(Duration::from_millis))
            .transpose()
    };
    Ok(RetryConfig {
        attempt_timeout: duration("attempt_timeout_ms")?,
        max_attempts: o
            .get("max_attempts")
            .map(|v| uint32(label, "max_attempts", v))
            .transpose()?,
        backoff: duration("backoff_ms")?,
        max_backoff: duration("max_backoff_ms")?,
    })
}

fn breaker_from_json(label: &str, value: &Value) -> Result<BreakerConfig> {
    let label = &format!("{label}.breaker");
    let o = object(label, value)?;
    reject_unknown(label, o, &["after_failures", "for_ms"])?;
    Ok(BreakerConfig {
        after_failures: o
            .get("after_failures")
            .map(|v| uint32(label, "after_failures", v))
            .transpose()?,
        open_for: o
            .get("for_ms")
            .map(|v| unsigned(label, "for_ms", v).map(Duration::from_millis))
            .transpose()?,
    })
}

/// A selector in a JSON object. `check` runs it through the library's parser (a selector typed
/// by the caller); a selector the library itself printed is taken as it is.
fn optional_selector(label: &str, o: &Map<String, Value>, check: bool) -> Result<Option<Selector>> {
    let Some(value) = o.get("selector") else {
        return Ok(None);
    };
    let value = text(label, "selector", value)?;
    if value.trim().is_empty() {
        return Ok(None);
    }
    Ok(Some(if check {
        value
            .parse()
            .map_err(|e| Error::InvalidArgument(format!("{label}: selector {value:?}: {e}")))?
    } else {
        Selector::from_normalised(value)
    }))
}

/// Keys `[connect]` accepts (`endpoint_addr` is `AsterConfig`'s).
const CONNECT_KEYS: &[&str] = &[
    "endpoint_addr",
    "endpoint_addrs",
    "selector",
    "sources",
    "registry",
    "trust_published",
    "failover",
    "warm_connections",
    "rank",
    "deadline_ms",
    "retry",
    "breaker",
    "targets",
];

impl ConnectConfig {
    /// The settings in the TOML shape the library's `aster_config_set_connect` takes. Unset
    /// settings, and ones at their default, are left out; [`from_json`](Self::from_json) reads
    /// it back unchanged.
    pub fn to_json(&self) -> Value {
        let mut out = Map::new();
        if let Some(s) = &self.selector {
            out.insert("selector".into(), json!(s.to_string()));
        }
        if let Some(v) = self.sources.as_deref().filter(|v| !v.is_empty()) {
            out.insert("sources".into(), names(v, CandidateSource::as_str));
        }
        if let Some(r) = &self.registry {
            out.insert("registry".into(), json!(r));
        }
        if !self.endpoint_addrs.is_empty() {
            out.insert("endpoint_addrs".into(), json!(self.endpoint_addrs));
        }
        if self.trust_published != TrustPublished::default() {
            out.insert(
                "trust_published".into(),
                json!(self.trust_published.as_str()),
            );
        }
        if self.failover != Failover::default() {
            out.insert("failover".into(), json!(self.failover.as_str()));
        }
        if self.warm_connections != 0 {
            out.insert("warm_connections".into(), json!(self.warm_connections));
        }
        if let Some(v) = self.rank.as_deref().filter(|v| !v.is_empty()) {
            out.insert("rank".into(), json!({ "prefer": names(v, RankBy::as_str) }));
        }
        if let Some(d) = self.deadline {
            out.insert("deadline_ms".into(), json!(millis(d)));
        }
        let retry = retry_json(&self.retry);
        if !retry.is_empty() {
            out.insert("retry".into(), Value::Object(retry));
        }
        let breaker = breaker_json(&self.breaker);
        if !breaker.is_empty() {
            out.insert("breaker".into(), Value::Object(breaker));
        }
        if !self.targets.is_empty() {
            out.insert(
                "targets".into(),
                Value::Object(
                    self.targets
                        .iter()
                        .map(|(name, t)| (name.clone(), t.to_json()))
                        .collect(),
                ),
            );
        }
        Value::Object(out)
    }

    /// `[connect]` from JSON in the TOML shape (`{"selector": "role=orders", "retry":
    /// {"max_attempts": 2}}`), as the language bindings pass it. `endpoint_addr` is
    /// `AsterConfig`'s and is refused here. Selectors go through the library's parser; the rest
    /// is validated when a client starts.
    pub fn from_json(settings: &Value) -> Result<Self> {
        if settings.get("endpoint_addr").is_some() {
            return Err(Error::InvalidArgument(
                "connect JSON: endpoint_addr is AsterConfig's, not [connect]'s".into(),
            ));
        }
        Self::parse_json(settings, true)
    }

    /// What the library printed for a loaded configuration: `endpoint_addr` is the caller's to
    /// split off, and nothing in it needs checking again.
    pub(crate) fn from_library_json(settings: &Value) -> Result<(Self, Option<String>)> {
        let mut without = settings.clone();
        let endpoint_addr = without
            .as_object_mut()
            .and_then(|o| o.remove("endpoint_addr"))
            .and_then(|v| v.as_str().map(str::to_string));
        Ok((Self::parse_json(&without, false)?, endpoint_addr))
    }

    fn parse_json(settings: &Value, check: bool) -> Result<Self> {
        let label = "connect JSON";
        let o = settings.as_object().ok_or_else(|| {
            Error::InvalidArgument(format!("{label}: [connect]: expected a JSON object"))
        })?;
        reject_unknown(label, o, CONNECT_KEYS)?;
        let mut out = Self {
            selector: optional_selector(label, o, check)?,
            ..Self::default()
        };
        if let Some(v) = o.get("sources") {
            out.sources = Some(sources(label, v)?);
        }
        if let Some(v) = o.get("registry") {
            out.registry = Some(text(label, "registry", v)?);
        }
        if let Some(v) = o.get("endpoint_addrs") {
            out.endpoint_addrs = strings(label, "endpoint_addrs", v)?
                .into_iter()
                .filter(|a| !a.is_empty())
                .collect();
        }
        if let Some(v) = o.get("trust_published") {
            let value = text(label, "trust_published", v)?;
            out.trust_published = TrustPublished::parse(&value).ok_or_else(|| {
                Error::InvalidArgument(format!(
                    "{label}: unknown trust_published {value:?} (expected admitted, never or \
                     unverified)"
                ))
            })?;
        }
        if let Some(v) = o.get("failover") {
            out.failover =
                Failover::parse(&text(label, "failover", v)?).map_err(|e| prefixed(label, e))?;
        }
        if let Some(v) = o.get("warm_connections") {
            out.warm_connections = uint32(label, "warm_connections", v)?;
        }
        if let Some(v) = o.get("rank") {
            out.rank = Some(rank(label, v)?);
        }
        if let Some(v) = o.get("deadline_ms") {
            out.deadline = Some(Duration::from_millis(unsigned(label, "deadline_ms", v)?));
        }
        if let Some(v) = o.get("retry") {
            out.retry = retry_from_json(label, v)?;
        }
        if let Some(v) = o.get("breaker") {
            out.breaker = breaker_from_json(label, v)?;
        }
        if let Some(v) = o.get("targets") {
            let targets = object(label, v)?;
            for (name, target) in targets {
                let label = format!("{label}.targets.{name}");
                out.targets.insert(
                    name.clone(),
                    TargetConfig::from_json(&label, target, check)?,
                );
            }
        }
        Ok(out)
    }

    /// Whether any setting asks for selection beyond one static address. The call policy alone
    /// (`failover`, `deadline_ms`, `[connect.retry]`, `[connect.breaker]`) does not: a client
    /// with one server applies it to that server's connection.
    pub fn is_configured(&self) -> bool {
        let policy_only = Self {
            failover: Failover::default(),
            deadline: None,
            retry: RetryConfig::default(),
            breaker: BreakerConfig::default(),
            ..self.clone()
        };
        policy_only != Self::default()
    }
}

/// How a call retries, backs off, ejects failing nodes and spends its deadline: one service's
/// `failover`, `[connect.retry]`, `[connect.breaker]` and `deadline_ms`, resolved by the
/// library and read from its [`SelectionReport`](crate::connect::SelectionReport).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CallPolicy {
    pub failover: Failover,
    /// Attempts per call, at least 1 (1 with `failover = "none"`).
    pub max_attempts: u32,
    /// One attempt's timeout; `None` for none.
    pub attempt_timeout: Option<Duration>,
    /// The first backoff, doubling up to `max_backoff`.
    pub backoff: Duration,
    pub max_backoff: Duration,
    /// Eject after this many consecutive failures, for this long; `None` when the breaker is
    /// off.
    pub breaker: Option<(u32, Duration)>,
    /// The call deadline when a call sets none; `None` for none.
    pub deadline: Option<Duration>,
}

/// One service's effective settings: `[connect]` with the matching target applied.
#[derive(Clone, Debug, PartialEq)]
pub struct ResolvedTarget {
    /// The matching target's name; `None` for the `[connect]` defaults.
    pub name: Option<String>,
    /// The effective selector (empty matches every candidate).
    pub selector: Selector,
    pub sources: Vec<CandidateSource>,
    pub endpoint_addrs: Vec<String>,
    pub registry: Option<String>,
    pub trust_published: TrustPublished,
    pub warm_connections: u32,
    pub rank: Vec<RankBy>,
    /// Retries, backoff, breaker and deadline.
    pub policy: CallPolicy,
    /// The matching target's holder authority.
    pub holder_via: Option<HolderVia>,
    /// The matching target's `holder_seeds`.
    pub holder_seeds: Vec<String>,
}

impl CandidateSource {
    pub(crate) fn from_name(value: &str) -> Result<Self> {
        Self::parse(value)
    }
}

impl RankBy {
    pub(crate) fn from_name(value: &str) -> Result<Self> {
        Self::parse(value)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The native facade's `json_round_trip` test (`aster/src/config/connect.rs`), with the
    /// same document. The selectors are already in normal form, so the library is not called;
    /// the reader still links its parser, so this runs only where a library is linked.
    #[cfg(aster_sdk_linked)]
    #[test]
    fn json_round_trip() {
        let json = serde_json::json!({
            "selector": "role=orders",
            "sources": ["static", "registry"],
            "registry": "aster1reg",
            "endpoint_addrs": ["aster1a"],
            "trust_published": "unverified",
            "failover": "same-node",
            "warm_connections": 2,
            "rank": { "prefer": ["observed"] },
            "deadline_ms": 9000,
            "retry": { "attempt_timeout_ms": 500, "max_attempts": 4, "backoff_ms": 20,
                       "max_backoff_ms": 800 },
            "breaker": { "after_failures": 0, "for_ms": 1000 },
            "targets": { "o": { "services": ["orders.*"], "selector": "node.attr.env=prod",
                                "selector_replaces": true, "failover": "none",
                                "deadline_ms": 100, "retry": { "backoff_ms": 5 } } },
        });
        let (config, addr) = ConnectConfig::from_library_json(&json).expect("parses");
        assert_eq!(addr, None);
        assert_eq!(config.to_json(), json);
        assert_eq!(
            ConnectConfig::from_library_json(&config.to_json())
                .expect("again")
                .0,
            config
        );
        assert_eq!(ConnectConfig::default().to_json(), serde_json::json!({}));
    }

    /// `from_json` puts selectors through the library's parser, so it needs a linked library.
    #[cfg(aster_sdk_linked)]
    #[test]
    fn the_public_json_reader_refuses_endpoint_addr_and_unknown_keys() {
        assert!(ConnectConfig::from_json(&serde_json::json!({ "endpoint_addr": "x" })).is_err());
        assert!(ConnectConfig::from_json(&serde_json::json!({ "nope": 1 })).is_err());
    }

    #[test]
    fn a_policy_alone_is_not_selection() {
        let policy = ConnectConfig {
            failover: Failover::None,
            deadline: Some(Duration::from_secs(1)),
            retry: RetryConfig {
                max_attempts: Some(2),
                ..RetryConfig::default()
            },
            ..ConnectConfig::default()
        };
        assert!(!policy.is_configured());
        let selecting = ConnectConfig {
            endpoint_addrs: vec!["aster1a".into()],
            ..policy
        };
        assert!(selecting.is_configured());
    }

    #[test]
    fn holder_via_round_trips_and_refuses_what_native_refuses() {
        let coordination = format!("coordination:{}/ns", "ab".repeat(32));
        for text in ["grantor:orders", coordination.as_str()] {
            assert_eq!(HolderVia::parse(text).expect("parses").as_string(), text);
        }
        for text in [
            "grantor:",
            "coordination:zz/ns",
            "coordination:abcd",
            "other:x",
        ] {
            assert!(HolderVia::parse(text).is_err(), "{text}");
        }
    }
}
