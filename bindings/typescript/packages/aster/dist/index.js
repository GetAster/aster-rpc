/**
 * @aster-rpc/aster -- Aster RPC framework for TypeScript.
 *
 * P2P services with type safety, streaming, and trust.
 * Built on Iroh (QUIC, blobs, docs, gossip).
 *
 * Works with Node.js 20+, Bun 1.0+, and Deno (via Node compat).
 * All examples use TypeScript; plain JavaScript works by omitting type annotations.
 *
 * @packageDocumentation
 */
// Status codes and errors
export { StatusCode, statusName, RpcError, CancelledError, UnknownRpcError, InvalidArgumentError, DeadlineExceededError, NotFoundError, AlreadyExistsError, PermissionDeniedError, ResourceExhaustedError, FailedPreconditionError, AbortedError, OutOfRangeError, UnimplementedError, InternalError, UnavailableError, DataLossError, UnauthenticatedError, ContractViolationError, DRAINING_DETAIL_KEY, DRAIN_CLOSE_CODE, LEASE_RESOURCE_METADATA, LEASE_EPOCH_METADATA, NOT_HOLDER_DETAIL_KEY, LEASE_EPOCH_DETAIL_KEY, notHolder, } from './status.js';
// Types and enums
export { SerializationMode, RpcPattern, RpcScope, RPC_ALPN, DEFAULT_BACKOFF, } from './types.js';
// Security limits
export { MAX_FRAME_SIZE, MAX_DECOMPRESSED_SIZE, DEFAULT_FRAME_READ_TIMEOUT_S, MAX_METADATA_ENTRIES, MAX_METADATA_TOTAL_BYTES, MAX_STATUS_MESSAGE_LEN, HEX_FIELD_LENGTHS, LimitExceeded, validateHexField, validateMetadata, validateStatusMessage, } from './limits.js';
// Framing
export { COMPRESSED, TRAILER, HEADER, ROW_SCHEMA, CALL, CANCEL, END_STREAM, FramingError, encodeFrame, encodePayloadFrame, decodeFrame, payloadOf, } from './framing.js';
// Protocol envelope (AEv1, Aster-SPEC §6.9; encoded by Rust core)
export { StreamHeader, CallHeader, RpcStatus, encodeStreamHeader, decodeStreamHeader, encodeCallHeader, decodeCallHeader, encodeRpcStatus, decodeRpcStatus, } from './protocol.js';
// Service metadata and registry
export { SERVICE_INFO_KEY, METHOD_INFO_KEY, getServiceInfo, ServiceRegistry, getMethod, hasMethod, getDefaultRegistry, setDefaultRegistry, } from './service.js';
// Metadata
export { Metadata } from './metadata.js';
// Decorators
export { Service, Rpc, ServerStream, ClientStream, BidiStream, WireType, ContractDefault, getContractDefaults, WireName, WIRE_TYPE_KEY, WIRE_TYPE_FIELDS_KEY, CONTRACT_DEFAULTS_KEY, } from './decorators.js';
// Branded numeric types for explicit wire selection (spec §11.3.2.3)
export { i8, i16, i32, i64, u8, u16, u32, u64, f32, f64, BRAND_TO_WIRE, } from './brand.js';
// Canonical uuid / ulid / date / decimal types (260401_Aster-ContractIdentity.md
// "Time, UUID, and Decimal")
export { uuid, uuidToBytes, uuidFromBytes, ulid, ulidToBytes, ulidFromBytes, generateUlid, ulidTimestamp, date, dateToDays, dateFromDays, Decimal, DecimalSpec, MAX_DECIMAL_PRECISION, ScalarError, } from './scalars.js';
// Generated-file glue (for files emitted by `aster-gen`)
export { registerGenerated, getWireShape, getGeneratedMethodFields, } from './generated.js';
// Codec
export { ForyCodec, DEFAULT_COMPRESSION_THRESHOLD, walkTypeGraph, wireType, } from './codec.js';
// XLANG Fory helpers (the one Fory configuration: xlang, compatible, ref off)
export { createXlangCodec, getXlangForyAndType, newXlangFory, FORY_VERSION, FORY_OPTIONS, } from './xlang.js';
// Canonical wire primitives + contract-default lowering (§11.3.2.3)
export { CANONICAL_PRIMITIVES, encodeContractDefault, foryTypeFor, } from './wire-types.js';
// Simple trust-config primitives (Rust core + Fory XLANG)
export { HPKE_ENVELOPE_ALG, NamespaceCapability, HpkeEnvelope, namespaceSecretId, hpkeGenerateKeypair, hpkePublicKeyFromPrivate, hpkeSeal, hpkeOpen, setNativeTrustConfigPrimitives, } from './trust/config-primitives.js';
export { LocalTransport, MemRecvStream } from './transport/local.js';
// Client
export { createClient, createLocalClient, timeSleep, timeouts, ServiceClient, } from './client.js';
// Interceptors
export { CallContext, buildCallContext, applyRequestInterceptors, applyResponseInterceptors, applyErrorInterceptors, normalizeError, } from './interceptors/base.js';
// Gateway identity
export { ON_BEHALF_OF_METADATA, GATEWAY_ROLE, CONFIG_ADMIN_ROLE, IDENTITY_PUBLISHER_ROLE, ISSUABLE_ROLES_ATTRIBUTE, AMR_WEBAUTHN, AMR_PASSWORD, AMR_API_KEY, bearerToken, NodeConfigClient, } from './identity.js';
export { RateLimitInterceptor } from './interceptors/rate-limit.js';
export { AuthInterceptor } from './interceptors/auth.js';
export { CompressionInterceptor } from './interceptors/compression.js';
export { AuditLogInterceptor } from './interceptors/audit.js';
export { CapabilityInterceptor } from './interceptors/capability.js';
// Contract identity (delegated to Rust core via NAPI)
export { canonicalXlangBytes, computeContractId, contractIdFromContract, contractIdFromJson, contractIdFromService, buildTypeGraph, fromServiceInfo, setNativeContract, decodeTypeDefBytes, TypeKind as ContractTypeKind, ContainerKind, TypeDefKind, MethodPattern, CapabilityKind, ScopeKind, } from './contract/identity.js';
// Contract manifest and publication
export { FatalContractMismatch, verifyManifestOrFatal, manifestToJson, manifestFromJson, extractMethodDescriptors, saveManifest, } from './contract/manifest.js';
export { buildCollection, publishContract, uploadCollection, fetchFromCollection, fetchContract, } from './contract/publication.js';
// Dynamic type factory
export { DynamicTypeFactory, createDynamicType, } from './dynamic.js';
// Transport implementations
export { IrohTransport } from './transport/iroh.js';
export { CallReport } from './transport/report.js';
// Node + configuration (Rust `aster::Node` / `aster::AsterConfig`)
export { Node, NodeId } from './node.js';
// Identity-derived HPKE keys, sealed grants, leases, topology (plan T7)
export { hpkeX25519SecretFromIdentity, hpkeX25519PublicFromIdentity, hpkeX25519PublicFromNodeId, } from './crypto.js';
export { GRANT_AAD_DOMAIN, GRANT_RECORD_VERSION, GrantRecord, PolicyDoc, grantAad, sealGrant, openGrant, sealGrantToKey, openGrantWithKey, sealNamespaceGrant, openNamespaceGrant, checkGrantRole, grantKey, reconcileGrant, reconcileNamespaceGrant, } from './grants.js';
export { Lease, MemorySerializer, GrantorSerializer, FenceRejectedError, leaseTransition, checkFence, ForeignLeaseSerializer, ForeignFencedResource, FencedOutcomeUnknownError, } from './lease.js';
// Coordination client (Rust `aster::coordination::client`, wrapped — plan T8)
export { CoordinationClient, CoordinationReadClient, CoordinationLease, ResolvedMutation, CoordinationError, CoordinationAwaitingAckError, CoordinationUnresolvedError, CoordinationJournalFatalError, CoordinationJournalLockedError, CoordinationRpcError, CoordinationUnavailableError, CoordinationClosedError, CoordinationRejectedError, COORDINATION_OUTCOMES, COORDINATION_REASONS, CoordinationRights, MAX_AUDIT_PAGE, fenceOf, placementPlan, newOperationId, PlacementManager, } from './coordination.js';
export { Topology, AdmittedFilter, } from './topology.js';
// Upcalls: Rust extension points implemented in JavaScript (plan R6)
export { Upcalls, UpcallCancelledError, UPCALL_KINDS, UPCALL_STATUS, upcallCodecDecode, upcallCodecEncode, } from './upcalls.js';
// Expose (Rust `aster::expose`): socket targets, JavaScript HTTP handlers and
// edge route policies, with JavaScript authorization
export { EdgeRouter, Expose, HttpBodyError, HttpBodyStream, HttpRelayBody, HttpRequest, HttpStreamPending, HttpStreamResponse, HttpUpload, RouteRegistration, relayHttp, relayHttpStream, relayHttpStreaming, requestRoute, } from './expose.js';
// Data plane (Rust `aster::{Blobs, Docs, Gossip}` and connection paths)
export { authorityFingerprint, defaultAuthorId, } from './data-plane.js';
export { PeerEvents } from './peer-events.js';
export { AsterConfig, resolveRootPubkey, loadIdentity, getProducerTokens, printConfig, mergeConfig, isEnrollmentEnabled, } from './config.js';
export { SecretKey } from './secret-key.js';
export { Selector } from './selector.js';
// Logging
export { AsterLogger, createLogger, withRequestContext, getRequestContext, emitLog, } from './logging.js';
// Observability (design 261005_OBSERVABILITY_HEALTH_DESIGN.md O7): pipeline, Rust log
// records, custom metrics, tracing and the Rust health listener.
export { initObservability, ensureObservability, shutdownObservability, flushObservability, setLogSink, setLogDelivery, setLogFilter, pollLogs, logStats, prometheusText, consoleSink, pinoSink, winstonSink, LOG_LEVELS, LogFlag, } from './observability.js';
export { metrics, Counter, UpDownCounter, Histogram, Gauge, AttributeSet, } from './metrics.js';
export { tracing, Span, span, parseTraceparent, formatTraceparent, currentTraceContext, currentTraceId, currentSpanId, currentBaggage, currentTraceparent, withTraceContext, traceMetadata, tracingMixin, winstonTracingFormat, } from './tracing.js';
export { HeldResources } from './held.js';
// High-level API
export { AsterServer, AsterClientWrapper, ProxyClient, REGISTRY_NAMESPACE_ATTRIBUTE, } from './runtime.js';
// @aster endpoint registration
export { loadProducerTokens, resolveAsterAddress, startRegistrationLoop, } from './registration.js';
// Capability helpers
export { anyOf, allOf } from './capabilities.js';
// Trust & Security
export { generateKeypair, generateRootKeypair, loadPrivateKey, loadPublicKey, verifySignature, sign, verify, ATTR_ROLE, ATTR_NAME, hexToBytes, bytesToHex, } from './trust/credentials.js';
export { DELEGATED_ADMISSION_ALPN, gateAdmitter, } from './trust/hooks.js';
// Gate 0 (Rust `GatePolicy` / `PeerAdmissionStore`)
export { GatePolicy, PeerAdmissionStore, } from './gate.js';
// RCAN validation
export { evaluateCapability, extractCallerRoles, validateRcan, encodeRcan, decodeRcan, } from './trust/rcan.js';
// RPC server on `aster::rpc::Server` (dynamic dispatch, design §4.3)
export { RpcServer } from './dispatch.js';
export { DispatchLoop, DispatchEventKind, DispatchFlags, CancelReason as DispatchCancelReason, SubmitResult, DEFAULT_DISPATCH_DELIVERY, DISPATCH_DELIVERIES, } from './dispatch-server.js';
export { lowerService, lowerServiceJson, dynamicContractId, normalizeRequirement, } from './lowering.js';
// Registry
export { RegistryClient, } from './registry/client.js';
export { RegistryPublisher, } from './registry/publisher.js';
export { RegistryACL, } from './registry/acl.js';
export { RegistryGossip, } from './registry/gossip.js';
export { keySegment, decodeKeySegment, contractKey, manifestKey, versionKey, versionPrefix, parseVersionKey, channelKey, tagKey, leaseKey, leasePrefix, aclKey, configKey, REGISTRY_PREFIXES, } from './registry/keys.js';
export { HealthStatus, GossipEventType, validate as validateHealthStatus, isLeaseFresh, isLeaseRoutable, } from './registry/models.js';
// Delegated admission (aster.admission ALPN)
export { verifyAttestation, verifyToken, verifyProofOfPossession, buildChallengeBytes, handleDelegatedAdmissionConnection, } from './trust/delegated.js';
// Explicit durable audit submission (shared Rust outbox).
export { AuditOutbox, AuditOutboxError, AUDIT_ACKNOWLEDGEMENT_PAGE_MAX, } from './audit-outbox.js';
export { HttpListener, HttpListenerStartError } from './http-listener.js';
export { generateSelfSignedCertificate, generateWebTransportCertificate, verifyCertificateBinding } from './tls.js';
export { BlobCustody, BlobCustodyError } from './blobs.js';
export { CoordinationProvisioning, ProvisioningError, } from './coordination-provisioning.js';
export { WebTransportListener, WebTransportSession, WebTransportStream } from "./webtransport.js";
// Field names (_internal/docs/aster-rpc/specs/261016_Aster-FieldNaming.md).
export { referenceSnakeCase, notPlain, plainSuggestion, checkFieldNames } from './field-names.js';
export { ContentPending } from './content-pending.js';
//# sourceMappingURL=index.js.map