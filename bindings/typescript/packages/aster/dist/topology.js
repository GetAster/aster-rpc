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
import { loadNative } from './native.js';
import { adapterTable } from './upcalls.js';
function peerOut(p) {
    return {
        nodeId: p.nodeId,
        level: p.level,
        levelRank: p.levelRank,
        levelReason: p.levelReason,
        ...(p.rttUs != null ? { rttUs: p.rttUs } : {}),
        ...(p.jitterUs != null ? { jitterUs: p.jitterUs } : {}),
        lossPpm: p.lossPpm,
        throughputBps: p.throughputBps,
        cwndCeilingBps: p.cwndCeilingBps,
        direct: p.direct,
        ...(p.relayUrl != null ? { relayUrl: p.relayUrl } : {}),
        ...(p.remoteAddr != null ? { remoteAddr: p.remoteAddr } : {}),
        congestionEvents: p.congestionEvents,
        samples: p.samples,
        confidence: p.confidence,
        lastMeasured: new Date(p.lastMeasuredUnixMs),
        ...(p.clusterHeldSinceUnixMs > 0 ? { clusterHeldSince: new Date(p.clusterHeldSinceUnixMs) } : {}),
        isConnected: p.isConnected,
        quicTraffic: { ...p.quicTraffic },
        blobTransfer: { ...p.blobTransfer },
    };
}
function clusterOut(c) {
    return Object.freeze({
        members: Object.freeze(c.members),
        bridge: c.bridge,
        witnesses: Object.freeze(c.witnesses),
    });
}
/**
 * This node's topology view — `node.topology()`.
 * @group Topology
 */
export class Topology {
    native;
    /** @internal */
    constructor(
    /** @internal */
    native) {
        this.native = native;
    }
    /** Whether the node runs with monitoring (the view's prerequisite). */
    get hasMonitoring() {
        return this.native.hasMonitoring;
    }
    /** Every known peer (recently disconnected ones too, decaying). Empty without monitoring. */
    peers() {
        return this.native.peers().map(peerOut);
    }
    /** One peer's view, or `undefined`. */
    peer(id) {
        const p = this.native.peer(id);
        return p ? peerOut(p) : undefined;
    }
    /**
     * Join the topology swarm keyed by the shared namespace `secret` (hex or
     * 32 bytes) and start publishing this node's measurements. Needs
     * monitoring.
     */
    enableShared(secret, options) {
        const { admitted, ...rest } = options ?? {};
        const filter = admitted == null ? undefined : admitted instanceof AdmittedFilter ? admitted : new AdmittedFilter(admitted);
        return this.native.enableShared(secret, options ? rest : undefined, filter?.native);
    }
    /** The derived clusters of the joined swarm. */
    async clusters() {
        return (await this.native.clusters()).map(clusterOut);
    }
    /** The cluster containing this node, or `undefined` while it is not (yet) a vertex. */
    async myCluster() {
        const c = await this.native.myCluster();
        return c ? clusterOut(c) : undefined;
    }
    /** Separation verdict for two nodes (each call may see a different view; see {@link snapshot}). */
    separated(a, b) {
        return this.native.separated(a, b);
    }
    /** One immutable observation, answering everything from the same view. */
    async snapshot() {
        const snap = await this.native.snapshot();
        const clusters = Object.freeze(snap.clusters().map(clusterOut));
        const view = Object.freeze({
            clusters,
            clusterOf: (node) => clusters.find((c) => c.members.includes(node)),
            separated: (a, b) => snap.separated(a, b),
        });
        NATIVE_SNAPSHOTS.set(view, snap);
        return view;
    }
}
const NATIVE_SNAPSHOTS = new WeakMap();
/**
 * The native view behind a snapshot from {@link Topology.snapshot} (used by
 * the coordination placement planner).
 * @internal
 */
export function nativeTopologySnapshot(snapshot) {
    return NATIVE_SNAPSHOTS.get(snapshot);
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
export class AdmittedFilter {
    /** @internal */
    native;
    table;
    owned;
    remove;
    constructor(filter, options = {}) {
        const fn = typeof filter === 'function' ? filter : (ids, ctx) => filter.admitted(ids, ctx);
        const { upcalls, owned } = adapterTable(options.upcalls);
        this.table = upcalls;
        this.owned = owned;
        try {
            if (options.policy)
                upcalls.setPolicy('topology_admitted', options.policy);
            this.remove = upcalls.handle('topology_admitted', (async (req, ctx) => {
                const answer = await fn(req.nodeIds, ctx);
                if (!Array.isArray(answer) || answer.length !== req.nodeIds.length) {
                    throw new Error(`admitted filter answered ${Array.isArray(answer) ? answer.length : 'no list'} for ${req.nodeIds.length} ids`);
                }
                return { admitted: answer.map((a) => a === true) };
            }));
            this.native = new (loadNative().TopologyAdmittedFilter)(upcalls.native, {
                ...(options.ttlMs != null ? { ttlMs: options.ttlMs } : {}),
                ...(options.failureRetryMs != null ? { failureRetryMs: options.failureRetryMs } : {}),
                ...(options.maxBatch != null ? { maxBatch: options.maxBatch } : {}),
            });
        }
        catch (e) {
            if (owned)
                upcalls.close();
            throw e;
        }
    }
    /** The table this filter answers on. */
    get upcalls() {
        return this.table;
    }
    /** The answer the filter gives `node` right now (a lookup: queues a refresh on a miss / stale entry). */
    isAdmitted(node) {
        return this.native.isAdmitted(node);
    }
    /** Resolve `nodes` now with one call to your function and cache the answers. */
    prefetch(nodes) {
        return this.native.prefetch(nodes);
    }
    /** Push an answer (e.g. on revocation); served for `ttlMs`, effective at the next view. */
    set(node, admitted) {
        this.native.set(node, admitted);
    }
    /** Forget one id; the next lookup misses and re-resolves. */
    invalidate(node) {
        this.native.invalidate(node);
    }
    /** Forget every id. */
    clear() {
        this.native.clear();
    }
    stats() {
        return this.native.stats();
    }
    /**
     * Stop answering (later lookups get the failure mode once their entries
     * expire). Closes a private table.
     */
    close() {
        this.remove();
        if (this.owned)
            this.table.close();
    }
    [Symbol.dispose]() {
        this.close();
    }
}
//# sourceMappingURL=topology.js.map