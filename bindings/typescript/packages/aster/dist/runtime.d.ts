import { type HttpListener, type HttpListenerOptions, type RpcAuthenticator } from './http-listener.js';
import { ServiceRegistry } from './service.js';
import { LocalTransport } from './transport/local.js';
import { type AsterClient as ClientProxy } from './client.js';
import type { AsterTransport, CallOptions } from './transport/base.js';
import { AsterConfig } from './config.js';
import { Node } from './node.js';
import { type AsterLogger } from './logging.js';
import type { DispatchServer as NativeDispatchServer, CreatedInvite, DrainReport, HealthServer, IssuerPublishStatus, IssueNamedOptions, NamedCredential, RouteNames } from '@aster-rpc/transport';
import type { PeerEventsResult } from './peer-events.js';
import { type ExponentialBackoff } from './types.js';
import { HeldResources } from './held.js';
import type { Interceptor, NodeProperties } from './interceptors/base.js';
import type { AuditOutbox } from './audit-outbox.js';
import { NodeConfigClient } from './identity.js';
import { type RegisterGeneratedOptions } from './generated.js';
import { IrohTransport } from './transport/iroh.js';
/**
 * The `aster.ops.NodeInfo` attribute an `AsterServer` announces its contract
 * registry in (the registry doc's namespace id, 64 hex). Clients read it
 * after connecting to discover services for `proxy()` and generated clients.
 */
export declare const REGISTRY_NAMESPACE_ATTRIBUTE = "aster.registry_namespace";
/**
 * A service a server offers, as a client discovers it from the server's
 * contract registry (or as the server lists its own).
 * @group Server and Client
 */
export interface ServiceSummary {
    name: string;
    version: number;
    contractId: string;
    /** `shared` or `session`. */
    pattern: string;
    methods: string[];
    channels?: Record<string, string>;
    /** Serialization modes the server supports for this service (`xlang` = Fory). */
    serializationModes?: string[];
}
/** The parts of a doc event a sync wait reads. */
interface SyncWaitEvent {
    kind: string;
    syncOk?: boolean;
}
/**
 * The values of `hashes`, waiting up to `timeoutMs` for any not yet complete
 * locally. A value still missing at the deadline is `null` at its index.
 */
export declare function readWhenComplete(doc: {
    readEntryContentsIfComplete(hashes: string[]): Promise<Array<Buffer | undefined | null>>;
}, hashes: string[], timeoutMs: number): Promise<Array<Buffer | null>>;
export declare function waitForInitialSync(doc: {
    queryKeyPrefix(prefix: string): Promise<unknown[]>;
}, events: {
    recv(): Promise<SyncWaitEvent | null>;
}, timeoutMs: number, prefix?: string): Promise<boolean>;
/**
 * Options for AsterServer.
 * @group Server and Client
 */
export interface AsterServerOptions {
    services: object[];
    /** Explicit native aster.net.Topology baseline opt-in (default false); requires monitoring. */
    builtinTopology?: boolean;
    /** Rust-enforced role policy for every topology baseline method. */
    topologyRequires?: import("./service.js").CapabilityRequirement;
    /**
     * Accept (or refuse) calls a gateway makes on behalf of users, overriding
     * `config.identity.acceptOnBehalfOf` (`ASTER_IDENTITY_ACCEPT_ON_BEHALF_OF`).
     * Off, a call carrying a user's token is refused with `PERMISSION_DENIED`.
     */
    acceptOnBehalfOf?: boolean;
    /**
     * The most encoded response bytes one call may hold queued or in flight,
     * 1 byte to 128 MiB (the default and the maximum; the setting only
     * tightens). Overrides `config.responseBufferBytes`
     * (`ASTER_RESPONSE_BUFFER_BYTES`, `[rpc] response_buffer_bytes`); a
     * method's `@Rpc({ responseBufferBytes })` may tighten it and the lower
     * applies. A solitary legal item can exceed a smaller budget. Out of range
     * fails `start()` naming the setting.
     */
    responseBufferBytes?: number | bigint;
    /**
     * Record every `aster.ops.NodeConfig` `set` and `clear` in this durable
     * audit outbox (kinds `aster.node_config.set` / `aster.node_config.clear`).
     * A change the outbox does not accept is refused.
     */
    auditOutbox?: AuditOutbox;
    /**
     * Explicit generated metadata (output of `aster-gen`). When omitted,
     * `start()` auto-imports `./aster-rpc.generated.js` from the working
     * directory. Pass this only when the auto-import can't work (e.g.
     * bundled apps where dynamic import paths aren't resolvable).
     */
    generated?: Pick<RegisterGeneratedOptions, 'SERVICES' | 'WIRE_TYPES' | 'buildAllTypes'>;
    /**
     * Configuration, overlaid on `AsterConfig.fromEnv()` (the `enrollment`
     * section is merged field by field). Set `enrollment` (or the
     * `ASTER_ENROLLMENT_*` variables) to admit only enrolled peers.
     */
    config?: Partial<AsterConfig>;
    /** Path to a `.aster-identity` file whose `[node] secret_key` pins this node's key. Overrides config.identityFile. */
    identity?: string;
    /** Peer name for identity file lookup. */
    peer?: string;
    interceptors?: unknown[];
    /**
     * Rust `with_expose`: serve `registry` (`Expose.create()`) on `alpn`, which
     * the node also serves. Each exposed target `<id>` is listed in NodeInfo
     * `aster.services` as `http:<id>` and leased in the publication doc
     * (`[connect] registry`, or the server's own) with contract `http`,
     * version 0 and ALPN `alpn`, following expose / unexpose live. Being
     * listed grants nothing: each target's authorizer still checks every
     * tunnel.
     */
    expose?: {
        alpn: string;
        registry: import('./expose.js').Expose;
    };
}
/**
 * High-level Aster RPC server.
 *
 * Starts the Rust `AsterServer` from the resolved {@link AsterConfig},
 * serves the registered services on it, publishes their contracts and prints
 * a startup banner.
 *
 * Without enrollment configured the server is open: any peer may call any
 * method without `requires`. With enrollment configured (`config.enrollment`
 * / `ASTER_ENROLLMENT_*` and the `[trust]` root and credential), only peers
 * holding a credential from the root connect, and each peer's credential
 * roles are what `requires` is checked against, on every call. A
 * misconfiguration fails `start()` with an error naming the setting.
 *
 * @example
 * ```ts
 * // Run `npx aster-gen` first — start() auto-imports aster-rpc.generated.js
 * const server = new AsterServer({
 *   services: [new MissionControl()],
 * });
 * await server.start();
 * console.log(server.address);
 * await server.serve();
 * ```
 *
 * @group Server and Client
 */
export declare class AsterServer {
    readonly registry: ServiceRegistry;
    readonly config: AsterConfig;
    readonly logger: AsterLogger;
    private _health;
    private _node;
    private _rpcServer;
    private _running;
    private _closed;
    private _userInterceptors;
    private _builtinTopology;
    private _topologyRequires?;
    private _pendingServices;
    private _explicitGenerated;
    private _signalHandlers;
    private _starting;
    private _closing;
    private _serviceSummaries;
    private _registryNamespace;
    private _servePromise;
    private readonly _acceptOnBehalfOf;
    private readonly _responseBufferBytes;
    private readonly _auditOutbox;
    private readonly _expose;
    private _codec;
    constructor(opts: AsterServerOptions);
    /** Serve the registered services through authenticated HTTPS/WebTransport. */
    startHttp(options: HttpListenerOptions, authenticate: RpcAuthenticator): Promise<HttpListener>;
    /**
     * Explicit anonymous HTTPS/WebTransport; no callback is required or inferred.
     *
     * An HTTP caller has no enrollment identity: it never gets enrollment
     * roles, and methods without `requires` stay open to it. Serve
     * enrollment-gated services over Iroh only.
     */
    startPublicHttp(options: HttpListenerOptions): Promise<HttpListener>;
    /**
     * Whether the configuration installed Enrollment: only enrolled peers
     * connect, and `requires` reads each peer's credential roles. `false`
     * before `start()`.
     */
    get enrolled(): boolean;
    /**
     * The attributes `requires` sees for `peer` (hex node id) right now: its
     * credential roles (`aster.role`) and claim attributes when enrolled.
     */
    peerAttributes(peer: string): Record<string, string>;
    /**
     * Narrow an enrolled peer's roles at runtime. The credential sets the
     * maximum; runtime settings can only restrict. From the peer's next call
     * (calls in flight finish) its effective roles are its credential roles
     * intersected with `roles`: a role the credential lacks is never granted,
     * and `[]` leaves it none. Replaces an earlier restriction, survives
     * renewals of the same credential subject, and ends with the peer's
     * enrollment session (revocation, eviction, expiry). Throws when `peer`
     * (hex node id) has no live enrollment session.
     */
    restrictPeerRoles(peer: string, roles: readonly string[]): void;
    /**
     * Remove `peer`'s role restriction; its credential roles apply again from
     * its next call. Returns whether one was set.
     */
    clearPeerRestriction(peer: string): boolean;
    /**
     * This node's `aster.ops.NodeConfig` properties (name, tags, typed
     * attributes) as handlers see them (`ctx.nodeProperties`). They describe
     * the node and never authorise anything. Empty before `start()` or with
     * NodeConfig off.
     */
    nodeProperties(): NodeProperties;
    private get _native();
    /** The native server while serving. @internal */
    get dispatchServer(): NativeDispatchServer | null;
    private _requireNative;
    /**
     * What this server holds (Rust `AsterServer::held_resources`). The first
     * call turns the holder check on: a call carrying `aster.lease.resource`
     * for a resource the table does not show as held (at the call's
     * `aster.lease.epoch` or newer) is refused before dispatch with
     * `FAILED_PRECONDITION` and `aster.lease.not_holder`, so the client asks
     * its authority again. `set` / `remove` / `get` edit it; `track(lease)`
     * follows a grantor lease and `trackCoordination(lease)` a coordination
     * lease until they end. A handler that finds it no longer holds a
     * resource throws `notHolder(resource, heldEpoch)`. Routing is an optimisation: the
     * lease's fence still guards every protected write.
     */
    heldResources(): HeldResources;
    /**
     * This server's outbound channel (Rust `AsterServer::channel`): calls
     * pick a node by peer selection under the config's live `connect`, and
     * follow an `aster.ops.NodeConfig` override without a restart. Pass it
     * wherever a client takes a transport, e.g.
     * `createClient(Inventory, await server.channel())`. Candidates are
     * admitted through this server's Enrollment; this node is never one.
     * Every channel shares candidates, pooled connections and breakers.
     */
    channel(): Promise<IrohTransport>;
    /**
     * What {@link channel}'s selection would do for `service` (a name or a
     * `@Service` class): every candidate and why it is or is not eligible.
     * Calls nothing. The text holds node ids: log it locally, never return it
     * to a caller.
     */
    explainSelection(service: string | (new (...args: any[]) => any)): Promise<string>;
    /**
     * Issue an enrollment credential with a route name (Rust
     * `Issuer::issue_named`), on a server whose issuer runs
     * `issuerNaming` (`[enrollment.issuer.naming]`): `options.name` when
     * given, else the name `subject` (64-hex node id) already holds, else a
     * fresh one. Rejects without an issuer or route names, or for a refused
     * name (invalid, reserved, taken). Claims must not carry
     * `aster.route.name`: the allocator signs it.
     */
    issueNamed(subject: string, options?: IssueNamedOptions): Promise<NamedCredential>;
    /**
     * Create an invite from the profile `name` (`enrollment.invites`; Rust
     * `AsterServer::invite`). The `aster1…` ticket is a secret until the
     * invite is used up or expires; a node configured with it
     * (`enrollment.invite`) or a client given it as the address redeems it
     * with this server's issuer. Rejects for an unknown profile, without an
     * issuer, or for claims beyond the issuer's delegation.
     */
    invite(name: string): Promise<CreatedInvite>;
    /**
     * The issuer's route names (`issuerNaming`): `current`, `rename`,
     * `rebind`, `revoke`, `remove` and `records`; `null` without route names.
     */
    get routeNames(): RouteNames | null;
    /**
     * Start the node and prepare for serving. Idempotent.
     *
     * On first call, auto-imports `aster-rpc.generated.js` from the
     * working directory (unless `generated` was passed explicitly),
     * registers the generated metadata, then registers all services.
     */
    start(): Promise<void>;
    private _start;
    /**
     * Create a registry doc and publish each service's contract.
     *
     * After publication, `_registryNamespace` is set to the 64-char hex
     * namespace ID, which `start()` announces in `aster.ops.NodeInfo`.
     *
     * Non-fatal: if publication fails, the server still works — consumers
     * just won't get rich contract metadata.
     */
    private _publishContracts;
    /**
     * Walk every wire type reachable from this service's methods
     * (request + response types, transitively through nested `@WireType`
     * fields) and collect their canonical TypeDef bytes keyed by
     * hex-encoded type hash. The scanner (`aster-gen`) stamps both
     * `typeHashHex` and `typeDefBytes` on each WireTypeShape; if either
     * is missing on a type we simply skip it — the publisher falls back
     * to emitting a manifest-only collection, which is still spec-valid
     * but limits cross-language dynamic clients to the flat manifest
     * view.
     */
    private _collectReachableTypeDefs;
    /**
     * Build a ContractManifest from a ServiceInfo with field-level detail.
     */
    private _buildManifest;
    /**
     * Start accepting connections. Blocks until close() is called.
     */
    serve(): Promise<void>;
    /**
     * Gracefully drain, then close (Rust `AsterServer::drain`): readiness
     * flips to not-ready, new connections and calls are refused (clients see
     * {@link RpcError.isDraining}), idle connections close, in-flight calls and
     * calls on live sessions get up to `graceMs` to finish, and what still runs
     * at the deadline is cancelled. Resolves with what the drain did once the
     * server is closed.
     *
     * ```ts
     * process.once('SIGTERM', async () => {
     *   const report = await server.drain(30_000);
     *   console.log(`completed ${report.callsCompleted}, cancelled ${report.callsCancelled}`);
     * });
     * ```
     */
    drain(graceMs: number): Promise<DrainReport>;
    /** Whether {@link drain} has started. */
    get isDraining(): boolean;
    /**
     * The peers connected now and a stream of every connect and disconnect
     * after them, taken together so a peer connecting during the call is in the
     * snapshot or in the stream, never both and never neither (Rust
     * `AsterServer::peer_events`).
     *
     * Events are per peer: `connected` on a peer's first admitted `aster/1`
     * connection (past the node's gates, so a peer enrollment or a drain
     * refuses never appears), `disconnected` (with a `reason`) when its last
     * one ends. Whether the peer serves what you need is answered by reading
     * its `aster.services` NodeInfo attribute on `connected`. A consumer that
     * falls behind the bounded queue gets `lagged`; its recovery is to call
     * this again. Close `events` when done.
     *
     * ```ts
     * const { snapshot, events } = await server.peerEvents();
     * for await (const ev of events) {
     *   if (ev.kind === 'connected') console.log('peer up', ev.peer);
     * }
     * ```
     */
    peerEvents(): Promise<PeerEventsResult>;
    /**
     * Stop accepting connections and close the node.
     */
    close(): Promise<void>;
    private _close;
    /**
     * The `/healthz` `/readyz` `/metrics` listener (Rust), when the config
     * enables it (`healthPort`, `healthEnabled`; `ASTER_HEALTH_*`). Use it to
     * add readiness checks: `server.health?.check('db').set(true)`.
     */
    get health(): HealthServer | null;
    private _startHealth;
    /** The aster1... connection address for clients. */
    get address(): string;
    /** Hex endpoint ID of this server's node. */
    get endpointId(): string;
    /** The node this server runs on (blobs, docs, gossip). `close()` the server, not the node. */
    get node(): Node;
    /** Whether the server is running. */
    get running(): boolean;
    /** List of services hosted by this server. */
    get services(): ServiceSummary[];
    /** Registry doc namespace the server's contracts are published in (after start). */
    get registryNamespace(): string | undefined;
    /** Create a local in-process transport for testing. */
    localTransport(): LocalTransport;
    private _installSignalHandlers;
    private _printBanner;
}
/**
 * Options for AsterClientWrapper.
 * @group Server and Client
 */
export interface AsterClientOptions {
    /**
     * Connection address (aster1... ticket or hex EndpointId). Falls back to `config.endpointAddr` (`ASTER_ENDPOINT_ADDR`).
     * Optional when `config.connect` configures peer selection.
     */
    address?: string;
    /** @deprecated Use `address` instead. */
    endpointAddr?: string;
    transport?: AsterTransport;
    /**
     * Configuration, overlaid on `AsterConfig.fromEnv()` (the `enrollment`
     * section is merged field by field). With enrollment configured the
     * client presents `enrollmentCredentialFile` / `enrollmentCredentialChain`,
     * enrolls with the server and renews its credential.
     */
    config?: Partial<AsterConfig>;
    /** Path to a `.aster-identity` file whose `[node] secret_key` pins this node's key. Overrides config.identityFile. */
    identity?: string;
    /** Peer name for identity file lookup. */
    peer?: string;
    /** Retry configuration for reconnection. */
    retryBackoff?: ExponentialBackoff;
    /** Client interceptors applied to every typed client (`client()` / `service()`). */
    interceptors?: Interceptor[];
    /** Pre-generated type metadata from aster-gen (same as AsterServer.generated). */
    generated?: {
        SERVICES: readonly any[];
        WIRE_TYPES: readonly any[];
        buildAllTypes?: (fory: any, Type: any, codec: any) => Map<string, any>;
    };
}
/**
 * High-level Aster RPC client.
 *
 * Runs on the Rust `AsterClient`: it starts a node from the resolved
 * {@link AsterConfig} and, when enrollment is configured, presents this
 * node's credential, enrolls with the server over the reciprocal handshake,
 * synchronizes the fleet namespace and renews the credential, before the RPC
 * connection opens. Any misconfiguration or refusal rejects `connect()` with
 * an error naming the problem; a node without a credential cannot connect to
 * an enrolled server.
 *
 * @group Server and Client
 */
export declare class AsterClientWrapper {
    private transport;
    private readonly _interceptors;
    readonly config: AsterConfig;
    private backoff;
    private _connected;
    private _address;
    private _native;
    private _node;
    private _services;
    private _servicesLoaded;
    private _servicesPromise;
    private _registryNamespace;
    private _discoveryError;
    /** `[node] secret_key` (hex) from the `.aster-identity` file. */
    private _identitySecretKey;
    private readonly _generated?;
    private _registryDoc;
    private _registryJoinPromise;
    private _manifestCache;
    private _typeDefCache;
    private _remoteEndpointId;
    private _codec;
    private _dynamicRegisteredTags;
    constructor(opts: AsterClientOptions);
    /** Whether the client is connected. */
    get connected(): boolean;
    /** Whether calls pick a node each time (`[connect]` peer selection). */
    get selecting(): boolean;
    /**
     * What peer selection would do for `service` (optionally narrowed by
     * `selector`): every candidate and why it is or is not eligible. Calls
     * nothing. The text holds node ids: log it locally, never return it to a
     * caller. Rejects without `[connect]`.
     */
    explainSelection(service: string, selector?: string): Promise<string>;
    /** Whether the client enrolled with the server (enrollment configured). */
    get enrolled(): boolean;
    /** This client's node (after `connect()`); closed by `close()`. */
    get node(): Node | null;
    /** Whether this client renews its enrollment credential. */
    isRenewing(): Promise<boolean>;
    /** The enrollment credential chain this client currently presents (it changes when renewal succeeds). */
    credential(): Promise<string | null>;
    /**
     * The server's foreign admission of this client (granted `external.*` roles,
     * the ids of the contracts it may use, expiry), when the server is a
     * `foreign.servers` entry (C ABI 9.5); `null` otherwise.
     */
    foreignAdmission(): Promise<ForeignAnswer | null>;
    /**
     * Services the server offers, as discovered by {@link listServices} (empty
     * until then; `connect()` discovers them when the server announces a
     * contract registry).
     */
    get services(): ServiceSummary[];
    /** Registry namespace ID the server announced (after connect). */
    get registryNamespace(): string | undefined;
    /**
     * Connect to the server and open an RPC transport.
     *
     * If the client was created with a transport, this is a no-op. With
     * enrollment configured, the Rust client enrolls with the server first.
     * Then the server's `aster.ops.NodeInfo` is read for its contract registry
     * and the offered services are discovered.
     */
    connect(): Promise<void>;
    /**
     * Discover the services the server offers from its contract registry
     * (cached after the first success).
     */
    listServices(): Promise<ServiceSummary[]>;
    /**
     * Mint an edge token for a user (gateway identity; Rust
     * `AsterClient::user_token_issuer` + `Issuer::mint_user_token`), signed with
     * this node's key and bounded by the issuer delegation
     * (`aster.identity.issuable_roles`) in the credential this client
     * presents now. Send it as a call's `onBehalfOf`; this node needs
     * `aster.gateway`. `amr` says how the user signed in (at least one, e.g.
     * `AMR_WEBAUTHN`); `ttlSecs` 1–300. A role outside the delegation rejects.
     */
    mintUserToken(sub: string, roles: readonly string[], amr: readonly string[], ttlSecs: number): Promise<string>;
    /**
     * Tell this client's issuer-key publisher (`[identity.publisher]`) that a
     * token for `iss` carried `kid`: an unpublished kid refreshes that issuer
     * at once (at most every `minRefreshSecs`). Calls sent `onBehalfOf` are
     * noticed automatically. Returns whether this client runs a publisher.
     */
    noticeKid(iss: string, kid: string): Promise<boolean>;
    /** As {@link noticeKid}, reading `iss` and `kid` from a JWT (a token that does not parse is ignored). */
    noticeToken(token: string): Promise<boolean>;
    /** What the issuer-key publisher last published, per issuer; `null` without `[identity.publisher]`. */
    identityPublisherStatus(): Promise<Record<string, IssuerPublishStatus> | null>;
    /**
     * An `aster.ops.NodeConfig` admin client for the server this client is
     * connected to. This node needs `aster.config-admin` in its credential.
     */
    nodeConfig(): NodeConfigClient;
    private _requireNative;
    /** Create a typed client proxy for a service class. */
    client<T extends new (...args: any[]) => any>(serviceClass: T): Promise<ClientProxy<InstanceType<T>>>;
    /** Create a typed client proxy for a service class. */
    service<T extends new (...args: any[]) => any>(serviceClass: T): ClientProxy<InstanceType<T>>;
    /**
     * Create a dynamic proxy client for a service.
     *
     * On the first call per service, fetches the producer's published
     * manifest from the registry doc, synthesises request/response types
     * via {@link DynamicTypeFactory}, and registers them with the Fory
     * codec so proxy calls speak the same wire as the typed client.
     * Subsequent `proxy(sameName)` calls reuse the cached registration.
     *
     * @example
     * ```ts
     * const mc = await client.proxy("MissionControl");
     * const result = await mc.getStatus({ agentId: "edge-1" });
     * console.log(result.status);
     * ```
     */
    proxy(serviceName: string): Promise<ProxyClient>;
    /**
     * Join the producer's registry doc lazily on first dynamic call.
     * Typed clients (generated from the contract) don't need it, so we
     * avoid the cost at connect() time.
     */
    private ensureRegistryDoc;
    /**
     * Fetch and cache a contract manifest for ``(serviceName, version)``.
     * Tries the ``manifests/{contractId}`` shortcut first, falls back to the
     * blob collection via ``fetchContract`` when the shortcut is missing.
     */
    private ensureManifest;
    /**
     * Fetch + decode the canonical TypeDef graph for ``contractId``.
     * Returns two lookup views (by tag and by hex hash) sharing the same
     * underlying CanonicalTypeDef objects. Cached per contract.
     *
     * When the publisher didn't emit `types/{hash}.bin` blobs (legacy TS
     * pre-§11.4 parity, or third-party bindings that don't yet match),
     * the resulting maps are empty — callers then fall back to the flat
     * manifest-field proxy path.
     */
    private ensureTypeDefs;
    /**
     * Register request/response types for a service against the live Fory
     * codec, so dynamic proxy / session calls encode as Fory XLANG instead
     * of failing with "Failed to detect Fory type" on a plain object.
     * Returns `undefined` when the service does not advertise xlang or no
     * types could be synthesised (the caller then refuses: plan D5).
     */
    private _registerDynamicTypesForService;
    /** Reconnect with exponential backoff. */
    reconnect(connectFn: () => Promise<AsterTransport>, maxAttempts?: number): Promise<void>;
    /** Close the client, its transport and its node (stops credential renewal). */
    close(): Promise<void>;
}
/**
 * Dynamic proxy client -- invokes RPC methods without local type definitions.
 *
 * Created via `AsterClientWrapper.proxy("ServiceName")`. Supports all four
 * RPC patterns, each taking optional {@link CallOptions} (deadline,
 * metadata, signal, ...) last:
 *
 * ```ts
 * const mc = client.proxy("MissionControl");
 *
 * // Unary
 * const status = await mc.getStatus({ agent_id: "edge-7" }, { deadlineSecs: 5 });
 *
 * // Client streaming — pass an async iterable
 * const result = await mc.ingestMetrics(asyncGenerator());
 *
 * // Server streaming — use .stream()
 * for await (const entry of mc.tailLogs.stream({ level: "info" })) { ... }
 *
 * // Bidi streaming — use .bidi()
 * const ch = mc.runCommand.bidi({ metadata: { "x-trace": "t1" } });
 * await ch.open();
 * await ch.send({ command: "ls" });
 * for await (const r of ch) { ... }
 *
 * // Options on every call of a copy
 * const timed = mc.withOptions({ deadlineSecs: 2 });
 * ```
 *
 * @group Server and Client
 */
export declare class ProxyClient {
    private readonly serviceName;
    private readonly transport;
    private readonly _hintTypes?;
    private readonly _version;
    private readonly _options?;
    constructor(serviceName: string, transport: AsterTransport, _hintTypes?: Map<string, new (init?: any) => any> | undefined, _version?: number, _options?: CallOptions | undefined);
    /**
     * A copy of this proxy whose calls (every method, every pattern) carry
     * `options`. Replaces options set by an earlier `withOptions`; a call's own
     * options merge over these (metadata key by key).
     */
    withOptions(options: CallOptions): ProxyClient;
}
/**
 * Lazy bidi-stream wrapper used by ProxyClient. Opens the underlying
 * transport channel on first .open() / .send() / iteration.
 */
export declare class ProxyBidiChannel {
    private readonly serviceName;
    private readonly methodName;
    private readonly transport;
    private readonly _hintType?;
    private readonly _version;
    private readonly _options?;
    private _channel;
    constructor(serviceName: string, methodName: string, transport: AsterTransport, _hintType?: (new (init?: any) => any) | undefined, _version?: number, _options?: CallOptions | undefined);
    private _openOptions;
    open(): Promise<void>;
    send(payload: unknown): Promise<void>;
    close(): Promise<void>;
    [Symbol.asyncIterator](): AsyncIterator<unknown>;
}
/** A server's foreign admission of this node (C ABI 9.5). */
export interface ForeignAnswer {
    admitted: boolean;
    roles: string[];
    /** Ids of the contracts this node may call at least one method of. */
    contracts: string[];
    /** Unix seconds. */
    expires_at: number | null;
}
export {};
//# sourceMappingURL=runtime.d.ts.map