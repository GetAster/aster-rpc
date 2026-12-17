//! Peer selection: [`Selection`], and what it reports ([`SelectionReport`]).
//!
//! The selection itself (candidates, pooled connections, breakers, latency, the registry doc)
//! lives in the library behind a selected channel (`aster_channel_select`,
//! `aster_channel_from_server`). This type holds that channel and reads it back:
//! `aster_channel_selection_report` returns the [`SelectionReport`] information as Fory
//! bytes, which this type decodes. `Channel` stays an opaque handle.
//!
//! # Notes
//!
//! * `target` and `connected` can fail (a runtime that closed), so they return `Result`.
//! * Coordination reads (`use_coordination_reads`) are not offered.
//! * A selection keeps its node alive: dropping every other handle of the node does not stop
//!   it while a `Selection` or a `Channel` made from one exists.

use std::fmt;
use std::sync::Arc;

use super::wire::{SelectionReportWire, PART_CANDIDATES, PART_CONNECTED, PART_TARGET};
use crate::abi::generated::Channel as AbiChannel;
use crate::bridge::pool::Spec;
use crate::bridge::rt::Rt;
use crate::connect_config::ResolvedTarget;
use crate::error::{Context, Result};
use crate::node::Node;
use crate::rpc::interceptor::Pipeline;
use crate::select::Selector;

/// One candidate of a selection and why it is or is not eligible.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CandidateReport {
    /// The node id (hex).
    pub id: String,
    /// Why it is not eligible; `None` when it is.
    pub rejection: Option<String>,
}

/// What selection would do for a service, without calling anything
/// ([`Selection::explain`]). Holds node ids and their fields: keep it local, never send it to a
/// caller.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SelectionReport {
    pub service: String,
    pub selector: String,
    /// The candidates' registry has not loaded yet.
    pub pending: bool,
    pub candidates: Vec<CandidateReport>,
}

impl SelectionReport {
    /// How many candidates are eligible.
    pub fn eligible(&self) -> usize {
        self.candidates
            .iter()
            .filter(|c| c.rejection.is_none())
            .count()
    }
}

impl fmt::Display for SelectionReport {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        writeln!(
            f,
            "{} matching \"{}\": {} found, {} eligible{}",
            self.service,
            self.selector,
            self.candidates.len(),
            self.eligible(),
            if self.pending {
                " (candidates pending)"
            } else {
                ""
            }
        )?;
        for c in &self.candidates {
            let short = &c.id[..c.id.len().min(8)];
            match &c.rejection {
                None => writeln!(f, "  {short}…  eligible")?,
                Some(why) => writeln!(f, "  {short}…  {why}")?,
            }
        }
        Ok(())
    }
}

/// Peer selection: which node serves each call, chosen from `[connect]` candidates. Cheap to
/// clone; clones share the candidates, connections, breakers and latency.
#[derive(Clone)]
pub struct Selection {
    inner: Arc<SelectionInner>,
}

struct SelectionInner {
    /// Keeps the node, and the runtime it runs on, alive as long as the selection is used.
    node: Node,
    channel: Arc<AbiChannel>,
    pipeline: Pipeline,
}

impl Selection {
    pub(crate) fn from_channel(node: &Node, channel: AbiChannel) -> Self {
        Selection {
            inner: Arc::new(SelectionInner {
                node: node.clone(),
                channel: Arc::new(channel),
                pipeline: Pipeline::default(),
            }),
        }
    }

    /// Start selection on `node` from `config`'s `[connect]` and `endpoint_addr`. The library
    /// joins the registry doc when one is configured, so this waits; an invalid configuration
    /// is `InvalidArgument` with the reason.
    pub(crate) async fn start(node: &Node, config: &crate::config::AsterConfig) -> Result<Self> {
        let abi = config.to_abi(&[])?;
        let owner = node.clone();
        let channel = node
            .inner
            .rt
            .blocking(Spec::call(0), Context::Start, move || {
                owner.inner.node.channel_select(abi.config())
            })
            .await?;
        Ok(Self::from_channel(node, channel))
    }

    pub(crate) fn pipeline(&self) -> &Pipeline {
        &self.inner.pipeline
    }

    pub(crate) fn runtime(&self) -> Arc<Rt> {
        self.inner.node.inner.rt.clone()
    }

    pub(crate) fn library_channel(&self) -> Arc<AbiChannel> {
        self.inner.channel.clone()
    }

    /// The report with only the parts that never block.
    fn local(&self, service: &str, parts: u32) -> Result<SelectionReportWire> {
        let bytes = self
            .inner
            .channel
            .selection_report(service.as_bytes(), b"", parts)
            .map_err(|e| crate::error::translate(e, Context::Other))?;
        SelectionReportWire::decode(&bytes)
    }

    /// The effective settings for `service` under the `[connect]` in force.
    pub fn target(&self, service: &str) -> Result<Arc<ResolvedTarget>> {
        Ok(Arc::new(self.local(service, PART_TARGET)?.target.lower()?))
    }

    /// The node ids this selection holds an open connection to, sorted.
    pub fn connected(&self) -> Result<Vec<String>> {
        Ok(self.local("", PART_CONNECTED)?.connected)
    }

    /// What selection would do for `service`: every candidate and why it is or is not
    /// eligible. Dials candidates whose records the selector needs, but calls nothing. `narrow`
    /// is ANDed with the target's selector. Waits on a pool slot: it dials.
    pub async fn explain(
        &self,
        service: &str,
        narrow: Option<&Selector>,
    ) -> Result<SelectionReport> {
        let channel = self.inner.channel.clone();
        let service = service.as_bytes().to_vec();
        let narrow = narrow
            .map(Selector::to_string)
            .unwrap_or_default()
            .into_bytes();
        let bytes = self
            .inner
            .node
            .inner
            .rt
            .blocking(Spec::call(0), Context::Other, move || {
                channel.selection_report(&service, &narrow, PART_CANDIDATES)
            })
            .await?;
        Ok(SelectionReportWire::decode(&bytes)?.to_report())
    }
}

/// The default call deadline `[connect]` gives `service` on a selected library channel; `None`
/// for none. Read from the library's resolved
/// target, so the SDK never copies the library's target matching.
pub(crate) fn channel_default_deadline(
    channel: &AbiChannel,
    service: &str,
) -> Result<Option<std::time::Duration>> {
    let bytes = channel
        .selection_report(service.as_bytes(), b"", PART_TARGET)
        .map_err(|e| crate::error::translate(e, Context::Other))?;
    let target = SelectionReportWire::decode(&bytes)?.target.lower()?;
    Ok(target.policy.deadline.filter(|d| !d.is_zero()))
}
