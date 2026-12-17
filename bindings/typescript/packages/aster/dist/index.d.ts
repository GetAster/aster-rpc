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
export { StatusCode, statusName, RpcError, CancelledError, UnknownRpcError, InvalidArgumentError, DeadlineExceededError, NotFoundError, AlreadyExistsError, PermissionDeniedError, ResourceExhaustedError, FailedPreconditionError, AbortedError, OutOfRangeError, UnimplementedError, InternalError, UnavailableError, DataLossError, UnauthenticatedError, ContractViolationError, DRAINING_DETAIL_KEY, DRAIN_CLOSE_CODE, LEASE_RESOURCE_METADATA, LEASE_EPOCH_METADATA, NOT_HOLDER_DETAIL_KEY, LEASE_EPOCH_DETAIL_KEY, notHolder, } from './status.js';
export { SerializationMode, RpcPattern, RpcScope, RPC_ALPN, DEFAULT_BACKOFF, type ExponentialBackoff, } from './types.js';
export { MAX_FRAME_SIZE, MAX_DECOMPRESSED_SIZE, DEFAULT_FRAME_READ_TIMEOUT_S, MAX_METADATA_ENTRIES, MAX_METADATA_TOTAL_BYTES, MAX_STATUS_MESSAGE_LEN, HEX_FIELD_LENGTHS, LimitExceeded, validateHexField, validateMetadata, validateStatusMessage, } from './limits.js';
export { COMPRESSED, TRAILER, HEADER, ROW_SCHEMA, CALL, CANCEL, END_STREAM, FramingError, encodeFrame, encodePayloadFrame, decodeFrame, payloadOf, type FrameResult, } from './framing.js';
export { StreamHeader, CallHeader, RpcStatus, encodeStreamHeader, decodeStreamHeader, encodeCallHeader, decodeCallHeader, encodeRpcStatus, decodeRpcStatus, } from './protocol.js';
export { SERVICE_INFO_KEY, METHOD_INFO_KEY, getServiceInfo, ServiceRegistry, getMethod, hasMethod, getDefaultRegistry, setDefaultRegistry, type ServiceInfo, type MethodInfo, type CapabilityRequirement, } from './service.js';
export { Metadata } from './metadata.js';
export { Service, Rpc, ServerStream, ClientStream, BidiStream, WireType, ContractDefault, getContractDefaults, WireName, WIRE_TYPE_KEY, WIRE_TYPE_FIELDS_KEY, CONTRACT_DEFAULTS_KEY, type ServiceOptions, type WireTypeOptions, } from './decorators.js';
export { i8, i16, i32, i64, u8, u16, u32, u64, f32, f64, BRAND_TO_WIRE, type AsterBrandTag, } from './brand.js';
export { uuid, uuidToBytes, uuidFromBytes, ulid, ulidToBytes, ulidFromBytes, generateUlid, ulidTimestamp, date, dateToDays, dateFromDays, Decimal, DecimalSpec, MAX_DECIMAL_PRECISION, ScalarError, type decimal, } from './scalars.js';
export { registerGenerated, getWireShape, getGeneratedMethodFields, type WirePrimitive, type WireFieldShape, type WireTypeShape, type GeneratedMethodDef, type GeneratedServiceDef, type RegisterGeneratedOptions, type GeneratedCodec, } from './generated.js';
export { ForyCodec, DEFAULT_COMPRESSION_THRESHOLD, walkTypeGraph, wireType, type Codec, } from './codec.js';
export { createXlangCodec, getXlangForyAndType, newXlangFory, FORY_VERSION, FORY_OPTIONS, } from './xlang.js';
export { CANONICAL_PRIMITIVES, encodeContractDefault, foryTypeFor, type CanonicalPrimitive, } from './wire-types.js';
export { HPKE_ENVELOPE_ALG, NamespaceCapability, HpkeEnvelope, namespaceSecretId, hpkeGenerateKeypair, hpkePublicKeyFromPrivate, hpkeSeal, hpkeOpen, setNativeTrustConfigPrimitives, type HpkeKeyPair, } from './trust/config-primitives.js';
export { type AsterTransport, type CallOptions, type BidiChannel, } from './transport/base.js';
export { LocalTransport, MemRecvStream } from './transport/local.js';
export { createClient, createLocalClient, timeSleep, timeouts, ServiceClient, type AsterClient, type ClientOptions, } from './client.js';
export { CallContext, type CallerAdmission, buildCallContext, applyRequestInterceptors, applyResponseInterceptors, applyErrorInterceptors, normalizeError, type Interceptor, type PeerAddr, type PeerProvenance, type ForwardedIdentity, type NodeAttribute, type NodeProperties, } from './interceptors/base.js';
export { ON_BEHALF_OF_METADATA, GATEWAY_ROLE, CONFIG_ADMIN_ROLE, IDENTITY_PUBLISHER_ROLE, ISSUABLE_ROLES_ATTRIBUTE, AMR_WEBAUTHN, AMR_PASSWORD, AMR_API_KEY, bearerToken, NodeConfigClient, type IdentityOverride, type NodeConfigSetRequest, type NodeConfigView, type NodeConfigAck, type NodeConfigOutstanding, type NodeConfigCallOptions, type EffectiveSetting, } from './identity.js';
export { RateLimitInterceptor, type RateLimitOptions } from './interceptors/rate-limit.js';
export { AuthInterceptor } from './interceptors/auth.js';
export { CompressionInterceptor } from './interceptors/compression.js';
export { AuditLogInterceptor, type AuditLogFn, type AuditEntry } from './interceptors/audit.js';
export { CapabilityInterceptor } from './interceptors/capability.js';
export { canonicalXlangBytes, computeContractId, contractIdFromContract, contractIdFromJson, contractIdFromService, buildTypeGraph, fromServiceInfo, setNativeContract, decodeTypeDefBytes, TypeKind as ContractTypeKind, ContainerKind, TypeDefKind, MethodPattern, CapabilityKind, ScopeKind, type ServiceContract, type MethodDef as ContractMethodDef, type CapabilityRequirement as ContractCapabilityRequirement, type CanonicalTypeDef, type CanonicalFieldDef, type CanonicalEnumValueDef, type CanonicalUnionVariantDef, } from './contract/identity.js';
export { type ContractManifest, type ManifestMethod, type ManifestField, FatalContractMismatch, verifyManifestOrFatal, manifestToJson, manifestFromJson, extractMethodDescriptors, saveManifest, } from './contract/manifest.js';
export { type ArtifactRef, buildCollection, publishContract, uploadCollection, fetchFromCollection, fetchContract, } from './contract/publication.js';
export { DynamicTypeFactory, createDynamicType, type DynamicType, } from './dynamic.js';
export { IrohTransport } from './transport/iroh.js';
export { CallReport, type CallAttempt } from './transport/report.js';
export { Node, NodeId, type NodeAddr, type NodeStartOptions, type LeaseGrantorOptions } from './node.js';
export { hpkeX25519SecretFromIdentity, hpkeX25519PublicFromIdentity, hpkeX25519PublicFromNodeId, } from './crypto.js';
export { GRANT_AAD_DOMAIN, GRANT_RECORD_VERSION, GrantRecord, PolicyDoc, grantAad, sealGrant, openGrant, sealGrantToKey, openGrantWithKey, sealNamespaceGrant, openNamespaceGrant, checkGrantRole, grantKey, reconcileGrant, reconcileNamespaceGrant, type GrantContext, type GrantOutcome, type GrantState, } from './grants.js';
export { Lease, MemorySerializer, GrantorSerializer, FenceRejectedError, leaseTransition, checkFence, type Fence, type LeaseSnapshot, type LeaseOptions, type LeaseStatus, type DenyReason, type AcquireOutcome, type TransitionOutcome, type LeaseRowState, type LeaseOp, type LeaseTransition, type LeaseSerializer, type FenceRejectionKind, ForeignLeaseSerializer, ForeignFencedResource, FencedOutcomeUnknownError, type LeaseBackend, type LeaseAuthorizer, type LeaseAuthorizerFn, type FencedResource, type ForeignLeaseSerializerOptions, } from './lease.js';
export { CoordinationClient, CoordinationReadClient, CoordinationLease, ResolvedMutation, CoordinationError, CoordinationAwaitingAckError, CoordinationUnresolvedError, CoordinationJournalFatalError, CoordinationJournalLockedError, CoordinationRpcError, CoordinationUnavailableError, CoordinationClosedError, CoordinationRejectedError, COORDINATION_OUTCOMES, COORDINATION_REASONS, CoordinationRights, MAX_AUDIT_PAGE, fenceOf, placementPlan, newOperationId, type CoordinationOutcome, type CoordinationReason, type CoordinationErrorKind, type CoordinationFence, type CoordinationClientOptions, type CoordinationReadClientOptions, type CoordinationLeaseOutcome, type ResourceKey, type ResourceKeyInput, type ResourceSnapshot, type MutationReply, type LogId, type MemberSeed, type MembershipChange, type AuditStreamOptions, type AclStatus, type AdminStatus, type AuditRecord, type ClientProbe, type ExportManifest, type GroupStatus, type MembershipStatus, type RetireReply, type SeparationSummary, type PlacementCandidate, type PlacementPolicy, type PlacementInput, type PlacementPlan, type PlacementRecommendation, PlacementManager, type PlacementManagerOptions, type PlacementPolicySource, type PlacementProvisioner, type ProvisionRequest, type TopologySource, type TopologyView, type PlacementReport, } from './coordination.js';
export { Topology, type LadderLevel, type SeparationVerdict, type PeerView, type QuicBytes, type QuicTraffic, type PeerBlobStats, type ClusterView, type TopologySnapshot, type TopologyTiming, type TopologySwarmOptions, AdmittedFilter, type AdmittedFilterFn, type AdmittedFilterOptions, type AdmittedFilterStats, } from './topology.js';
export { Upcalls, UpcallCancelledError, UPCALL_KINDS, UPCALL_STATUS, upcallCodecDecode, upcallCodecEncode, type UpcallKindName, type UpcallCancelReason, type UpcallFailureMode, type UpcallPolicy, type UpcallsOptions, type UpcallContext, type UpcallStats, } from './upcalls.js';
export { EdgeRouter, Expose, HttpBodyError, HttpBodyStream, HttpRelayBody, HttpRequest, HttpStreamPending, HttpStreamResponse, HttpUpload, RouteRegistration, relayHttp, relayHttpStream, relayHttpStreaming, requestRoute, type EdgeRoute, type ExposeAuthorizer, type ExposeAuthorizeRequest, type ExposeHttpOptions, type HttpBodyChunk, type HttpHandler, type HttpHeader, type HttpHeadersInit, type HttpResponse, type HttpResponseBody, type HttpVersion, type RelayHttpRequest, type RelayHttpStreamingOptions, type RelayHttpStreamOptions, type RelayedHttpResponse, type RoutePolicy, type RoutePolicyRequest, type RouteSpec, } from './expose.js';
export { type BlobFormat, type FetchStrategy, type ShareMode, type LocalAccess, type DownloadPolicyMode, type DocEventKind, type GossipEventKind, authorityFingerprint, defaultAuthorId, } from './data-plane.js';
export { PeerEvents } from './peer-events.js';
export type { DisconnectReason, PeerConnected, PeerDisconnected, PeerEvent, PeerEventsResult, PeerIdentity, PeerLagged, PeerSnapshot, } from './peer-events.js';
export type { AdmissionRequests, AuthorityReport, BlobFetchOutcome, BlobStatusInfo, BlobTransferCounts, BlobTransferStats, DrainReport, CollectionFetchResult, DocBytesEntry, DocEntry, DocEvent, DocEventReceiver, DocHandle, DocsClient, DocWithEvents, DownloadPolicy, FetchOptions, FetchReport, FetchResult, GossipClient, GossipEvent as GossipTopicEvent, GossipTopicHandle, IrohConnection, IrohSendStream, IrohRecvStream, IssuerPublishStatus, PathInfo, ProviderOutcome, RetireOutcome, } from '@aster-rpc/transport';
export { AsterConfig, resolveRootPubkey, loadIdentity, getProducerTokens, printConfig, mergeConfig, isEnrollmentEnabled, type EnrollmentConfig, type EnrollmentLimits, type EnrollmentRoles, type InviteProfile, type IssuerNamingConfig, type IdentityConfig, type ConnectConfig, type ForeignConfig, type ForeignRootConfig, type ForeignServerConfig, type ConnectTarget, type ConnectRank, type ConnectRetry, type ConnectBreaker, type CandidateSource, type Failover, type TrustPublished, type IdentityPublisherConfig, type TrustedIssuer, type RemoteConfig, type PolicyConfig, type AsterIdentity, type IdentityPeer, type RelayModeName, type DiscoveryMode, type HookFailureMode, type KeyExchangePolicy, type LogFormat, type LogLevel, type KeyMaterial, } from './config.js';
export { SecretKey } from './secret-key.js';
export { Selector } from './selector.js';
export { AsterLogger, createLogger, withRequestContext, getRequestContext, emitLog, type EmitLevel, type RequestContext, type LoggerOptions, } from './logging.js';
export { initObservability, ensureObservability, shutdownObservability, flushObservability, setLogSink, setLogDelivery, setLogFilter, pollLogs, logStats, prometheusText, consoleSink, pinoSink, winstonSink, LOG_LEVELS, LogFlag, type LogSink, type LogDeliveryOptions, type RustLogRecord, type LogStats, type ObservabilityOptions, type PinoLike, type WinstonLike, } from './observability.js';
export { metrics, Counter, UpDownCounter, Histogram, Gauge, AttributeSet, type Attributes, type InstrumentOptions, } from './metrics.js';
export { tracing, Span, span, parseTraceparent, formatTraceparent, currentTraceContext, currentTraceId, currentSpanId, currentBaggage, currentTraceparent, withTraceContext, traceMetadata, tracingMixin, winstonTracingFormat, type TraceContext, type SpanKind, type SpanAttributes, type SpanOptions, } from './tracing.js';
export type { HealthServer, ReadinessCheckHandle } from '@aster-rpc/transport';
export type { CreatedInvite, IssueNamedOptions, NamedCredential, RouteNames } from '@aster-rpc/transport';
export { HeldResources } from './held.js';
export type { HeldEntry } from '@aster-rpc/transport';
export { AsterServer, AsterClientWrapper, ProxyClient, REGISTRY_NAMESPACE_ATTRIBUTE, type AsterServerOptions, type AsterClientOptions, type ServiceSummary, type ForeignAnswer, } from './runtime.js';
export { loadProducerTokens, resolveAsterAddress, startRegistrationLoop, type ProducerTokenEntry, type NodeInfo, type RegistrationLoopOptions, type RegistrationTransport, } from './registration.js';
export { anyOf, allOf } from './capabilities.js';
export { generateKeypair, generateRootKeypair, loadPrivateKey, loadPublicKey, verifySignature, sign, verify, ATTR_ROLE, ATTR_NAME, hexToBytes, bytesToHex, } from './trust/credentials.js';
export { DELEGATED_ADMISSION_ALPN, gateAdmitter, type PeerAdmitter, } from './trust/hooks.js';
export { GatePolicy, PeerAdmissionStore, type TrustMode, type AdmissionSource, type AdmissionRequest, type AdmitOptions as PeerAdmitOptions, type GateDecision, type GatePolicyOptions, type PeerAdmission, type AdmissionHooks, type AdmissionHookRequest, type AdmissionRejection, } from './gate.js';
export { evaluateCapability, extractCallerRoles, validateRcan, encodeRcan, decodeRcan, } from './trust/rcan.js';
export { RpcServer, type ServerOptions } from './dispatch.js';
export { DispatchLoop, DispatchEventKind, DispatchFlags, CancelReason as DispatchCancelReason, SubmitResult, DEFAULT_DISPATCH_DELIVERY, DISPATCH_DELIVERIES, type DispatchDelivery, type DispatchLoopOptions, type DispatchServerTuning, } from './dispatch-server.js';
export { lowerService, lowerServiceJson, dynamicContractId, normalizeRequirement, type DynamicServiceSpec, type DynamicMethodSpec, type ServiceLike, } from './lowering.js';
export { RegistryClient, type RegistryArtifactRef, type EndpointLease as RegistryEndpointLease, } from './registry/client.js';
export { RegistryPublisher, type RegistryPublisherOptions, } from './registry/publisher.js';
export { RegistryACL, } from './registry/acl.js';
export { RegistryGossip, } from './registry/gossip.js';
export { keySegment, decodeKeySegment, contractKey, manifestKey, versionKey, versionPrefix, parseVersionKey, channelKey, tagKey, leaseKey, leasePrefix, aclKey, configKey, REGISTRY_PREFIXES, } from './registry/keys.js';
export { HealthStatus, GossipEventType, validate as validateHealthStatus, isLeaseFresh, isLeaseRoutable, type ServiceSummary as RegistryServiceSummary, type ArtifactRef as RegistryArtifactModel, type EndpointLease, type GossipEvent, } from './registry/models.js';
export { verifyAttestation, verifyToken, verifyProofOfPossession, buildChallengeBytes, handleDelegatedAdmissionConnection, type SigningKeyAttestation, type EnrollmentToken, type DelegatedAdmissionPolicy, type DelegatedAdmissionResult, type BiStream, type AdmissionConnection, } from './trust/delegated.js';
export { AuditOutbox, AuditOutboxError, type AuditOutboxErrorKind, type AuditDestination, type AuditOutboxConfig, type AuditEvent, type AuditJson, type AuditOutboxStatus, type AuditDeliveryError, type AuditDispositionReceipt, type AuditQuarantineExport, type AuditAcknowledgement, AUDIT_ACKNOWLEDGEMENT_PAGE_MAX, } from './audit-outbox.js';
export { HttpListener, HttpListenerStartError, type HttpListenerOptions, type RpcAuthenticator, type RpcAuthRequest, type RpcAuthIdentity } from './http-listener.js';
export { generateSelfSignedCertificate, generateWebTransportCertificate, verifyCertificateBinding, type GeneratedCertificate } from './tls.js';
export { BlobCustody, BlobCustodyError, type BlobsClient, type BlobCustodyErrorKind, type BlobOperationOptions } from './blobs.js';
export { CoordinationProvisioning, ProvisioningError, type ProvisioningBytes, type ProvisioningVoterSeed, type GenesisInput, type JoinPermitInput, type VerifiedGenesis, type VerifiedJoinPermit, type ProvisioningErrorCode, } from './coordination-provisioning.js';
export { WebTransportListener, WebTransportSession, WebTransportStream } from "./webtransport.js";
export type { WebTransportOptions, WebTransportOperation, WebTransportSessionInfo, WebTransportStreamInfo, WebTransportCloseInfo, WebTransportStats } from "./webtransport.js";
export { referenceSnakeCase, notPlain, plainSuggestion, checkFieldNames, type FieldNameEntry } from './field-names.js';
export { ContentPending } from './content-pending.js';
export type { ContentProgress, ContentWatch } from '@aster-rpc/transport';
//# sourceMappingURL=index.d.ts.map