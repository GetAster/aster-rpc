/**
 * dispatch-server.ts -- the event loop under JS services on
 * `aster::rpc::Server` through the native `DispatchServer`
 * (261003_dynamic-dispatch-design.md §4.3).
 *
 * Rust routes every call (gates, sessions, deadlines, frame limits) and hands
 * JS one event per call; JS answers by `callId`. This module drives the
 * event-delivery variants measured in T4.0
 * (`_internal/docs/aster-rpc/bindings/261004_t4-dispatch-benchmark.md`):
 *
 * | delivery | how events arrive |
 * |---|---|
 * | `tsfn-batched` (default) | Events enter a bounded ring; one threadsafe-function notification drains the ready batch |
 * | `tsfn` | Compatibility alias for the same bounded, coalesced TSFN delivery |
 * | `ring` / `ring-await` | SPSC ring; JS loops on `await nextBatch()` |
 * | `ring-poll` | SPSC ring; sync `pollBatch()` from `setImmediate`, parking on `nextBatch()` when empty |
 *
 * `dispatch.ts` builds the handler table, `CallContext` and interceptors on
 * top of it; `RpcServer` / `AsterServer` use that.
 */
import type { AsterConfig, DispatchEvent, DispatchServer as NativeDispatchServer } from '@aster-rpc/transport';
import { type AuditOutbox } from './audit-outbox.js';
import type { CapabilityRequirement } from './service.js';
import type { DynamicServiceSpec } from './lowering.js';
export type { DispatchEvent };
export type { NativeDispatchServer };
export type { DynamicServiceSpec, DynamicMethodSpec } from './lowering.js';
/** How events reach JS (see the module doc). `ring` = `ring-await`. */
export type DispatchDelivery = 'tsfn' | 'tsfn-batched' | 'ring' | 'ring-await' | 'ring-poll';
/** The default delivery (T4.0 decision). */
export declare const DEFAULT_DISPATCH_DELIVERY: DispatchDelivery;
export declare const DISPATCH_DELIVERIES: readonly DispatchDelivery[];
/** `DispatchEvent.kind` values. */
export declare const DispatchEventKind: {
    readonly Call: 1;
    readonly Cancelled: 2;
    readonly ResponseWritable: 3;
    readonly ResponseClosed: 4;
    readonly SessionClosed: 5;
    readonly ConnectionClosed: 6;
    /** A connection on a non-RPC ALPN no Rust handler claimed (`alpn`); take it with `takeConnection(connectionId)`. */
    readonly NonRpc: 7;
};
/** `DispatchEvent.reason` for `Cancelled`. */
export declare const CancelReason: {
    readonly Peer: 1;
    readonly Deadline: 2;
    readonly InvalidRequest: 3;
};
/** `DispatchEvent.flags` bits. */
export declare const DispatchFlags: {
    readonly FirstIsEnd: 1;
    readonly NewSession: 2;
    readonly IrohAuthenticated: 4;
    /** The event carries `metadata`. */
    readonly HasMetadata: 256;
    /** The event carries `attributes`. */
    readonly HasAttributes: 512;
    /** An authenticator resolved a principal other than the transport peer (`transportPeer` is set). */
    readonly HasPrincipal: 4096;
    /** A gateway forwarded the call on behalf of a user (`onBehalfOf` is set). */
    readonly OnBehalfOf: 8192;
};
/** Results of the native `respond` / `send` / `finish` (`> 0` = queue full, bytes needed). */
export declare const SubmitResult: {
    readonly Ok: 0;
    readonly Closed: -1;
    readonly NotFound: -2;
    readonly TooLarge: -3;
    readonly Invalid: -4;
};
/** Native server options passed through to `DispatchServer.serve/start`. */
export interface DispatchServerTuning {
    /** Serve the baseline `aster.ops.NodeInfo` (default true). */
    builtinNodeInfo?: boolean;
    /** Serve the baseline `aster.net.Topology` (default false). */
    builtinTopology?: boolean;
    /** Rust-enforced Gate 3 policy for every topology baseline method. */
    topologyRequires?: CapabilityRequirement;
    /** Cap on concurrently open sessions per connection (default 1024). */
    maxSessionsPerConnection?: number;
    /** Cap on any handler in ms (Rust default 300 000; 0 = none). */
    handlerTimeoutMs?: number;
    /**
     * The most encoded response bytes one call may hold queued or in flight,
     * 1 byte to 128 MiB (the default and the maximum; the setting only
     * tightens). Overrides `config.responseBufferBytes`; a method's
     * `responseBufferBytes` may tighten it and the lower applies. Out of range
     * is refused at start.
     */
    responseBufferBytes?: number | bigint;
    /** Dispatch ring capacity for TSFN and ring deliveries (default 4096, minimum 16). */
    ringCapacity?: number;
    /** Per-kind maximum for foreign calls, sessions, RPC connections, and non-RPC connections (default 4096). */
    maxForeignInflight?: number;
    /**
     * Own-node servers only: accept (or refuse) calls made on behalf of
     * users, overriding the config's `identity.acceptOnBehalfOf`.
     */
    acceptOnBehalfOf?: boolean;
    /**
     * Own-node servers only: record every `aster.ops.NodeConfig` `set` and
     * `clear` in this durable audit outbox (Rust
     * `AsterServerBuilder::audit_outbox`). A change it does not accept is
     * refused.
     */
    auditOutbox?: AuditOutbox;
    /**
     * Serve this expose registry on `alpn` (Rust `with_expose`) and advertise
     * its targets as `http:<id>`: listed in NodeInfo and, on an own-node
     * server, leased in its publication doc with that ALPN. A server on a
     * given `node` needs the node started with `alpn`.
     */
    expose?: {
        alpn: string;
        registry: {
            native: unknown;
        };
    };
}
export interface DispatchLoopOptions extends DispatchServerTuning {
    /** Serve on this native node (started with `aster/1`). Else a node is started from `config`. */
    node?: unknown;
    /** With `node`: Gate 3 also reads attributes from this native `GatePolicy`'s store. */
    gateAttributes?: unknown;
    config?: AsterConfig;
    services: DynamicServiceSpec[];
    delivery?: DispatchDelivery;
    /** Max events per pull (ring variants). Default 256. */
    batchMax?: number;
    /** Called synchronously for every call event. Must not throw (a throw abandons the call). */
    onCall: (call: DispatchEvent, server: NativeDispatchServer) => void;
    /** Every other event (cancelled, session/connection closed, ...). */
    onEvent?: (event: DispatchEvent, server: NativeDispatchServer) => void;
}
/** A running prototype dispatch server: the native server plus its event loop. */
export declare class DispatchLoop {
    readonly native: NativeDispatchServer;
    readonly delivery: DispatchDelivery;
    private closed;
    private constructor();
    /** The server's `aster1…` ticket (own-node servers only; `''` when serving on a caller's node). */
    get address(): string;
    static start(opts: DispatchLoopOptions): Promise<DispatchLoop>;
    /** R1: one awaited pull per batch. */
    private runAwait;
    /** R2: sync polls from `setImmediate` while there is work; park on R1 when empty. */
    private runPoll;
    close(): Promise<void>;
}
/**
 * Submit with backpressure: retry `op` after `waitWritable` while it reports
 * a full queue. Resolves the final result (`0` sent, `< 0` an error).
 */
export declare function submitWithBackpressure(srv: NativeDispatchServer, callId: number, op: () => number): Promise<number>;
/** `respond`, waiting for capacity when the response queue is full. */
export declare function respondCall(srv: NativeDispatchServer, callId: number, payload: Uint8Array, code?: number, message?: string): number | Promise<number>;
/** One stream frame, waiting for capacity when the response queue is full. */
export declare function sendFrame(srv: NativeDispatchServer, callId: number, payload: Uint8Array): number | Promise<number>;
/** The trailer, waiting for capacity when the response queue is full. */
export declare function finishCall(srv: NativeDispatchServer, callId: number, code?: number, message?: string): number | Promise<number>;
//# sourceMappingURL=dispatch-server.d.ts.map