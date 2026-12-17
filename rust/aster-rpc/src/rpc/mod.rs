//! Aster RPC: services, calls, clients and the codec, over the library's dispatch and channel.
//!
//! This build has unary calls end to end.

pub mod aster_client;
pub mod attributes;
pub mod client;
pub mod client_stream;
pub mod codec;
pub mod contract;
pub mod empty;
pub mod identity;
pub mod interceptor;
pub mod peers;
pub mod raw;
pub mod runtime;
pub mod scalars;
pub mod server;
pub mod status;
pub mod streaming;
pub mod surface;
pub mod trace;

pub use aster_client::{AsterClient, AsterClientBuilder};
pub use attributes::{AttributeStore, RoleChangeError, ROLE_ATTRIBUTE};
pub use client::{CallOptions, RpcConnection, RpcSession};
pub use client_stream::{BidiSink, RequestSink, ResponseFuture, ResponseStream};
pub use codec::{new_payload_fory, SerializationMode, StreamHeader};
pub use contract::{
    contract_id, encode_scalar_default, make_field, make_union_variant, message_shape,
    message_type_def, require_all_of, require_any_of, require_role, resolve_type_def, shape_field,
    shape_variant, union_shape, union_type_def, AsterType, BigInt, CapabilityKind,
    CapabilityRequirement, ContractArtifacts, Date, Decimal, Leaf, MethodDef, MethodPattern,
    PayloadRegistry, ScalarDefault, ScopeKind, ServiceContract, ShapeField, ShapeFn, ShapeVariant,
    Timestamp, TypeDef, TypeDefSet, TypeShape, UnionVariantDef, WireField,
};
pub use empty::Empty;
pub use identity::ForwardedIdentity;
pub use interceptor::{ClientCallContext, Interceptor, Pipeline};
pub use peers::{
    DisconnectReason, PeerEvent, PeerEventReceiver, PeerIdentity, PeerSnapshot, PEER_EVENT_CAPACITY,
};
pub use raw::{RawDescriptor, RawMethod};
pub use runtime::{
    AsterServer, AsterServerBuilder, DrainReport, PollerHold, StopProbe, TeardownHold,
};
pub use scalars::{rescale_decimal, FixedDecimal, ScalarError, Ulid, Uuid, MAX_DECIMAL_PRECISION};
pub use server::{Call, CallContext, PeerProvenance, ServiceDispatch};
pub use status::{status_from_error, RpcStatus, StatusCode};
pub use streaming::{BidiCall, MessageStream, RequestStream, ResponseSink};
pub use surface::{RpcSurface, RpcSurfaceBuilder, SurfaceActivation, SurfaceState};
pub use trace::{current_trace_context, with_trace_context, TraceContext};

/// The Apache Fory runtime, re-exported for `#[aster::service]`-generated code (payload
/// ser/de). Build one with [`new_payload_fory`].
pub use fory_core::Fory;

/// `#[async_trait]`, re-exported so service traits and impls don't need a direct `async-trait`
/// dependency. Annotate your service `impl` with `#[aster::rpc::async_trait]`.
pub use async_trait::async_trait;

/// `#[aster::service(name = "...", version = N)]`: turn a trait of `async fn` methods into a
/// `...Server<T>` dispatcher, a `...Client` stub, and a cross-binding `ServiceContract`.
pub use aster_macros::service;

/// `#[derive(AsterType)]`: generates the contract `TypeDef` for an RPC payload struct.
pub use aster_macros::AsterType;

/// The Aster RPC ALPN (`aster/1`).
pub use crate::node::RPC_ALPN;
