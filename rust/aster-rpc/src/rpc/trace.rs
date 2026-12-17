//! Trace-context continuation ([`current_trace_context`], [`with_trace_context`]), over what
//! the library reports for a call.
//!
//! The library strips the reserved trace keys (`traceparent`, `tracestate`, `baggage`) from a
//! call's metadata. A call that carried any of them is flagged
//! (`ASTER_DISPATCH_FLAG_HAS_INBOUND_TRACE`) and `aster_dispatch_inbound_trace` returns them
//! (the caller's valid `traceparent`); one whose server span is exported also has
//! `aster_dispatch_trace_context`. The dispatcher puts what it read in a task-local for the
//! handler's future; a client call made under it carries it on, unless the call's own metadata has
//! a `traceparent`.
//!
//! **Behaviour.** A valid `traceparent` reaches the handler as [`current_trace_context`] and
//! rides on its outbound calls. `tracestate` and `baggage` are received from the library and
//! forwarded with it. Baggage is passed on **raw**, only alongside a valid `traceparent` (a call
//! with baggage and no context forwards nothing), within the library's limits (a header over
//! 8192 bytes or 64 members is dropped by the library), and nothing reads it in application
//! code. This crate has no OpenTelemetry pipeline and no attribute extractor.
//!
//! [`TraceContext`] is this crate's own type, field for field the library's span context. There
//! is no `tracing`-span context: a binary without an OpenTelemetry pipeline cannot read the
//! current span's context.

use std::future::Future;
use std::sync::Arc;

use aster_sys as sys;

use crate::abi::core::{infallible, unusable};
use crate::abi::generated::trace_context_parse;
use crate::abi::manual::trace_context_format;

/// A span context: trace id, span id, trace flags and whether it came from another process.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub struct TraceContext {
    pub trace_id: [u8; 16],
    pub span_id: [u8; 8],
    /// W3C trace flags; bit 0 = sampled.
    pub trace_flags: u8,
    pub is_remote: bool,
}

impl TraceContext {
    /// The W3C sampled flag.
    pub const SAMPLED: u8 = 1;

    /// Both ids are non-zero (W3C: an all-zero id is invalid).
    pub fn is_valid(&self) -> bool {
        self.trace_id != [0; 16] && self.span_id != [0; 8]
    }

    /// The sampled flag is set.
    pub fn is_sampled(&self) -> bool {
        self.trace_flags & Self::SAMPLED != 0
    }

    /// The version-`00` `traceparent` text (the library formats it).
    ///
    /// # Panics
    ///
    /// If the Aster library cannot be used: it was not found, or its ABI or struct layouts
    /// differ from the ones this crate was built for. The message says which.
    pub fn traceparent(&self) -> String {
        match trace_context_format(&self.to_abi()) {
            Ok(text) => String::from_utf8_lossy(&text).into_owned(),
            Err(e) if unusable(&e) => infallible(Err(e), "aster_trace_context_format"),
            Err(_) => String::new(),
        }
    }

    /// Parse a W3C `traceparent` (the library parses it; the result is marked remote). `None`
    /// for a malformed one: wrong length or version, uppercase hex, an all-zero id.
    ///
    /// # Panics
    ///
    /// If the Aster library cannot be used: it was not found, or its ABI or struct layouts
    /// differ from the ones this crate was built for. The message says which.
    pub fn parse_traceparent(s: &[u8]) -> Option<Self> {
        match trace_context_parse(s) {
            Ok(c) => Some(Self::from_abi(&c)).filter(Self::is_valid),
            Err(e) if unusable(&e) => infallible(Err(e), "aster_trace_context_parse"),
            Err(_) => None,
        }
    }

    fn to_abi(self) -> sys::aster_span_context_t {
        sys::aster_span_context_t {
            trace_id: self.trace_id,
            span_id: self.span_id,
            trace_flags: self.trace_flags,
            is_remote: u8::from(self.is_remote),
            ..Default::default()
        }
    }

    fn from_abi(c: &sys::aster_span_context_t) -> Self {
        TraceContext {
            trace_id: c.trace_id,
            span_id: c.span_id,
            trace_flags: c.trace_flags,
            is_remote: c.is_remote != 0,
        }
    }

    pub(crate) fn from_server_span(c: &sys::aster_span_context_t) -> Option<Self> {
        Some(Self::from_abi(c)).filter(Self::is_valid)
    }
}

/// What a running handler carries for its outbound calls.
#[derive(Clone, Default)]
pub(crate) struct Pass {
    pub(crate) ctx: Option<TraceContext>,
    pub(crate) tracestate: Option<Arc<str>>,
    pub(crate) baggage: Option<Arc<str>>,
}

tokio::task_local! {
    static PASS: Pass;
}

/// The pass-through context of a call from what the ABI reports: the inbound list
/// (`aster_dispatch_inbound_trace`) and, when the call's server span is exported, that span's
/// context (the handler's calls are children of it, as in native).
pub(crate) fn pass_of(inbound: &[(String, String)], span: Option<TraceContext>) -> Option<Pass> {
    let get = |key: &str| {
        inbound
            .iter()
            .find(|(k, _)| k == key)
            .map(|(_, v)| Arc::<str>::from(v.as_str()))
    };
    let ctx = span.or_else(|| {
        inbound
            .iter()
            .find(|(k, _)| k == "traceparent")
            .and_then(|(_, v)| TraceContext::parse_traceparent(v.as_bytes()))
    });
    let pass = Pass {
        ctx,
        tracestate: get("tracestate"),
        baggage: get("baggage"),
    };
    (pass.ctx.is_some() || pass.tracestate.is_some() || pass.baggage.is_some()).then_some(pass)
}

/// Run `f` with `pass` as the handler's pass-through context (when it has a trace context).
pub(crate) async fn scoped<F: Future>(pass: Option<Pass>, f: F) -> F::Output {
    match pass {
        Some(p) if p.ctx.is_some() => PASS.scope(p, f).await,
        _ => f.await,
    }
}

fn current_pass() -> Option<Pass> {
    PASS.try_with(Clone::clone).ok()
}

/// The trace context of the code running here: the pass-through context of the call a handler
/// is serving (the caller's inbound `traceparent`), `None` outside one.
pub fn current_trace_context() -> Option<TraceContext> {
    current_pass().and_then(|p| p.ctx)
}

/// Run `f` with `ctx` as its trace context: the client calls it makes carry `ctx` unless the
/// call's metadata has its own `traceparent`.
pub async fn with_trace_context<F: Future>(ctx: TraceContext, f: F) -> F::Output {
    PASS.scope(
        Pass {
            ctx: Some(ctx),
            tracestate: None,
            baggage: None,
        },
        f,
    )
    .await
}

/// The running handler's inbound W3C `baggage` header, raw. Crate-private and for the ABI
/// receipt test only (`abi_receipt` below): native has no such accessor and exposes baggage only
/// to an attribute extractor on an installed OpenTelemetry pipeline, and a public application
/// baggage API is to be designed for both facades together (brief decision 16).
#[cfg(all(test, aster_sdk_linked))]
pub(crate) fn current_baggage() -> Option<String> {
    current_pass()
        .and_then(|p| p.baggage)
        .map(|b| b.to_string())
}

/// The entries a client call made here adds to its metadata: the `traceparent` of the running
/// handler's context (and its `tracestate` and `baggage`), unless `existing` has a
/// `traceparent` of its own.
pub(crate) fn outbound<'a>(
    mut has_key: impl FnMut(&str) -> bool + 'a,
) -> Vec<(&'static str, String)> {
    let Some(pass) = current_pass() else {
        return Vec::new();
    };
    let Some(ctx) = pass.ctx else {
        return Vec::new();
    };
    if has_key("traceparent") {
        return Vec::new();
    }
    let mut out = vec![("traceparent", ctx.traceparent())];
    if let Some(t) = pass.tracestate {
        out.push(("tracestate", t.to_string()));
    }
    if let Some(b) = pass.baggage {
        out.push(("baggage", b.to_string()));
    }
    out
}

#[cfg(all(test, aster_sdk_linked))]
mod tests {
    use super::*;

    const TP: &str = "00-0af7651916cd43dd8448eb211c80319c-b7ad6b7169203331-01";

    #[test]
    fn a_context_round_trips_through_the_librarys_text_form() {
        let ctx = TraceContext::parse_traceparent(TP.as_bytes()).expect("valid");
        assert!(ctx.is_remote && ctx.is_sampled() && ctx.is_valid());
        assert_eq!(ctx.traceparent(), TP);
        for bad in [
            "",
            "00-not-a-traceparent",
            // uppercase hex, an all-zero trace id, version ff
            "00-0AF7651916CD43DD8448EB211C80319C-b7ad6b7169203331-01",
            "00-00000000000000000000000000000000-b7ad6b7169203331-01",
            "ff-0af7651916cd43dd8448eb211c80319c-b7ad6b7169203331-01",
        ] {
            assert_eq!(
                TraceContext::parse_traceparent(bad.as_bytes()),
                None,
                "{bad}"
            );
        }
    }

    #[test]
    fn the_pass_prefers_the_exported_span_and_keeps_baggage() {
        let list = |pairs: &[(&str, &str)]| -> Vec<(String, String)> {
            pairs
                .iter()
                .map(|(k, v)| ((*k).into(), (*v).into()))
                .collect()
        };
        let sent = list(&[
            ("traceparent", TP),
            ("baggage", "a=1"),
            ("tracestate", "v=x"),
        ]);
        let p = pass_of(&sent, None).expect("a pass");
        assert_eq!(p.ctx.map(|c| c.traceparent()).as_deref(), Some(TP));
        assert_eq!(p.baggage.as_deref(), Some("a=1"));
        assert_eq!(p.tracestate.as_deref(), Some("v=x"));
        let span = TraceContext {
            trace_id: [9; 16],
            span_id: [8; 8],
            trace_flags: 1,
            is_remote: false,
        };
        assert_eq!(pass_of(&sent, Some(span)).and_then(|p| p.ctx), Some(span));
        assert!(pass_of(&[], None).is_none());
        // A malformed traceparent is no context.
        assert!(pass_of(&list(&[("traceparent", "00-x")]), None).is_none());
    }

    #[tokio::test]
    async fn a_scope_carries_the_context_to_outbound_calls_unless_they_have_their_own() {
        assert!(current_trace_context().is_none());
        assert!(outbound(|_| false).is_empty());
        let ctx = TraceContext::parse_traceparent(TP.as_bytes()).unwrap();
        with_trace_context(ctx, async {
            assert_eq!(current_trace_context(), Some(ctx));
            assert_eq!(outbound(|_| false), vec![("traceparent", TP.to_owned())]);
            assert!(outbound(|k| k == "traceparent").is_empty());
        })
        .await;
        assert!(current_trace_context().is_none());
    }
}

/// The library delivers `traceparent`, `tracestate` and `baggage` to the SDK
/// (`aster_dispatch_inbound_trace`, no pipeline installed) and a handler's outbound call carries
/// them on. Native cannot observe baggage without a pipeline, so this is not a parity scenario;
/// the trace-context half is (`conformance/rust-parity/shared/tracing_test.rs`).
#[cfg(all(test, aster_sdk_linked))]
mod abi_receipt {
    use std::sync::Arc;
    use std::time::Duration;

    use fory_derive::ForyStruct;

    use super::{current_baggage, current_trace_context};
    use crate::rpc::{
        AsterServer, CallOptions, PayloadRegistry, SerializationMode, StreamHeader, WireField,
    };
    use crate::{AsterConfig, Node, RelayMode, Ticket};

    const HANG_GUARD: Duration = Duration::from_secs(60);
    const TP: &str = "00-0af7651916cd43dd8448eb211c80319c-b7ad6b7169203331-01";

    #[derive(ForyStruct, crate::AsterType, Debug, Default, Clone, PartialEq)]
    #[aster(wire = "it/Msg")]
    struct Msg {
        text: String,
        n: i64,
    }

    fn msg(text: &str, n: i64) -> Msg {
        Msg {
            text: text.into(),
            n,
        }
    }

    #[crate::service(name = "Baggage", version = 1)]
    trait Baggage {
        /// The caller's baggage (or "-") in `text`, the trace id's first byte in `n`.
        async fn here(&self, req: Msg) -> crate::Result<Msg>;
        /// `here` of this handler, `|`, and `here` of the next server's handler.
        async fn relay(&self, req: Msg) -> crate::Result<Msg>;
    }

    struct BaggageImpl(Option<BaggageClient>);

    fn seen() -> Msg {
        msg(
            &current_baggage().unwrap_or_else(|| "-".into()),
            current_trace_context().map_or(-1, |c| i64::from(c.trace_id[0])),
        )
    }

    #[crate::rpc::async_trait]
    impl Baggage for BaggageImpl {
        async fn here(&self, _req: Msg) -> crate::Result<Msg> {
            Ok(seen())
        }

        async fn relay(&self, req: Msg) -> crate::Result<Msg> {
            let own = seen();
            let down = self.0.as_ref().expect("a downstream").here(req).await?;
            Ok(msg(
                &format!("{}|{}", own.text, down.text),
                own.n * 1000 + down.n,
            ))
        }
    }

    fn loopback() -> AsterConfig {
        AsterConfig::builder()
            .relay(RelayMode::Disabled)
            .bind_addr("127.0.0.1:0")
            .build()
    }

    async fn serve(next: Option<BaggageClient>) -> AsterServer {
        AsterServer::builder()
            .config(loopback())
            .service(BaggageServer::new(BaggageImpl(next)))
            .start()
            .await
            .expect("server")
    }

    async fn dial(server: &AsterServer) -> (Node, crate::rpc::RpcConnection) {
        let node = Node::start(loopback()).await.expect("node");
        let ticket = Ticket::from_base58(&server.address().expect("address")).expect("ticket");
        let peer = node.add_ticket_addr(&ticket).expect("peer");
        let conn = node.rpc_connect(&peer).await.expect("connect");
        (node, conn)
    }

    async fn call(conn: &crate::rpc::RpcConnection, method: &str, options: CallOptions) -> Msg {
        let header = StreamHeader {
            service: "Baggage".into(),
            method: method.into(),
            version: 1,
            call_id: 0,
            deadline: 0,
            serialization_mode: SerializationMode::Xlang.as_i8(),
            metadata_keys: vec![],
            metadata_values: vec![],
            session_id: 0,
        };
        let mut registry = PayloadRegistry::new();
        <Msg as WireField>::register_payload(&mut registry);
        let fory = Arc::new(registry.into_fory());
        let request = fory.serialize(&msg("q", 0)).expect("encode");
        let reply = tokio::time::timeout(HANG_GUARD, conn.unary_with(&header, request, &options))
            .await
            .expect("the call within the hang guard")
            .expect("the call");
        fory.deserialize(&reply).expect("decode")
    }

    #[tokio::test]
    async fn a_handlers_outbound_call_carries_the_callers_baggage_and_trace_on() {
        let b = serve(None).await;
        let (a_out, to_b) = dial(&b).await;
        let a = serve(Some(BaggageClient::new(to_b))).await;
        let (caller, to_a) = dial(&a).await;

        let with = call(
            &to_a,
            "relay",
            CallOptions::new()
                .metadata("traceparent", TP)
                .metadata("baggage", "tenant=acme"),
        )
        .await;
        // Both handlers read the caller's baggage; both are in the caller's trace (first byte
        // 0x0a).
        assert_eq!(with, msg("tenant=acme|tenant=acme", 10 * 1000 + 10));

        // No inbound trace keys: none to read, none to carry.
        let without = call(&to_a, "relay", CallOptions::new()).await;
        assert_eq!(without, msg("-|-", -1001));

        drop(to_a);
        caller.shutdown().await;
        a.shutdown().await;
        a_out.shutdown().await;
        b.shutdown().await;
    }
}
