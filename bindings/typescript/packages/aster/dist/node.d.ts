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
import type { AdmissionRequests, DocsClient, GossipClient, HealthServer, IrohConnection, Node as NativeNode } from '@aster-rpc/transport';
import { type AsterConfig } from './config.js';
import { type BlobsClient } from './blobs.js';
import { Expose } from './expose.js';
import type { AdmissionHooks, AdmissionRequest, GatePolicy } from './gate.js';
import { ForeignLeaseSerializer, GrantorSerializer, type MemorySerializer } from './lease.js';
import { Topology } from './topology.js';
import { type Upcalls } from './upcalls.js';
/**
 * A node id: the node's Ed25519 public key as 64 lowercase hex characters.
 * Branded so ids are not confused with other hex strings.
 * @group Node
 */
export type NodeId = string & {
    readonly __asterId: 'NodeId';
};
/** @group Node */
export declare const NodeId: {
    /** Validate and brand a node id (64 hex characters, case-insensitive). */
    parse(value: string): NodeId;
    /** Whether `value` is a well-formed node id. */
    is(value: unknown): value is NodeId;
};
/**
 * Where to reach a peer: its id plus any known direct addresses / relay URL.
 * @group Node
 */
export interface NodeAddr {
    nodeId: NodeId | string;
    /** `"ip:port"` socket addresses. */
    directAddresses?: string[];
    relayUrl?: string;
}
/** Options for {@link Node.serveLeaseGrantor}. @group Lease */
export interface LeaseGrantorOptions {
    /** Let any admitted caller `revoke` (default: only the `operator` role). */
    openRevoke?: boolean;
}
/** Options for {@link Node.start} beyond the config. @group Node */
export interface NodeStartOptions {
    /**
     * Gate 0: decide inbound admission in Rust with this policy (turns
     * `enableHooks` on). Without it, a node with `enableHooks` hands each
     * decision to {@link Node.admission}.
     */
    gate?: GatePolicy;
}
/**
 * A running Aster node. Start one with {@link Node.start}; close it with
 * `close()` or `await using`.
 *
 * @group Node
 */
export declare class Node implements AsyncDisposable {
    /**
     * The NAPI node handle, for the binding's own RPC / hook plumbing.
     * Not a stable API.
     * @internal
     */
    readonly native: NativeNode;
    private _closed;
    private _closing;
    private constructor();
    /**
     * Start a node. In-memory unless `config.storagePath` is set. Only the
     * given config is used — merge {@link AsterConfig.fromEnv} in yourself to
     * honour `ASTER_*` variables.
     */
    static start(config?: AsterConfig, options?: NodeStartOptions): Promise<Node>;
    /**
     * Wrap a node another owner started (the native `AsterServer` /
     * `AsterClient`). Its owner shuts it down.
     * @internal
     */
    static fromNative(native: NativeNode): Node;
    /** This node's id. */
    get id(): NodeId;
    /** This node's dialable address (id + current direct addresses). */
    get addr(): NodeAddr;
    /**
     * Direct socket addresses (`"ip:port"`) currently advertised. Empty until
     * the endpoint has bound and discovered its local addresses.
     */
    directAddresses(): string[];
    /**
     * The node's 32-byte secret key. Persist it (or set `secretKeyFile`) for a
     * restart-stable identity — the store does not keep it.
     */
    exportSecretKey(): Uint8Array;
    /** Whether the node was started with admission hooks (or a gate). */
    get hasHooks(): boolean;
    /**
     * Attach a Gate-0 policy (`null` detaches it). Applies from the next
     * admission decision. Needs a node started with hooks or a gate.
     */
    setGate(gate: GatePolicy | null): void;
    /**
     * Admission requests raised while no gate is attached — iterate with
     * `for await` and `accept()` / `reject(code, reason)` each. Outbound
     * dials by this node appear as `direction === 'outbound'`. One iterator
     * per node; needs a node started with `enableHooks: true`.
     */
    admission(): AsyncIterable<AdmissionRequest> & AdmissionRequests;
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
    serveAdmission(hooks: AdmissionHooks, options?: {
        upcalls?: Upcalls;
    }): {
        readonly upcalls: Upcalls;
        close(): void;
    };
    /** Blob store client. */
    blobs(): BlobsClient;
    /** Document sync client. */
    docs(): DocsClient;
    /** Gossip pub-sub client. */
    gossip(): GossipClient;
    /**
     * Open a connection to `peer` on `alpn`. With direct addresses / a relay
     * URL the peer is dialed directly; a bare id relies on discovery.
     */
    connect(peer: NodeId | string | NodeAddr, alpn: string | Uint8Array, answerCallsOnDialedConnections?: boolean): Promise<IrohConnection>;
    /**
     * Serve `/healthz`, `/readyz` and `/metrics` (OTel Prometheus text,
     * including the transport counters) on `host:port` from Rust. Port `0`
     * binds an ephemeral port. Starts the observability pipeline from the
     * environment when nothing has. Replaces the former `metricsPrometheus()`.
     */
    startHealth(options?: {
        host?: string;
        port?: number;
    }): Promise<HealthServer>;
    /**
     * This node's topology view (v1 per-peer proximity; v2 shared swarm).
     * Populates only when the node runs with `enableMonitoring: true`.
     */
    topology(): Topology;
    /**
     * A lease backend on the designated grantor `grantor` (an
     * `aster.lease.Grantor` service reached over RPC). The grantor must be
     * dialable by id (discovery, or its address added beforehand).
     */
    leaseGrantor(grantor: NodeId | string): Promise<GrantorSerializer>;
    /**
     * Serve `aster.lease.Grantor` over `serializer`, making this node a
     * designated grantor. Start the node with `alpns: ['aster/1']`. This owns
     * the node's RPC accept loop — don't also run an RPC server on it.
     * Returns a handle whose `close()` stops serving.
     */
    serveLeaseGrantor(serializer: MemorySerializer | ForeignLeaseSerializer, options?: LeaseGrantorOptions): {
        close(): void;
    };
    /**
     * A fresh exposure registry (see {@link Expose}); its authorizers, HTTP
     * handlers and route policies answer on `options.upcalls` or a private
     * table.
     */
    expose(options?: {
        upcalls?: Upcalls;
    }): Expose;
    /**
     * Own this node's accept loop for expose: inbound connections on one of
     * `alpns` (start the node with them in `alpns`) are fed to `expose`.
     * Don't also run an RPC server on the node. `close()` stops accepting.
     * Consumers open a stream with `connection.openExposeStream(serviceId)`.
     */
    serveExpose(expose: Expose, alpns: string[]): {
        close(): void;
    };
    /** Whether `close()` has been called. */
    get closed(): boolean;
    /** Shut down cleanly (flushes persistent state first). Idempotent. */
    close(): Promise<void>;
    /** `await using` support. */
    [Symbol.asyncDispose](): Promise<void>;
}
//# sourceMappingURL=node.d.ts.map