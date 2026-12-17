//! A call's report: which node served it and what each attempt did (`aster_call_report_*`).

use std::fmt;
use std::sync::{Arc, OnceLock};
use std::time::Duration;

use crate::abi::core::ready;
use crate::abi::generated::{call_report_new, CallReport as AbiCallReport};

/// How one attempt ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum AttemptOutcome {
    /// The node answered and the call succeeded (or the stream opened).
    Ok,
    /// The node answered with an error: the call returned it, or (an idempotent method answered
    /// `UNAVAILABLE`, `RESOURCE_EXHAUSTED` or `ABORTED`) tried again.
    Failed,
    /// Dialing or admission failed; nothing was sent.
    DialFailed,
    /// The node refused before dispatching (or the request was never written): the call moved
    /// on.
    Refused,
    /// The node is draining: the call moved on.
    Draining,
    /// The request may have been delivered (connection lost, deadline): an idempotent call moved
    /// on, any other returned the error.
    Ambiguous,
}

impl AttemptOutcome {
    /// The node received the call and answered it.
    pub fn answered(self) -> bool {
        matches!(self, Self::Ok | Self::Failed)
    }

    fn as_str(self) -> &'static str {
        match self {
            Self::Ok => "ok",
            Self::Failed => "failed",
            Self::DialFailed => "dial_failed",
            Self::Refused => "refused",
            Self::Draining => "draining",
            Self::Ambiguous => "ambiguous",
        }
    }

    fn parse(text: &str) -> Option<Self> {
        Some(match text {
            "ok" => Self::Ok,
            "failed" => Self::Failed,
            "dial_failed" => Self::DialFailed,
            "refused" => Self::Refused,
            "draining" => Self::Draining,
            "ambiguous" => Self::Ambiguous,
            _ => return None,
        })
    }
}

impl fmt::Display for AttemptOutcome {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// One attempt of a call: the node (lowercase hex id), how it ended and how long it took, dial
/// included.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Attempt {
    pub node: String,
    pub outcome: AttemptOutcome,
    pub elapsed: Duration,
}

/// What a call through a [`Channel`](super::Channel) did, over one connection or through peer
/// selection. Pass one with [`CallOptions::report`](crate::rpc::CallOptions::report) and read it
/// after the call returns. Cheap to clone; clones share the record. Each call clears it first, so
/// a report reused across calls holds the latest. A call made on an
/// [`RpcConnection`](crate::rpc::RpcConnection) directly (not through a channel) does not touch
/// it.
///
/// The record is the library's (`aster_call_report_new`, created when the report is first
/// passed to a call); a report that no call has filled is empty.
#[derive(Clone, Default)]
pub struct CallReport {
    handle: Arc<OnceLock<Option<Arc<AbiCallReport>>>>,
}

impl CallReport {
    pub fn new() -> Self {
        Self::default()
    }

    /// The library's record, made on first use; `None` when the library cannot make one (the
    /// calls then run unreported).
    pub(crate) fn library(&self) -> Option<Arc<AbiCallReport>> {
        self.handle
            .get_or_init(|| {
                ready().ok()?;
                call_report_new().ok().map(Arc::new)
            })
            .clone()
    }

    fn read(&self) -> (Option<String>, Vec<Attempt>) {
        let Some(report) = self.handle.get().and_then(Option::as_ref) else {
            return (None, Vec::new());
        };
        let Ok(bytes) = report.json() else {
            return (None, Vec::new());
        };
        let Ok(json) = serde_json::from_slice::<serde_json::Value>(&bytes) else {
            return (None, Vec::new());
        };
        let served_by = json
            .get("served_by")
            .and_then(|v| v.as_str())
            .map(str::to_string);
        let attempts = json
            .get("attempts")
            .and_then(|v| v.as_array())
            .map(|items| {
                items
                    .iter()
                    .filter_map(|a| {
                        Some(Attempt {
                            node: a.get("node")?.as_str()?.to_string(),
                            outcome: AttemptOutcome::parse(a.get("outcome")?.as_str()?)?,
                            elapsed: Duration::from_millis(a.get("elapsed_ms")?.as_u64()?),
                        })
                    })
                    .collect()
            })
            .unwrap_or_default();
        (served_by, attempts)
    }

    /// Every attempt, in order.
    pub fn attempts(&self) -> Vec<Attempt> {
        self.read().1
    }

    /// The node that answered the call, if one did.
    pub fn served_by(&self) -> Option<String> {
        self.read().0
    }
}

impl fmt::Debug for CallReport {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_list().entries(self.attempts().iter()).finish()
    }
}

impl fmt::Display for CallReport {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        for (i, a) in self.attempts().iter().enumerate() {
            if i > 0 {
                f.write_str(", ")?;
            }
            let short = &a.node[..a.node.len().min(10)];
            write!(f, "{short}… {} {}ms", a.outcome, a.elapsed.as_millis())?;
        }
        Ok(())
    }
}
