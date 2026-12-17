/**
 * Node — a running Aster node (QUIC endpoint + blobs / docs / gossip),
 * wrapping the Rust `aster::Node` (plan D1).
 *
 * @example
 * ```ts
 * import { AsterConfig, Node } from '@aster-rpc/aster';
 *
 * await using node = await Node.start({
 *   ...AsterConfig.fromEnv(),
 *   storagePath: './data',            // omit for an in-memory node
 *   secretKeyFile: './data/node.key', // restart-stable identity
 * });
 * console.log(node.id);
 * ```
 */
import { toNativeConfig } from './config.js';
import { wrapBlobsClient } from './blobs.js';
import { Expose } from './expose.js';
import { ForeignLeaseSerializer, GrantorSerializer } from './lease.js';
import { loadNative } from './native.js';
import { Topology } from './topology.js';
import { adapterTable } from './upcalls.js';
const NODE_ID_RE = /^[0-9a-f]{64}$/;
/** @group Node */
export const NodeId = {
    /** Validate and brand a node id (64 hex characters, case-insensitive). */
    parse(value) {
        const v = value.trim().toLowerCase();
        if (!NODE_ID_RE.test(v)) {
            throw new TypeError(`invalid node id (expected 64 hex characters): ${JSON.stringify(value)}`);
        }
        return v;
    },
    /** Whether `value` is a well-formed node id. */
    is(value) {
        return typeof value === 'string' && NODE_ID_RE.test(value);
    },
};
/**
 * A running Aster node. Start one with {@link Node.start}; close it with
 * `close()` or `await using`.
 *
 * @group Node
 */
export class Node {
    native;
    _closed = false;
    _closing = null;
    constructor(
    /**
     * The NAPI node handle, for the binding's own RPC / hook plumbing.
     * Not a stable API.
     * @internal
     */
    native) {
        this.native = native;
    }
    /**
     * Start a node. In-memory unless `config.storagePath` is set. Only the
     * given config is used — merge {@link AsterConfig.fromEnv} in yourself to
     * honour `ASTER_*` variables.
     */
    static async start(config = {}, options = {}) {
        const native = loadNative();
        return new Node(await native.Node.start(toNativeConfig(config), options.gate?.native));
    }
    /**
     * Wrap a node another owner started (the native `AsterServer` /
     * `AsterClient`). Its owner shuts it down.
     * @internal
     */
    static fromNative(native) {
        return new Node(native);
    }
    /** This node's id. */
    get id() {
        return this.native.nodeId();
    }
    /** This node's dialable address (id + current direct addresses). */
    get addr() {
        return { nodeId: this.id, directAddresses: this.directAddresses() };
    }
    /**
     * Direct socket addresses (`"ip:port"`) currently advertised. Empty until
     * the endpoint has bound and discovered its local addresses.
     */
    directAddresses() {
        return this.native.directAddresses();
    }
    /**
     * The node's 32-byte secret key. Persist it (or set `secretKeyFile`) for a
     * restart-stable identity — the store does not keep it.
     */
    exportSecretKey() {
        return new Uint8Array(this.native.exportSecretKey());
    }
    /** Whether the node was started with admission hooks (or a gate). */
    get hasHooks() {
        return this.native.hasHooks();
    }
    /**
     * Attach a Gate-0 policy (`null` detaches it). Applies from the next
     * admission decision. Needs a node started with hooks or a gate.
     */
    setGate(gate) {
        this.native.setGate(gate?.native ?? null);
    }
    /**
     * Admission requests raised while no gate is attached — iterate with
     * `for await` and `accept()` / `reject(code, reason)` each. Outbound
     * dials by this node appear as `direction === 'outbound'`. One iterator
     * per node; needs a node started with `enableHooks: true`.
     */
    admission() {
        return this.native.admission();
    }
    /**
     * Answer this node's admission requests with `hooks` over upcalls (kinds
     * `admission_handshake` / `admission_connect`) — the alternative to
     * {@link admission}; one or the other per node. An attached gate still
     * decides first. Without an answer (error, timeout) the upcall policy's
     * failure mode decides (fail-closed by default: a handshake is rejected
     * with `403 "hook unavailable"`); keep its timeout below the node's
     * `hookTimeoutMs`. Outbound dials are allowed unless `hooks.connect`
     * says otherwise. `close()` on the result removes the hooks (later
     * requests then get the failure mode).
     */
    serveAdmission(hooks, options = {}) {
        const { upcalls, owned } = adapterTable(options.upcalls);
        const removers = [];
        const close = () => {
            for (const r of removers.splice(0))
                r();
            if (owned)
                upcalls.close();
        };
        try {
            removers.push(upcalls.handle('admission_handshake', (async (req, ctx) => {
                const answer = await hooks.handshake({ peer: req.peer, alpn: req.alpn.toString('utf8'), alpnBytes: new Uint8Array(req.alpn), isAlive: req.isAlive }, ctx);
                if (answer === true)
                    return { accept: true };
                if (answer === false || answer == null)
                    return { accept: false };
                return {
                    accept: false,
                    ...(answer.code != null ? { code: answer.code } : {}),
                    ...(answer.reason != null ? { reason: Buffer.from(answer.reason) } : {}),
                };
            })), upcalls.handle('admission_connect', (async (req, ctx) => ({
                allowed: hooks.connect
                    ? (await hooks.connect({ peer: req.peer, alpn: req.alpn.toString('utf8'), alpnBytes: new Uint8Array(req.alpn) }, ctx)) === true
                    : true,
            }))));
            this.native.serveAdmissionUpcalls(upcalls.native);
        }
        catch (e) {
            close();
            throw e;
        }
        return { upcalls, close };
    }
    /** Blob store client. */
    blobs() {
        return wrapBlobsClient(this.native.blobsClient());
    }
    /** Document sync client. */
    docs() {
        return this.native.docsClient();
    }
    /** Gossip pub-sub client. */
    gossip() {
        return this.native.gossipClient();
    }
    /**
     * Open a connection to `peer` on `alpn`. With direct addresses / a relay
     * URL the peer is dialed directly; a bare id relies on discovery.
     */
    async connect(peer, alpn, answerCallsOnDialedConnections) {
        const alpnBuf = Buffer.from(typeof alpn === 'string' ? Buffer.from(alpn) : alpn);
        if (typeof peer === 'string') {
            return this.native.connect(peer, alpnBuf, answerCallsOnDialedConnections);
        }
        const direct = peer.directAddresses?.length ? peer.directAddresses : undefined;
        if (!direct && !peer.relayUrl) {
            return this.native.connect(peer.nodeId, alpnBuf, answerCallsOnDialedConnections);
        }
        return this.native.connectNodeAddr(peer.nodeId, alpnBuf, direct, peer.relayUrl, answerCallsOnDialedConnections);
    }
    /**
     * Serve `/healthz`, `/readyz` and `/metrics` (OTel Prometheus text,
     * including the transport counters) on `host:port` from Rust. Port `0`
     * binds an ephemeral port. Starts the observability pipeline from the
     * environment when nothing has. Replaces the former `metricsPrometheus()`.
     */
    async startHealth(options = {}) {
        return loadNative().HealthServer.start(this.native, options);
    }
    /**
     * This node's topology view (v1 per-peer proximity; v2 shared swarm).
     * Populates only when the node runs with `enableMonitoring: true`.
     */
    topology() {
        return new Topology(this.native.topology());
    }
    /**
     * A lease backend on the designated grantor `grantor` (an
     * `aster.lease.Grantor` service reached over RPC). The grantor must be
     * dialable by id (discovery, or its address added beforehand).
     */
    async leaseGrantor(grantor) {
        return new GrantorSerializer(await this.native.leaseGrantor(grantor));
    }
    /**
     * Serve `aster.lease.Grantor` over `serializer`, making this node a
     * designated grantor. Start the node with `alpns: ['aster/1']`. This owns
     * the node's RPC accept loop — don't also run an RPC server on it.
     * Returns a handle whose `close()` stops serving.
     */
    serveLeaseGrantor(serializer, options = {}) {
        if (serializer instanceof ForeignLeaseSerializer) {
            return this.native.serveForeignLeaseGrantor(serializer.native, options);
        }
        return this.native.serveLeaseGrantor(serializer.native, options);
    }
    /**
     * A fresh exposure registry (see {@link Expose}); its authorizers, HTTP
     * handlers and route policies answer on `options.upcalls` or a private
     * table.
     */
    expose(options = {}) {
        return new Expose(this.native.expose(), options.upcalls);
    }
    /**
     * Own this node's accept loop for expose: inbound connections on one of
     * `alpns` (start the node with them in `alpns`) are fed to `expose`.
     * Don't also run an RPC server on the node. `close()` stops accepting.
     * Consumers open a stream with `connection.openExposeStream(serviceId)`.
     */
    serveExpose(expose, alpns) {
        return this.native.serveExpose(expose.native, alpns);
    }
    /** Whether `close()` has been called. */
    get closed() {
        return this._closed;
    }
    /** Shut down cleanly (flushes persistent state first). Idempotent. */
    close() {
        if (!this._closing) {
            this._closed = true;
            this._closing = this.native.close();
        }
        return this._closing;
    }
    /** `await using` support. */
    async [Symbol.asyncDispose]() {
        await this.close();
    }
}
//# sourceMappingURL=node.js.map