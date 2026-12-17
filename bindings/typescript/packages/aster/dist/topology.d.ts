/**
 * Topology — "where are my peers?" (Rust `aster::topology`).
 *
 * v1 is a passive per-peer proximity view (locality ladder, RTT, loss,
 * throughput, confidence) from connections the node already makes; it needs
 * a node started with `enableMonitoring: true`. v2 joins a shared topology
 * swarm keyed by a namespace secret (usually delivered in a sealed grant)
 * and derives the swarm-wide cluster view:
 *
 * ```ts
 * const topo = node.topology();
 * topo.peers();                                  // v1
 * await topo.enableShared(secret, { bootstrap: [rootId] });
 * const snap = await topo.snapshot();            // v2: one consistent view
 * snap.clusters; snap.separated(a, b);           // 'unknown' | 'connected' | 'separated'
 * ```
 *
 * Without an `admitted` filter every holder of the secret counts. With one
 * ({@link AdmittedFilter}, or a function), record authors and vertices are
 * filtered at read time by your JavaScript — see {@link AdmittedFilter} for
 * its cache semantics (the Rust filter is synchronous and never waits for
 * JavaScript).
 */
import type { Topology as NativeTopology, TopologySnapshot as NativeTopologySnapshot } from '@aster-rpc/transport';
import type { TopologyAdmittedFilter as NativeAdmittedFilter } from '@aster-rpc/transport';
import type { NodeId } from './node.js';
import { type UpcallContext, type UpcallPolicy, type Upcalls } from './upcalls.js';
/** Locality ladder level; lower is closer. @group Topology */
export type LadderLevel = 'same_host' | 'same_lan' | 'same_site' | 'same_region' | 'far';
/** `separated()` verdict. `unknown` is a real answer, never evidence of distance. @group Topology */
export type SeparationVerdict = 'unknown' | 'connected' | 'separated';
/** One peer's proximity view (v1). @group Topology */
export interface PeerView {
    nodeId: NodeId;
    level: LadderLevel;
    /** 0 (`same_host`) … 4 (`far`). */
    levelRank: number;
    /** The signal that justified the level. */
    levelReason: string;
    /** Smoothed RTT, µs (absent until measured). */
    rttUs?: number;
    /** EWMA of |ΔRTT|, µs (absent until two samples). */
    jitterUs?: number;
    lossPpm: number;
    throughputBps: number;
    cwndCeilingBps: number;
    direct: boolean;
    relayUrl?: string;
    /** The selected direct path's `ip:port`. */
    remoteAddr?: string;
    congestionEvents: number;
    samples: number;
    /** 0 … 0.99. */
    confidence: number;
    lastMeasured: Date;
    /** Since when RTT has held under the cluster threshold (absent = not held). */
    clusterHeldSince?: Date;
    isConnected: boolean;
    /**
     * QUIC bytes on this peer's connections, by protocol, cumulative since the
     * node started and across reconnects.
     */
    quicTraffic: QuicTraffic;
    /** Exact blob payload (and zstd wire) bytes exchanged with this peer. */
    blobTransfer: PeerBlobStats;
}
/**
 * QUIC-level bytes (UDP datagram payload, so headers, ACKs and retransmits
 * included) on one protocol's connections to a peer.
 * @group Topology
 */
export interface QuicBytes {
    quicBytesSent: number;
    quicBytesReceived: number;
}
/**
 * A peer's QUIC bytes by protocol (iroh opens one connection per ALPN).
 * `blobs` includes docs entry content; `other` is admission, enrollment and
 * custom ALPNs.
 * @group Topology
 */
export interface QuicTraffic {
    blobs: QuicBytes;
    blobsZstd: QuicBytes;
    docs: QuicBytes;
    gossip: QuicBytes;
    rpc: QuicBytes;
    other: QuicBytes;
}
/**
 * Blob transfer counters for one peer, since this node started. Monotonic.
 * Fetch figures count when each attempt ends.
 * @group Topology
 */
export interface PeerBlobStats {
    fetchedPayloadBytes: number;
    /** The part of `fetchedPayloadBytes` that came over zstd. */
    fetchedZstdPayloadBytes: number;
    /** Compressed bytes received while fetching over zstd. */
    fetchedWireBytes: number;
    /** Protocol bytes those decompressed to. */
    fetchedPlainBytes: number;
    servedPayloadBytes: number;
    servedZstdPayloadBytes: number;
    servedWireBytes: number;
    servedPlainBytes: number;
    /** Fetch attempts against this peer that fell back to plain transport. */
    plainFallbacks: number;
}
/** One derived cluster (v2). @group Topology */
export interface ClusterView {
    /** Sorted member ids (admitted and live only). */
    members: readonly NodeId[];
    bridge: NodeId;
    /** Top members by bridge score (includes the bridge). */
    witnesses: readonly NodeId[];
}
/**
 * One immutable topology observation: every answer comes from the same
 * derived view. Take one snapshot for a placement-grade decision instead of
 * mixing `clusters()` and `separated()` calls.
 * @group Topology
 */
export interface TopologySnapshot {
    readonly clusters: readonly ClusterView[];
    /** The cluster containing `node` in this view. */
    clusterOf(node: NodeId | string): ClusterView | undefined;
    /** Separation verdict between two nodes, from this view. */
    separated(a: NodeId | string, b: NodeId | string): SeparationVerdict;
}
/** Reader timing / coverage rules (design-doc defaults when unset). @group Topology */
export interface TopologyTiming {
    minHoldMs?: number;
    livenessTtlMs?: number;
    edgeTtlMs?: number;
    maxSkewMs?: number;
    separationCoverage?: number;
    witnessR?: number;
}
/** Options for {@link Topology.enableShared}. @group Topology */
export interface TopologySwarmOptions {
    /** Peers to start doc sync with, beyond already-connected peers. */
    bootstrap?: Array<NodeId | string>;
    /** Heartbeat cadence for this node's records, ms (default 60 000). */
    positionRefreshMs?: number;
    timing?: TopologyTiming;
    /**
     * Read-time producer filter. A function gets a private
     * {@link AdmittedFilter} with default options (kept for the node's
     * lifetime); pass your own filter to tune it, `prefetch`, or push
     * revocations.
     */
    admitted?: AdmittedFilter | AdmittedFilterFn;
}
/**
 * This node's topology view — `node.topology()`.
 * @group Topology
 */
export declare class Topology {
    /** @internal */
    readonly native: NativeTopology;
    /** @internal */
    constructor(
    /** @internal */
    native: NativeTopology);
    /** Whether the node runs with monitoring (the view's prerequisite). */
    get hasMonitoring(): boolean;
    /** Every known peer (recently disconnected ones too, decaying). Empty without monitoring. */
    peers(): PeerView[];
    /** One peer's view, or `undefined`. */
    peer(id: NodeId | string): PeerView | undefined;
    /**
     * Join the topology swarm keyed by the shared namespace `secret` (hex or
     * 32 bytes) and start publishing this node's measurements. Needs
     * monitoring.
     */
    enableShared(secret: string | Uint8Array, options?: TopologySwarmOptions): Promise<void>;
    /** The derived clusters of the joined swarm. */
    clusters(): Promise<ClusterView[]>;
    /** The cluster containing this node, or `undefined` while it is not (yet) a vertex. */
    myCluster(): Promise<ClusterView | undefined>;
    /** Separation verdict for two nodes (each call may see a different view; see {@link snapshot}). */
    separated(a: NodeId | string, b: NodeId | string): Promise<SeparationVerdict>;
    /** One immutable observation, answering everything from the same view. */
    snapshot(): Promise<TopologySnapshot>;
}
/**
 * The native view behind a snapshot from {@link Topology.snapshot} (used by
 * the coordination placement planner).
 * @internal
 */
export declare function nativeTopologySnapshot(snapshot: TopologySnapshot): NativeTopologySnapshot | undefined;
/**
 * Decides, for a batch of hex node ids, which are currently admitted
 * producers. Answer one boolean per id, in order.
 * @group Topology
 */
export type AdmittedFilterFn = (nodeIds: NodeId[], ctx: UpcallContext) => Promise<boolean[]> | boolean[];
/** Options for {@link AdmittedFilter}. @group Topology */
export interface AdmittedFilterOptions {
    /** How long an answer is served without a refresh (default 30 000 ms). */
    ttlMs?: number;
    /** How long a failed batch's fallback answer is cached (default 1 000 ms). */
    failureRetryMs?: number;
    /** Most ids per upcall (default 256). */
    maxBatch?: number;
    /** The table to answer on (default: a private one, closed by `close()`). */
    upcalls?: Upcalls;
    /**
     * Policy of the `topology_admitted` kind on that table. `failureMode` is
     * also the answer for ids not cached yet: `fail_closed` (default) filters
     * them, `fail_open` counts them.
     */
    policy?: UpcallPolicy;
}
/** Lookup counters of an {@link AdmittedFilter}. @group Topology */
export interface AdmittedFilterStats {
    /** Answered from a fresh entry. */
    hits: number;
    /** Answered from a stale entry (refresh queued). */
    stale: number;
    /** No entry: failure-mode answer, resolution queued. */
    misses: number;
    /** Batched upcalls issued. */
    upcalls: number;
}
/**
 * A topology `admitted` filter implemented in JavaScript.
 *
 * **Sync / cache semantics.** Rust's filter is synchronous and runs inside
 * every shared-view derivation (at most once a second), once per record
 * author and live vertex, so it never waits for JavaScript. It answers from
 * a cache:
 *
 * - a fresh entry answers directly;
 * - a stale entry (older than `ttlMs`) answers with the cached value while
 *   a refresh is queued (stale-while-revalidate);
 * - a miss answers with the failure mode (default: *not* admitted) while
 *   the id is queued.
 *
 * Queued ids are resolved by one background task in **batched** calls to
 * your function. So a newly seen producer counts from the first view
 * derived after its batch is answered (typically the next view, about a
 * second later), and a revoked one stops counting after `ttlMs` — or at the
 * next view if you push it with {@link set} / {@link invalidate}. A failed
 * batch (error, timeout) caches the fallback for `failureRetryMs` without
 * overwriting a real cached answer. Warm the cache with {@link prefetch}
 * before `enableShared` to skip the initial fallback window.
 * @group Topology
 */
export declare class AdmittedFilter implements Disposable {
    /** @internal */
    readonly native: NativeAdmittedFilter;
    private readonly table;
    private readonly owned;
    private readonly remove;
    constructor(filter: AdmittedFilterFn | {
        admitted: AdmittedFilterFn;
    }, options?: AdmittedFilterOptions);
    /** The table this filter answers on. */
    get upcalls(): Upcalls;
    /** The answer the filter gives `node` right now (a lookup: queues a refresh on a miss / stale entry). */
    isAdmitted(node: NodeId | string): boolean;
    /** Resolve `nodes` now with one call to your function and cache the answers. */
    prefetch(nodes: Array<NodeId | string>): Promise<void>;
    /** Push an answer (e.g. on revocation); served for `ttlMs`, effective at the next view. */
    set(node: NodeId | string, admitted: boolean): void;
    /** Forget one id; the next lookup misses and re-resolves. */
    invalidate(node: NodeId | string): void;
    /** Forget every id. */
    clear(): void;
    stats(): AdmittedFilterStats;
    /**
     * Stop answering (later lookups get the failure mode once their entries
     * expire). Closes a private table.
     */
    close(): void;
    [Symbol.dispose](): void;
}
//# sourceMappingURL=topology.d.ts.map