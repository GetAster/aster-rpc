//! The selection report's Fory wire (`aster.connect.SelectionReport`): what
//! `aster_channel_selection_report` returns (ABI 9.20), decoded here.
//!
//! The shapes are the native facade's (`aster/src/connect/wire.rs`), field for field and with
//! the same by-name registrations: integers are explicit `i32`/`i64`, strings are empty for
//! "none" and a presence bool accompanies a string where "none" and "empty" differ. The types
//! live in a runtime of their own, as natively: Fory's by-name registry has no index collisions
//! with application types only while each side keeps its own.

use std::sync::OnceLock;
use std::time::Duration;

use fory_core::Fory;
use fory_derive::ForyStruct;

use super::{CandidateReport, SelectionReport};
use crate::connect_config::{
    CallPolicy, CandidateSource, Failover, HolderVia, RankBy, ResolvedTarget,
};
use crate::error::{Error, Result};
use crate::select::{Selector, TrustPublished};

/// Version of the encoding (field 1).
pub(crate) const SELECTION_REPORT_VERSION: i32 = 1;

/// `parts` bit: the effective settings for the service. Never blocks.
pub(crate) const PART_TARGET: u32 = 1;
/// `parts` bit: node ids with an open connection. Never blocks.
pub(crate) const PART_CONNECTED: u32 = 2;
/// `parts` bit: each candidate and why it is or is not eligible. Dials, so it blocks.
pub(crate) const PART_CANDIDATES: u32 = 4;

/// `aster.connect.CallPolicy`.
#[derive(ForyStruct, Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct CallPolicyWire {
    /// `any`, `same-node` or `none`.
    #[fory(id = 1)]
    pub failover: String,
    #[fory(id = 2)]
    pub max_attempts: i32,
    /// -1 for none.
    #[fory(id = 3)]
    pub attempt_timeout_ms: i64,
    #[fory(id = 4)]
    pub backoff_ms: i64,
    #[fory(id = 5)]
    pub max_backoff_ms: i64,
    /// 0 when the breaker is off.
    #[fory(id = 6)]
    pub breaker_failures: i32,
    #[fory(id = 7)]
    pub breaker_cooldown_ms: i64,
    /// -1 for none.
    #[fory(id = 8)]
    pub deadline_ms: i64,
}

/// `aster.connect.SelectionTarget`.
#[derive(ForyStruct, Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct SelectionTargetWire {
    /// Empty for the `[connect]` defaults; see `has_name`.
    #[fory(id = 1)]
    pub name: String,
    #[fory(id = 2)]
    pub has_name: bool,
    #[fory(id = 3)]
    pub selector: String,
    /// `static`, `registry` or `registered`.
    #[fory(id = 4)]
    pub sources: Vec<String>,
    #[fory(id = 5)]
    pub endpoint_addrs: Vec<String>,
    #[fory(id = 6)]
    pub registry: String,
    #[fory(id = 7)]
    pub has_registry: bool,
    /// `admitted`, `never` or `unverified`.
    #[fory(id = 8)]
    pub trust_published: String,
    #[fory(id = 9)]
    pub warm_connections: i32,
    /// `locality`, `observed` or `load`.
    #[fory(id = 10)]
    pub rank: Vec<String>,
    #[fory(id = 11)]
    pub policy: CallPolicyWire,
    /// `grantor:<name>` or `coordination:<group hex>/<namespace>`; empty for none.
    #[fory(id = 12)]
    pub holder_via: String,
    #[fory(id = 13)]
    pub holder_seeds: Vec<String>,
}

/// `aster.connect.CandidateReport`.
#[derive(ForyStruct, Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct CandidateReportWire {
    /// The full 64-hex node id.
    #[fory(id = 1)]
    pub id: String,
    #[fory(id = 2)]
    pub eligible: bool,
    /// Empty when eligible.
    #[fory(id = 3)]
    pub rejection: String,
}

/// `aster.connect.SelectionReport`.
#[derive(ForyStruct, Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct SelectionReportWire {
    #[fory(id = 1)]
    pub v: i32,
    /// The `PART_*` bits that were produced.
    #[fory(id = 2)]
    pub parts: i32,
    #[fory(id = 3)]
    pub service: String,
    /// The target's selector ANDed with the narrowing one; empty matches every candidate.
    #[fory(id = 4)]
    pub selector: String,
    /// The candidates' registry has not loaded yet.
    #[fory(id = 5)]
    pub pending: bool,
    #[fory(id = 6)]
    pub candidates: Vec<CandidateReportWire>,
    /// Sorted node ids with an open connection.
    #[fory(id = 7)]
    pub connected: Vec<String>,
    #[fory(id = 8)]
    pub target: SelectionTargetWire,
}

static FORY: OnceLock<Fory> = OnceLock::new();

fn fory() -> &'static Fory {
    FORY.get_or_init(|| {
        let mut f = crate::rpc::codec::new_payload_fory();
        f.register_by_name::<CallPolicyWire>("aster.connect.CallPolicy")
            .expect("register CallPolicyWire");
        f.register_by_name::<SelectionTargetWire>("aster.connect.SelectionTarget")
            .expect("register SelectionTargetWire");
        f.register_by_name::<CandidateReportWire>("aster.connect.CandidateReport")
            .expect("register CandidateReportWire");
        f.register_by_name::<SelectionReportWire>("aster.connect.SelectionReport")
            .expect("register SelectionReportWire");
        f
    })
}

impl SelectionReportWire {
    /// Decode a report; refuses another version (native does the same).
    pub(crate) fn decode(bytes: &[u8]) -> Result<Self> {
        let wire: Self = fory()
            .deserialize(bytes)
            .map_err(|e| Error::InvalidArgument(format!("selection report Fory decode: {e}")))?;
        if wire.v != SELECTION_REPORT_VERSION {
            return Err(Error::InvalidArgument(format!(
                "selection report version must be {SELECTION_REPORT_VERSION}, got {}",
                wire.v
            )));
        }
        Ok(wire)
    }

    #[cfg(test)]
    pub(crate) fn encode(&self) -> Result<Vec<u8>> {
        fory()
            .serialize(self)
            .map_err(|e| Error::InvalidArgument(format!("selection report Fory encode: {e}")))
    }

    /// The candidate half as the native [`SelectionReport`].
    pub(crate) fn to_report(&self) -> SelectionReport {
        SelectionReport {
            service: self.service.clone(),
            selector: self.selector.clone(),
            pending: self.pending,
            candidates: self
                .candidates
                .iter()
                .map(|c| CandidateReport {
                    id: c.id.clone(),
                    rejection: (!c.eligible).then(|| c.rejection.clone()),
                })
                .collect(),
        }
    }
}

fn optional_millis(ms: i64) -> Option<Duration> {
    u64::try_from(ms).ok().map(Duration::from_millis)
}

fn millis(ms: i64) -> Duration {
    Duration::from_millis(u64::try_from(ms).unwrap_or(0))
}

impl CallPolicyWire {
    fn lower(&self) -> Result<CallPolicy> {
        Ok(CallPolicy {
            failover: Failover::parse(&self.failover)?,
            max_attempts: u32::try_from(self.max_attempts).unwrap_or(0),
            attempt_timeout: optional_millis(self.attempt_timeout_ms),
            backoff: millis(self.backoff_ms),
            max_backoff: millis(self.max_backoff_ms),
            breaker: (self.breaker_failures > 0).then(|| {
                (
                    u32::try_from(self.breaker_failures).unwrap_or(u32::MAX),
                    millis(self.breaker_cooldown_ms),
                )
            }),
            deadline: optional_millis(self.deadline_ms),
        })
    }
}

impl SelectionTargetWire {
    pub(crate) fn lower(&self) -> Result<ResolvedTarget> {
        Ok(ResolvedTarget {
            name: self.has_name.then(|| self.name.clone()),
            selector: Selector::from_normalised(self.selector.clone()),
            sources: self
                .sources
                .iter()
                .map(|s| CandidateSource::from_name(s))
                .collect::<Result<_>>()?,
            endpoint_addrs: self.endpoint_addrs.clone(),
            registry: self.has_registry.then(|| self.registry.clone()),
            trust_published: TrustPublished::parse(&self.trust_published).ok_or_else(|| {
                Error::InvalidArgument(format!(
                    "selection report: unknown trust_published {:?}",
                    self.trust_published
                ))
            })?,
            warm_connections: u32::try_from(self.warm_connections).unwrap_or(0),
            rank: self
                .rank
                .iter()
                .map(|r| RankBy::from_name(r))
                .collect::<Result<_>>()?,
            policy: self.policy.lower()?,
            holder_via: (!self.holder_via.is_empty())
                .then(|| HolderVia::parse(&self.holder_via))
                .transpose()?,
            holder_seeds: self.holder_seeds.clone(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> SelectionReportWire {
        SelectionReportWire {
            v: SELECTION_REPORT_VERSION,
            parts: 7,
            service: "orders.v1.Orders".into(),
            selector: "role=orders".into(),
            pending: true,
            candidates: vec![
                CandidateReportWire {
                    id: "ab".repeat(32),
                    eligible: true,
                    rejection: String::new(),
                },
                CandidateReportWire {
                    id: "cd".repeat(32),
                    eligible: false,
                    rejection: "ejected after failures".into(),
                },
            ],
            connected: vec!["ab".repeat(32)],
            target: SelectionTargetWire {
                name: "orders".into(),
                has_name: true,
                sources: vec!["static".into(), "registry".into()],
                trust_published: "admitted".into(),
                rank: vec!["locality".into()],
                policy: CallPolicyWire {
                    failover: "same-node".into(),
                    max_attempts: 3,
                    attempt_timeout_ms: -1,
                    backoff_ms: 100,
                    max_backoff_ms: 5000,
                    breaker_failures: 5,
                    breaker_cooldown_ms: 30_000,
                    deadline_ms: 5000,
                },
                ..Default::default()
            },
        }
    }

    /// The native facade's three wire tests (`aster/src/connect/wire.rs`), on this decoder.
    #[test]
    fn a_report_survives_encode_and_decode() {
        let wire = sample();
        assert_eq!(
            SelectionReportWire::decode(&wire.encode().unwrap()).unwrap(),
            wire
        );
    }

    #[test]
    fn the_native_report_is_rebuilt_from_the_wire_with_full_ids() {
        let native = sample().to_report();
        assert_eq!(native.service, "orders.v1.Orders");
        assert!(native.pending);
        assert_eq!(native.eligible(), 1);
        assert_eq!(native.candidates[0].id.len(), 64);
        assert_eq!(native.candidates[0].rejection, None);
        assert_eq!(
            native.candidates[1].rejection.as_deref(),
            Some("ejected after failures")
        );
    }

    #[test]
    fn another_version_is_refused() {
        let mut wire = sample();
        wire.v = SELECTION_REPORT_VERSION + 1;
        let err = SelectionReportWire::decode(&wire.encode().unwrap()).unwrap_err();
        assert!(err.to_string().contains("version must be 1"), "{err}");
    }

    #[test]
    fn the_target_is_lowered_to_the_native_shape() {
        let target = sample().target.lower().expect("lowers");
        assert_eq!(target.name.as_deref(), Some("orders"));
        assert_eq!(
            target.sources,
            [CandidateSource::Static, CandidateSource::Registry]
        );
        assert_eq!(target.registry, None);
        assert_eq!(target.policy.failover, Failover::SameNode);
        assert_eq!(target.policy.attempt_timeout, None);
        assert_eq!(target.policy.deadline, Some(Duration::from_secs(5)));
        assert_eq!(target.policy.breaker, Some((5, Duration::from_secs(30))));
        let mut bad = sample().target;
        bad.rank = vec!["nearest".into()];
        assert!(bad.lower().is_err());
    }
}
