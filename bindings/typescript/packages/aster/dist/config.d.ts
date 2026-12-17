/**
 * AsterConfig — node / server / client configuration.
 *
 * A typed options object lowered onto the Rust `aster::AsterConfig`. Loading
 * is done by the Rust loaders (plan D1), so env / TOML semantics are the same
 * in every binding (`docs/aster-rust-getstarted.md` §2.2):
 *
 *   defaults < `aster.toml` ({@link AsterConfig.fromFile}) <
 *   `ASTER_*` env ({@link AsterConfig.fromEnv}) < fields set in code
 *
 * @example
 * ```ts
 * await using node = await Node.start({
 *   ...AsterConfig.fromEnv(),
 *   storagePath: '/var/lib/my-app',
 *   secretKeyFile: '/var/lib/my-app/node.key',
 * });
 * ```
 */
import type { AsterConfig as NativeAsterConfig } from '@aster-rpc/transport';
/** Relay selection. A bare relay URL is also accepted (means `custom`). */
export type RelayModeName = 'default' | 'staging' | 'disabled' | 'custom';
/** What a Gate 0 hook does when the host does not answer in time. */
export type HookFailureMode = 'fail_open' | 'fail_closed';
/** Key-exchange policy of a leg that may fall back to classical `X25519`. */
export type KeyExchangePolicy = 'prefer' | 'require';
/** Log output format. */
export type LogFormat = 'text' | 'json';
/** Log level. */
export type LogLevel = 'debug' | 'info' | 'warning' | 'error';
/** A 32-byte key: 64 hex characters or the raw bytes. */
export type KeyMaterial = string | Uint8Array;
/** Where a target's candidates come from. */
export type CandidateSource = 'static' | 'registry' | 'registered';
/** Failover scope: any other node, only the same node, or none. */
export type Failover = 'any' | 'same-node' | 'none';
/** When published fields (`node.*`) count in a selector. */
export type TrustPublished = 'admitted' | 'never' | 'unverified';
/**
 * The `[foreign]` section (Rust `aster::ForeignConfig`), in the TOML shape. A
 * server with `roots` admits a partner node whose chain is anchored at a
 * pinned root, with `external.*` roles only and on RPC only, and serves
 * `aster.ops.Manifests`; a client connecting to a `servers` entry asks that
 * server for admission instead of enrolling with it.
 */
export interface ForeignConfig {
    roots?: ForeignRootConfig[];
    /** When set, the only roles any grant may hold. */
    grantable_roles?: string[];
    /** Foreign sessions held at once (default 256). */
    max_peers?: number;
    /** The longest admission a grant may ask for (default 3600). */
    max_lifetime_secs?: number;
    /** How long a decision may take (default 1000). */
    handler_timeout_ms?: number;
    servers?: ForeignServerConfig[];
    /**
     * Service roots (hex) whose owner-written service links this node honours;
     * a link naming any other root is ignored.
     */
    service_roots?: string[];
}
/**
 * One pinned foreign root: a node presenting a chain anchored at `root`
 * (naming `audience`, when set) gets `roles`, plus the roles its signed scopes
 * and tags map to. Every role must be `external.*`.
 */
export interface ForeignRootConfig {
    /** The foreign root's public key, 64 hex characters. */
    root: string;
    audience?: string;
    roles?: string[];
    scopes?: Record<string, string[]>;
    tags?: Record<string, string[]>;
    /** Attributes every admitted node gets (a tenant label); no `aster.` keys. */
    attributes?: Record<string, string>;
    /** How long an admission lasts (default 900). */
    lifetime_secs?: number;
    /**
     * Docs namespaces (hex) this root's nodes may reconcile with this node;
     * each must be registered as grantable.
     */
    namespaces?: string[];
}
/** One server under another root, for a client. */
export interface ForeignServerConfig {
    /** The server's node id, 64 hex characters. */
    node_id: string;
    /** Present this node's credential (default true). */
    present_credential?: boolean;
    /** A file holding an application token to present. */
    token_file?: string;
}
/** `[connect.rank]`: how candidates are ordered. */
export interface ConnectRank {
    prefer?: Array<'locality' | 'observed' | 'load'>;
}
/** `[connect.retry]`. */
export interface ConnectRetry {
    /** One attempt's time limit; `0` = none. */
    attempt_timeout_ms?: number;
    max_attempts?: number;
    /** First wait between attempts (default 100), doubling to `max_backoff_ms`. */
    backoff_ms?: number;
    /** Longest wait between attempts (default 5000). */
    max_backoff_ms?: number;
}
/** `[connect.breaker]`. */
export interface ConnectBreaker {
    /** Failures that open the breaker; `0` = off. */
    after_failures?: number;
    for_ms?: number;
}
/** `[connect.targets.<name>]`: the `[connect]` settings for matching services. */
export interface ConnectTarget {
    /** Service name patterns this target covers. */
    services: string[];
    selector?: string;
    /** The selector replaces the `[connect]` one instead of narrowing it. */
    selector_replaces?: boolean;
    sources?: CandidateSource[];
    endpoint_addrs?: string[];
    failover?: Failover;
    warm_connections?: number;
    rank?: ConnectRank;
    /** The call budget for this target, in milliseconds; `0` = none. */
    deadline_ms?: number;
    retry?: ConnectRetry;
    breaker?: ConnectBreaker;
}
/**
 * The `[connect]` section (Rust `aster::ConnectConfig`), in the JSON shape of
 * `ConnectConfig::to_json` / `from_json`: exactly the TOML keys. Unset
 * fields keep the Rust defaults.
 * @group Server and Client
 */
export interface ConnectConfig {
    /** Which candidates are acceptable, e.g. `"role=orders,region=eu"`. */
    selector?: string;
    sources?: CandidateSource[];
    /** The registry doc's ticket. */
    registry?: string;
    /** Static candidates (`aster1...` tickets). */
    endpoint_addrs?: string[];
    trust_published?: TrustPublished;
    failover?: Failover;
    /** Keep the next N ranked nodes connected. */
    warm_connections?: number;
    rank?: ConnectRank;
    /**
     * The whole-call budget (dialing, every attempt and every backoff) of a
     * unary call that sets no deadline of its own, in milliseconds; `0` =
     * none. A call's `deadlineSecs` wins.
     */
    deadline_ms?: number;
    retry?: ConnectRetry;
    breaker?: ConnectBreaker;
    /** Named targets, keyed by name. */
    targets?: Record<string, ConnectTarget>;
}
/**
 * Aster configuration. Every field is optional; omitted fields take the Rust
 * defaults. The loaders return every field filled in (keys as hex strings).
 *
 * The `u64` knobs accept `number` or `bigint`; loaders return a `number`
 * unless the value exceeds `Number.MAX_SAFE_INTEGER`.
 *
 * @group Server and Client
 */
export interface AsterConfig {
    /** Deployment root public key. `ASTER_ROOT_PUBKEY`, `[trust] root_pubkey`. */
    rootPubkey?: KeyMaterial;
    /**
     * File with the root public key (hex or `{"public_key": "<hex>"}`).
     * `ASTER_ROOT_PUBKEY_FILE`, `[trust] root_pubkey_file`. A configured file
     * that does not exist fails an enrollment start.
     */
    rootPubkeyFile?: string;
    /**
     * Pre-rotation commitment to the next root key (64 hex, as
     * `aster trust show` prints it). Without it every rotation statement is
     * refused. `ASTER_NEXT_ROOT_COMMITMENT`, `[trust] next_root_commitment`.
     */
    nextRootCommitment?: string;
    /** Rotations applied to reach the root (default 0). `ASTER_ROOT_SEQ`, `[trust] root_seq`. */
    rootSeq?: number | bigint;
    /**
     * Applied rotation statements, oldest first; needs `nextRootCommitment`.
     * `ASTER_ROOT_ROTATIONS` (comma-separated), `[trust] root_rotations`.
     */
    rootRotations?: string[];
    /**
     * This node's enrollment credential: the chain file `aster enroll node
     * --out` writes. Setting it enables enrollment.
     * `ASTER_ENROLLMENT_CREDENTIAL`, `[trust] enrollment_credential`.
     */
    enrollmentCredentialFile?: string;
    /**
     * This node's enrollment credential chain inline; wins over the file. A
     * value that is not a chain (a path, say) is refused.
     * `ASTER_ENROLLMENT_CREDENTIAL_CHAIN`, `[trust] enrollment_credential_chain`.
     */
    enrollmentCredentialChain?: string;
    /**
     * Enrollment (the `[enrollment]` section): which peers `AsterServer` admits
     * and how their credential claims become the roles `requires` checks. See
     * {@link EnrollmentConfig}.
     */
    enrollment?: EnrollmentConfig;
    /**
     * Route names on the issuer (`[enrollment.issuer.naming]`, Rust
     * `AsterConfig::issuer_naming`): `{}` enables the defaults, unset is off.
     * See {@link IssuerNamingConfig}.
     */
    issuerNaming?: IssuerNamingConfig;
    /**
     * Gateway identity (the `[identity]` section): whether this server accepts
     * calls a gateway makes on behalf of users, which identity providers it
     * trusts, and `[identity.publisher]`. See {@link IdentityConfig}.
     */
    identity?: IdentityConfig;
    /**
     * `aster.ops.NodeConfig` (the `[remote_config]` section): remote
     * overrides of `[identity]`, on by default behind `aster.config-admin`.
     * See {@link RemoteConfig}.
     */
    remoteConfig?: RemoteConfig;
    /** Producer address for consumer-side dialing. `ASTER_ENDPOINT_ADDR`. */
    endpointAddr?: string;
    /**
     * Peer selection (the `[connect]` section, `ASTER_CONNECT_*`): with it an
     * `AsterClient` needs no single server address; every call picks a node
     * for its service, fails over, and retries idempotent methods elsewhere.
     * Policy keys alone (`deadline_ms`, `retry`, `breaker`) do not make a client
     * select: a one-server client applies them to its connection.
     * The keys are the TOML shape. See {@link ConnectConfig}.
     */
    connect?: ConnectConfig;
    /**
     * The `[foreign]` section (`ASTER_FOREIGN_*`; C ABI 9.5): admitting peers
     * enrolled under other roots (`roots`, for a server), and the servers under
     * other roots this node is admitted by instead of enrolling (`servers`, for
     * a client). Needs enrollment. The keys are the TOML shape. See
     * {@link ForeignConfig}.
     */
    foreign?: ForeignConfig;
    /** Persistent node directory; in-memory when unset. `ASTER_STORAGE_PATH`. */
    storagePath?: string;
    /** Blob GC interval (ms); `0` / unset = no GC. `ASTER_GC_INTERVAL_MS`. */
    gcIntervalMs?: number | bigint;
    /**
     * zstd level for blob transport: unset = the default (3), `0` = off (the
     * node serves and fetches blobs on the plain ALPN only), `1`–`19` = that
     * level (larger values are clamped to 19). `ASTER_BLOB_ZSTD_LEVEL` (also
     * `off`), `[storage] blob_zstd_level`.
     */
    blobZstdLevel?: number;
    /**
     * Bound, in bytes, on the page cache of the persistent document store
     * (`docs.redb`); unset keeps redb's default of 1 GiB. The cache grows up to
     * the bound as pages are read, so it bounds that store's share of resident
     * memory; a smaller cache costs reads from disk instead. Ignored by
     * in-memory nodes. `0` is refused (by the env / TOML loaders, and when a
     * persistent node starts). `ASTER_DOCS_CACHE_BYTES`,
     * `[storage] docs_cache_bytes`.
     */
    docsCacheBytes?: number | bigint;
    /**
     * Bound, in bytes, on the page cache of the persistent blob store's metadata
     * database (`blobs.db`); as `docsCacheBytes`.
     * `ASTER_BLOBS_CACHE_BYTES`, `[storage] blobs_cache_bytes`.
     */
    blobsCacheBytes?: number | bigint;
    /**
     * How often a server renews its registry endpoint leases, in milliseconds;
     * unset keeps the default of 60 000 (60 s). The server refuses to start
     * when this is `0`, when `endpointLeaseTtlMs` is not greater than it, or
     * when the ttl exceeds one hour. `ASTER_ENDPOINT_LEASE_REFRESH_MS`,
     * `[registry] endpoint_lease_refresh_ms`.
     */
    endpointLeaseRefreshMs?: number | bigint;
    /**
     * How long each renewal keeps the endpoint leases fresh, in milliseconds;
     * unset keeps the default of 180 000 (180 s). Must exceed
     * `endpointLeaseRefreshMs` and be at most 3 600 000 (one hour), or the
     * server refuses to start. `ASTER_ENDPOINT_LEASE_TTL_MS`,
     * `[registry] endpoint_lease_ttl_ms`.
     */
    endpointLeaseTtlMs?: number | bigint;
    /** Node secret key. `ASTER_SECRET_KEY`, `[network] secret_key`. */
    secretKey?: KeyMaterial;
    /**
     * Node **secret key file** (64 hex characters) — the one on-disk identity
     * format shared with Rust and every binding. Loaded at start if it exists
     * (an explicit `secretKey` that disagrees is an error), otherwise created
     * (mode 0600) from `secretKey` or a fresh key. `ASTER_SECRET_KEY_FILE`.
     */
    secretKeyFile?: string;
    /** `.aster-identity` credential file. `ASTER_IDENTITY_FILE`, `[identity] file`. */
    identityFile?: string;
    /** `ASTER_RELAY_MODE`, `[network] relay_mode`. */
    relayMode?: RelayModeName | (string & {});
    /** Custom relay URLs (implies `custom`). `ASTER_RELAY_URLS`. */
    relayUrls?: string[];
    /** Local bind address, e.g. `"0.0.0.0:9000"`. `ASTER_BIND_ADDR`. */
    bindAddr?: string;
    /**
     * IPv6 bind address, e.g. `"[::]:7842"`: pins the IPv6 socket the way
     * `bindAddr` pins the IPv4 one (`bindAddr` must then be IPv4 or unset), so a
     * default-deny NetworkPolicy can allow one UDP port per family. A host
     * without IPv6 fails to start with it set. `ASTER_BIND_ADDR_V6`,
     * `[network] bind_addr_v6`.
     */
    bindAddrV6?: string;
    /**
     * Extra `ip:port` addresses published in every discovery record, e.g. a
     * Service or load-balancer address. Hints only: peers still verify the node
     * key in the TLS handshake. Requires direct IP transports.
     * `ASTER_ADVERTISE_ADDRS` (comma-separated), `[network] advertise_addrs`.
     */
    advertiseAddrs?: string[];
    /**
     * Address tickets (`aster1...`, Open credential) of peers this node may
     * dial, loaded while the endpoint is built, before enrollment, docs sync
     * or a voter dials. Routing hints only: they never admit a peer. An
     * invalid entry fails the start without echoing it.
     * `ASTER_PEER_ADDRS` (comma-separated), `[network] peer_addrs`.
     */
    peerAddrs?: string[];
    /**
     * PEM CA certificate files trusted for relay TLS beside the WebPKI roots
     * (a self-hosted relay with a private CA; also custom discovery's pkarr
     * relays). `ASTER_RELAY_CA_CERTS` (comma-separated), `[network] relay_ca_certs`.
     */
    relayCaCerts?: string[];
    /** Trust only `relayCaCerts` for relay TLS (default `false`). `ASTER_RELAY_CA_ONLY`, `[network] relay_ca_only`. */
    relayCaOnly?: boolean;
    /**
     * Key exchange for relay, DNS and pkarr connections (default `prefer`).
     * `prefer` offers the post-quantum hybrid `X25519MLKEM768` first and falls
     * back to `X25519` for infrastructure with no hybrid (n0's relays);
     * `require` offers only the hybrid and refuses a start that would reach n0's
     * relays or discovery. Peer connections are always hybrid-only.
     * `ASTER_INFRASTRUCTURE_KEY_EXCHANGE`, `[network] infrastructure_key_exchange`.
     */
    infrastructureKeyExchange?: KeyExchangePolicy;
    /**
     * Key exchange for the HTTP and WebTransport listeners (default `prefer`).
     * `require` refuses a client that does not offer `X25519MLKEM768`.
     * `ASTER_HTTP_KEY_EXCHANGE`, `[network] http_key_exchange`.
     */
    httpKeyExchange?: KeyExchangePolicy;
    /**
     * Address lookup for dialing by bare node id: `default` (n0 at
     * `iroh.link`), `none` (full addresses only), `local` (mDNS only) or
     * `custom` (`discoveryDnsOrigin` / `discoveryPkarrRelays`; setting either
     * selects it). `ASTER_DISCOVERY`, `[network] discovery`.
     */
    discovery?: DiscoveryMode;
    /** DNS origin for custom discovery, e.g. `"dns.example.internal"`. `ASTER_DISCOVERY_DNS_ORIGIN`, `[network] discovery_dns_origin`. */
    discoveryDnsOrigin?: string;
    /**
     * Pkarr relay URLs for custom discovery (publish and resolve).
     * `ASTER_DISCOVERY_PKARR_RELAYS` (comma-separated), `[network] discovery_pkarr_relays`.
     */
    discoveryPkarrRelays?: string[];
    /**
     * Re-bind a persistent node's last UDP ports on restart (default `true`);
     * `false` binds fresh ports and records none in `bind-ports.json`.
     * `ASTER_REUSE_LAST_PORT`, `[network] reuse_last_port`.
     */
    reuseLastPort?: boolean;
    /** mDNS local discovery. `ASTER_LOCAL_DISCOVERY`. */
    localDiscovery?: boolean;
    /** Connection monitoring. `ASTER_ENABLE_MONITORING`. */
    enableMonitoring?: boolean;
    /** Admission hooks (Gate 0). `ASTER_ENABLE_HOOKS`. */
    enableHooks?: boolean;
    /** Hook decision timeout (ms, default 5000). `ASTER_HOOK_TIMEOUT_MS`. */
    hookTimeoutMs?: number | bigint;
    /**
     * What a stalled or missing admission loop does after `hookTimeoutMs`:
     * `fail_closed` (default) rejects, `fail_open` (explicit opt-in) accepts.
     * `ASTER_HOOK_FAILURE_MODE`.
     */
    hookFailureMode?: HookFailureMode;
    /** Relay-only. `ASTER_CLEAR_IP_TRANSPORTS`. */
    clearIpTransports?: boolean;
    /** Direct-only. `ASTER_CLEAR_RELAY_TRANSPORTS`. */
    clearRelayTransports?: boolean;
    /** UPnP / NAT-PMP port mapping; unset = enabled. `ASTER_PORTMAPPER_CONFIG`. */
    portmapper?: boolean;
    /** HTTP/SOCKS proxy URL. `ASTER_PROXY_URL`. */
    proxyUrl?: string;
    /** Use `HTTP(S)_PROXY`. `ASTER_PROXY_FROM_ENV`. */
    proxyFromEnv?: boolean;
    transportMaxConcurrentBidiStreams?: number | bigint;
    transportMaxConcurrentUniStreams?: number | bigint;
    /** Per-stream receive window (bytes). */
    transportStreamReceiveWindow?: number | bigint;
    /** Per-connection receive window (bytes). */
    transportReceiveWindow?: number | bigint;
    /** Send window (bytes). */
    transportSendWindow?: number | bigint;
    transportMaxIdleTimeoutMs?: number | bigint;
    transportKeepAliveIntervalMs?: number | bigint;
    /** Initial UDP payload size (u16). */
    transportInitialMtu?: number;
    /** Upper bound that QUIC MTU discovery searches up to (u16); default 1452. */
    transportMtuDiscoveryUpperBound?: number;
    /** Incoming datagram buffer (bytes); `0` disables incoming datagrams. */
    transportDatagramReceiveBufferSize?: number | bigint;
    transportDatagramSendBufferSize?: number | bigint;
    transportSendFairness?: boolean;
    transportEnableSegmentationOffload?: boolean;
    /** Extra inbound ALPNs beyond blobs / docs / gossip. Not loaded from env. */
    alpns?: Array<string | Uint8Array>;
    /** `ASTER_LOG_FORMAT`, `[logging] format`. */
    logFormat?: LogFormat;
    /** `ASTER_LOG_LEVEL`, `[logging] level`. */
    logLevel?: LogLevel;
    /** Mask sensitive fields. `ASTER_LOG_MASK`. */
    logMask?: boolean;
    /** Health HTTP port; `0` disables unless `healthEnabled`. `ASTER_HEALTH_PORT`, `[health] port`. */
    healthPort?: number;
    /** Health HTTP host (default `127.0.0.1`; pods need `0.0.0.0`). `ASTER_HEALTH_HOST`, `[health] host`. */
    healthHost?: string;
    /**
     * Force the listener on (an ephemeral port when `healthPort` is 0) or off.
     * Unset: on exactly when `healthPort` is non-zero.
     * `ASTER_HEALTH_ENABLED`, `[health] enabled`.
     */
    healthEnabled?: boolean;
    /**
     * Label `aster.peer.bytes` per peer (`aster.peer`) instead of by locality
     * level. For small fleets and debugging: the first `metricsPeerLabelCap`
     * peers keep their own series, later ones count under `_OTHER`. Default
     * off. `ASTER_METRICS_PEER_LABELS`, `[metrics] peer_labels`.
     */
    metricsPeerLabels?: boolean;
    /** Peers with their own `aster.peer` series (default 64). `ASTER_METRICS_PEER_LABEL_CAP`, `[metrics] peer_label_cap`. */
    metricsPeerLabelCap?: number | bigint;
    /** Answer calls on new dialed RPC connections. Off by default; admission still applies.
     * `ASTER_ANSWER_CALLS_ON_DIALED_CONNECTIONS`, `[rpc] answer_calls_on_dialed_connections`. */
    answerCallsOnDialedConnections?: boolean;
    /**
     * The most encoded response bytes one served call may hold queued or in
     * flight in the transport writer. Unset keeps 128 MiB, which is also the
     * maximum: the setting only tightens, and a value outside `1..=134217728`
     * is refused with an error naming the setting. It covers one call's
     * reserved, queued and writer-held encoded bytes; a solitary legal item
     * can exceed a smaller budget. A method's `responseBufferBytes` may
     * tighten it further (the lower applies); `AsterServer`'s
     * `responseBufferBytes` option overrides it.
     * `ASTER_RESPONSE_BUFFER_BYTES`, `[rpc] response_buffer_bytes`.
     */
    responseBufferBytes?: number | bigint;
    /**
     * Stamp docs entries from the node's hybrid logical clock and carry it in
     * RPC call metadata. Clock health and step detection run whatever this is.
     * Default off. `ASTER_HLC_ENABLED`, `[hlc] enabled`.
     */
    hlcEnabled?: boolean;
    /**
     * Tolerated clock offset between nodes, in milliseconds (default 500); a
     * remote timestamp more than twice this ahead is refused. Peers must agree.
     * `ASTER_HLC_MAX_OFFSET_MS`, `[hlc] max_offset_ms`.
     */
    hlcMaxOffsetMs?: number | bigint;
}
/** Address lookup mode ({@link AsterConfig.discovery}). @group Server and Client */
export type DiscoveryMode = 'default' | 'none' | 'local' | 'custom';
/**
 * The admission policy, as the externally tagged `PolicyConfig` tree (the
 * same JSON as `ASTER_ENROLLMENT_POLICY` and the TOML `[enrollment] policy`).
 * Unknown nodes are refused when the node starts.
 *
 * @example
 * ```ts
 * const policy: PolicyConfig = { all_of: [{ scope: 'ops' }, 'tolerate_stale_policy'] };
 * ```
 * @group Enrollment
 */
export type PolicyConfig = 'tolerate_stale_policy' | 'require_registration' | {
    all_of: PolicyConfig[];
} | {
    any_of: PolicyConfig[];
} | {
    none_of: PolicyConfig[];
} | {
    source_cidr: string;
} | {
    audience: string;
} | {
    scope: string;
} | {
    tag: string;
} | {
    attribute_equals: {
        key: string;
        value: {
            type: 'bool' | 'int' | 'float' | 'string';
            value: boolean | number | string;
        };
    };
} | {
    issued_by: string;
} | {
    max_credential_age_secs: number;
} | {
    policy_synchronized_within: {
        max_age_secs: number;
        require_root?: boolean;
    };
};
/**
 * `[enrollment.limits]`: overrides of the Enrollment defaults
 * (`ASTER_ENROLLMENT_<FIELD>` upper-cased, e.g.
 * `ASTER_ENROLLMENT_HANDSHAKE_TIMEOUT_MS`).
 * @group Enrollment
 */
export interface EnrollmentLimits {
    handshakeTimeoutMs?: number | bigint;
    stepTimeoutMs?: number | bigint;
    policyTimeoutMs?: number | bigint;
    reconciliationIntervalMs?: number | bigint;
    maxAdmittedPeers?: number | bigint;
    /** Bound on enrolling with and synchronizing from a replica (default 15 000 ms). */
    syncTimeoutMs?: number | bigint;
    /** Opt-in: a restart holding a verified local fleet copy attaches to the replicas within this one budget, then starts from the copy unsynchronized. Absent or 0 is off; must not exceed syncTimeoutMs. Trial value 2 000. */
    localCopyStartBudgetMs?: number | bigint;
}
/**
 * `[enrollment.roles]`: how a peer's verified claims become the attributes
 * `requires` is checked against. A peer's roles are the comma-separated
 * values of the claim attribute `attribute`, plus every verified scope when
 * `scopesAsRoles`, plus the roles `scopes` / `tags` map its scopes and tags
 * to. Evaluated on every call.
 * @group Enrollment
 */
export interface EnrollmentRoles {
    /** Claim attribute listing roles (default `"aster.role"`; `""` disables it). `ASTER_ENROLLMENT_ROLE_ATTRIBUTE`. */
    attribute?: string;
    /** Each verified scope is also a role (default false). `ASTER_ENROLLMENT_SCOPES_AS_ROLES`. */
    scopesAsRoles?: boolean;
    /** Scope → roles. `[enrollment.roles.scopes]`. */
    scopes?: Record<string, string[]>;
    /** Tag → roles. `[enrollment.roles.tags]`. */
    tags?: Record<string, string[]>;
    /** Pass the other claim attributes to handlers (default true). `ASTER_ENROLLMENT_INCLUDE_ATTRIBUTES`. */
    includeAttributes?: boolean;
}
/**
 * The `[enrollment]` section, field for field the Rust `EnrollmentConfig`.
 *
 * Enrollment is on when `enabled` is `true`, or, with `enabled` unset, when
 * an `audience`, `fleetNamespace`, `issuerDelegationFile` or a credential
 * (`enrollmentCredentialFile` / `enrollmentCredentialChain`) is set. Once on,
 * every value is validated when the server or client starts and any missing
 * or malformed value fails the start with an error naming it: enrollment
 * never degrades to an open node.
 * @group Enrollment
 */
export interface EnrollmentConfig {
    /** Force enrollment on or off. `ASTER_ENROLLMENT_ENABLED`. */
    enabled?: boolean;
    /** Fleet audience. Required. `ASTER_ENROLLMENT_AUDIENCE`. */
    audience?: string;
    /** Fleet policy namespace (64 hex, from `aster enroll namespace create`). Required. `ASTER_ENROLLMENT_FLEET_NAMESPACE`. */
    fleetNamespace?: string;
    /**
     * Durable denials and watermarks. Default `<storagePath>/enrollment.json`;
     * a server with neither refuses to start, a client uses a temporary
     * directory. `ASTER_ENROLLMENT_STATE_PATH`.
     */
    statePath?: string;
    /** Policy replicas (`aster1…` tickets or 64-hex node ids). `ASTER_ENROLLMENT_REPLICAS`. */
    replicas?: string[];
    /** File holding the fleet read ticket used when a replica offers none. `ASTER_ENROLLMENT_POLICY_TICKET_FILE`. */
    policyTicketFile?: string;
    /** Admission policy (default `"tolerate_stale_policy"`). `ASTER_ENROLLMENT_POLICY` (JSON). */
    policy?: PolicyConfig;
    /** Refuse to start on an unsynchronized clock (Linux). `ASTER_ENROLLMENT_REQUIRE_SYNCHRONIZED_CLOCK`. */
    requireSynchronizedClock?: boolean;
    /** `iat`/`nbf` leeway, 0–300 s (default 60). `ASTER_ENROLLMENT_ACTIVATION_LEEWAY_SECS`. */
    activationLeewaySecs?: number | bigint;
    /** `[enrollment.limits]`. */
    limits?: EnrollmentLimits;
    /** `[enrollment.roles]`. */
    roles?: EnrollmentRoles;
    /**
     * Server only: run a delegated issuer holding this delegation chain
     * (`aster enroll delegate --out`) and serve `aster.enrollment.IssuerV1`.
     * `[enrollment.issuer] delegation_file`, `ASTER_ENROLLMENT_ISSUER_DELEGATION_FILE`.
     */
    issuerDelegationFile?: string;
    /** Lifetime of issued credentials in seconds (default 24 h). `[enrollment.issuer] lifetime`, `ASTER_ENROLLMENT_ISSUER_LIFETIME`. */
    issuerLifetimeSecs?: number | bigint;
    /** Issuer to renew this node's credential from (ticket or node id). `ASTER_ENROLLMENT_RENEW_FROM`. */
    renewFrom?: string;
    /** `false` disables renewal. `ASTER_ENROLLMENT_RENEW`. */
    renew?: boolean;
    /** Client: synchronize the fleet namespace the server offers (default true). `ASTER_ENROLLMENT_SYNCHRONIZE`. */
    synchronize?: boolean;
    /**
     * Server only: named invite profiles (`[enrollment.invites.<name>]`; needs
     * `issuerDelegationFile`). `AsterServer.invite(name)` creates an invite
     * from one; the invite copies the profile.
     */
    invites?: Record<string, InviteProfile>;
    /**
     * An `aster1…` invite ticket (a bearer secret). With no credential held, a
     * client or a server redeems it with the ticket's node before enrolling
     * and keeps the credential beside its key (`secretKeyFile`; a server
     * needs one, may not also hold a credential, and may not be an issuer).
     * An invite ticket as the `AsterClientWrapper` address sets it.
     * `ASTER_ENROLLMENT_INVITE`.
     */
    invite?: string;
}
/**
 * `[enrollment.invites.<name>]` (Rust `aster::InviteProfileConfig`): the
 * claims and limits of the invites a server's issuer creates from the
 * profile. Claims are complete sets.
 * @group Enrollment
 */
export interface InviteProfile {
    scopes?: string[];
    tags?: string[];
    /** Claim attributes (booleans, numbers or strings); `aster.role` carries roles, comma-separated. */
    attributes?: Record<string, boolean | number | string>;
    /** `"ephemeral"` (default) or `"persistent"`. */
    registration?: 'ephemeral' | 'persistent';
    ttlSecs?: number | bigint;
    uses?: number;
    /** Name each redeemer (needs `issuerNaming`). */
    routeName?: boolean;
}
/**
 * `[enrollment.issuer.naming]` (Rust `aster::IssuerNamingConfig`): the
 * issuer's route-name allocator. Server only; needs
 * `enrollment.issuerDelegationFile`, whose delegation must grant the
 * attribute key `aster.route.name`, otherwise the start fails. Env
 * `ASTER_ENROLLMENT_ISSUER_NAMING` (`true` enables the defaults) and
 * `ASTER_ENROLLMENT_ISSUER_NAMING_*`.
 * @group Enrollment
 */
export interface IssuerNamingConfig {
    /** The naming scope, a DNS label (default `default`). `ASTER_ENROLLMENT_ISSUER_NAMING_SCOPE`. */
    scope?: string;
    /** Seconds a renamed node's old name stays reserved (default 7 days). TOML `rename_grace`. */
    renameGraceSecs?: number | bigint;
    /** Seconds a removed node's name stays reserved (default 30 days). TOML `remove_cooldown`. */
    removeCooldownSecs?: number | bigint;
    /** Names no node may hold, beyond the built-in list. `ASTER_ENROLLMENT_ISSUER_NAMING_RESERVED`. */
    reserved?: string[];
}
/**
 * An identity provider whose tokens a server accepts in the
 * `aster-on-behalf-of` entry (`[[identity.trusted_issuers]]`, Rust
 * `aster::TrustedIssuer`). Its keys come from the fleet namespace, written by
 * a node holding `aster.identity-publisher`; this says whom to trust and how
 * to map roles. Needs Enrollment.
 * @group Gateway identity
 */
export interface TrustedIssuer {
    /** The exact `iss` claim. */
    iss: string;
    /** Accepted `aud` values (required). */
    audiences: string[];
    /** The claim roles are read from (an array of strings, or one space-separated string); unset: no roles. */
    rolesClaim?: string;
    /** Claim value → Aster role; unmapped values are dropped. */
    roleMap?: Record<string, string>;
    /** Longest `exp - iat` accepted, 1–86400 s (default 3600). */
    maxTokenLifetimeSecs?: number | bigint;
    /**
     * Whether a peer may present this issuer's tokens bound to its own key
     * (`cnf.jkt`) without `aster.gateway`: `'off'` (default; every token needs
     * a gateway), `'accept'` (bound tokens from their key, unbound ones need a
     * gateway) or `'require'` (only tokens bound to the calling peer).
     */
    callerBinding?: 'off' | 'accept' | 'require';
}
/**
 * `[identity.publisher]` (Rust `aster::IdentityPublisherConfig`): on the node
 * that publishes issuer keys, normally the gateway. It fetches each issuer's
 * JWK set over validated HTTPS and writes it into the fleet namespace. Needs
 * Enrollment, a credential granting `aster.identity-publisher` and the
 * root's sealed write grant (`aster enroll identity-publisher`).
 * @group Gateway identity
 */
export interface IdentityPublisherConfig {
    issuers: string[];
    /** Issuer → the `https` URL of its JWK set (required per issuer). */
    jwksUrl?: Record<string, string>;
    /** Scheduled refresh, 60–86400 s (default 3600). */
    refreshSecs?: number | bigint;
    /** Shortest gap between unknown-`kid` refreshes of one issuer (default 60). */
    minRefreshSecs?: number | bigint;
    /** Extra PEM trust anchor files for the providers' TLS. */
    caCerts?: string[];
    /** Trust only `caCerts`, not the WebPKI roots. */
    caOnly?: boolean;
    /**
     * The `aster.lease.Grantor` that elects one publisher among replicas (an
     * `aster1` ticket or a 64-hex node id). Unset: always publish.
     */
    leaseGrantor?: string;
    /** Publish without the lease once the grantor has been unreachable this long, in seconds; `0`: never (default 21600). */
    leaseFallbackSecs?: number | bigint;
    /** Longest wait between two attempts to acquire the lease (default 60). */
    leaseRetryMaxSecs?: number | bigint;
    /** Issuer URL prefixes an `aster.jwks-requester` may ask this publisher to track. Empty: the `aster.identity.KeyPublisher` service is off. */
    requestableIssuers?: string[];
    /** Hosts other than the issuer's own that a requested issuer's `jwks_uri` may be on. */
    jwksHosts?: string[];
    /** Most requested issuers tracked at once (default 64). */
    maxRequestedIssuers?: number | bigint;
}
/**
 * The `[identity]` section (env `ASTER_IDENTITY_*`). `AsterConfig.fromEnv`
 * / `fromFile` fill it through the Rust loaders, with the same names,
 * defaults and precedence as every binding.
 * @group Gateway identity
 */
export interface IdentityConfig {
    /**
     * Accept calls made on behalf of a user (default false: a call carrying
     * the entry is refused with `PERMISSION_DENIED`).
     * `ASTER_IDENTITY_ACCEPT_ON_BEHALF_OF`, `[identity] accept_on_behalf_of`.
     */
    acceptOnBehalfOf?: boolean;
    /** Providers whose tokens may be forwarded. `ASTER_IDENTITY_TRUSTED_ISSUERS` (JSON), `[[identity.trusted_issuers]]`. */
    trustedIssuers?: TrustedIssuer[];
    /** Longest edge-minted token lifetime, 1–300 s (default 300). `ASTER_IDENTITY_EDGE_TOKEN_MAX_LIFETIME_SECS`. */
    edgeTokenMaxLifetimeSecs?: number | bigint;
    /** Leeway for `iat` / `nbf` (never `exp`), 0–300 s (default 60). `ASTER_IDENTITY_CLOCK_LEEWAY_SECS`. */
    clockLeewaySecs?: number | bigint;
    /** Oldest issuer key set trusted, 60–2592000 s (default 172800). `ASTER_IDENTITY_MAX_KEY_SET_AGE_SECS`. */
    maxKeySetAgeSecs?: number | bigint;
    /** `[identity.publisher]` (`ASTER_IDENTITY_PUBLISHER`, JSON). */
    publisher?: IdentityPublisherConfig;
    /**
     * Filled by the loaders: where each overridable setting came from (file
     * or env) and its value then, so `aster.ops.NodeConfig` `get` reports it;
     * a value changed in code since reports `code`. Leave it alone.
     * @internal
     */
    sources?: Record<string, {
        source: string;
        value: string;
    }>;
}
/**
 * The `[remote_config]` section: `aster.ops.NodeConfig`, remote overrides
 * of overridable sections (`[identity]` today), served by default behind
 * `aster.config-admin`. A node without Enrollment refuses every change.
 * @group Gateway identity
 */
export interface RemoteConfig {
    /** `false` turns the service off; a stored record is then ignored. `ASTER_REMOTE_CONFIG_ENABLED`. */
    enabled?: boolean;
    /** Sections that may not be overridden, e.g. `['identity']`. `ASTER_REMOTE_CONFIG_LOCK`. */
    lock?: string[];
}
/** Lower an {@link AsterConfig} to the native object shape. @internal */
export declare function toNativeConfig(config?: AsterConfig): NativeAsterConfig;
/**
 * Loaders for {@link AsterConfig}, backed by the Rust `aster::AsterConfig`.
 * @group Server and Client
 */
export declare const AsterConfig: {
    /** Defaults overlaid with the `ASTER_*` entries of `process.env`. */
    fromEnv(): AsterConfig;
    /** Defaults < the `aster.toml` at `path` < `ASTER_*` entries of `process.env`. */
    fromFile(path: string): AsterConfig;
    /**
     * Validate `config` in Rust and return it with every default filled in.
     * Reads neither env nor files.
     */
    resolve(config?: AsterConfig): AsterConfig;
};
/**
 * Overlay `override` on `base` the way `AsterServer` / `AsterClient` resolve
 * their configuration (`{ ...AsterConfig.fromEnv(), ...opts.config }`), but
 * merging the `enrollment` section (and its `limits` / `roles`), `identity`
 * and `remoteConfig` field by field, so setting one value in code keeps the
 * rest from the environment or file.
 */
export declare function mergeConfig(base: AsterConfig, override?: Partial<AsterConfig>): AsterConfig;
/**
 * Whether `config` enables enrollment (Rust
 * `AsterConfig::is_enrollment_enabled`): `enrollment.enabled` when set,
 * otherwise when an audience, fleet namespace, issuer delegation or
 * credential is configured. The root key alone does not enable it.
 * @group Enrollment
 */
export declare function isEnrollmentEnabled(config: AsterConfig): boolean;
/**
 * The deployment root public key (hex) from `rootPubkey` / `rootPubkeyFile`
 * (Rust `AsterConfig::resolve_root_pubkey`). Both are read and must agree; a
 * missing file falls back to `rootPubkey`; a malformed file throws.
 */
export declare function resolveRootPubkey(config: AsterConfig): string | undefined;
/** A `[[peers]]` entry selected from `.aster-identity`. */
export interface IdentityPeer {
    name?: string;
    role?: string;
    /** Root public key (hex). */
    rootPubkey?: string;
    /** `type` in TOML, e.g. `"policy"`. */
    credentialType?: string;
    expiresAt?: number;
    endpointId?: string;
    signature?: string;
    /** Attributes; `aster.role` / `aster.name` synthesized when absent. */
    attributes: Record<string, string>;
    /** Published-service metadata (service name → fields). */
    publishedServices: Record<string, Record<string, unknown>>;
}
/** `[node] secret_key` and the selected peer from `.aster-identity`. */
export interface AsterIdentity {
    /** The file that was loaded. */
    path: string;
    /** `[node] secret_key` as 64 hex characters, if present. */
    secretKey?: string;
    /** The selected peer, if any. */
    peer?: IdentityPeer;
}
/**
 * Load a `.aster-identity` credential file (Rust `AsterConfig::load_identity`).
 *
 * `path` defaults to `./.aster-identity`. Peer selection: `peerName` wins,
 * else the first peer with `role`, else the first peer. Returns `null` when
 * the file does not exist; a malformed file throws.
 */
export declare function loadIdentity(path?: string, peerName?: string, role?: string): AsterIdentity | null;
/**
 * Parse TOML text with the Rust `toml` crate into plain values. Used by the
 * frozen credential readers, which need the raw `[[peers]]` entries.
 * @internal
 */
export declare function parseToml(text: string): Record<string, unknown>;
/**
 * Producer tokens in a peer's published services: service name → entry, for
 * entries that carry a `producer_token`.
 */
export declare function getProducerTokens(peer: Pick<IdentityPeer, 'publishedServices'>): Record<string, Record<string, unknown>>;
/** Print a resolved config (sensitive values masked). */
export declare function printConfig(config: AsterConfig): void;
//# sourceMappingURL=config.d.ts.map