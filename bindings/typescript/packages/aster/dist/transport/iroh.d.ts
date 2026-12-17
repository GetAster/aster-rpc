/**
 * IrohTransport -- the client over a real `aster/1` QUIC connection.
 *
 * A thin layer over the native `RpcConnection` (`aster::rpc::RpcConnection`,
 * design `261003_dynamic-dispatch-design.md` §3): Rust builds the header, frames,
 * compresses, pools unary streams, enforces the deadline and decodes the
 * trailer. This class only encodes/decodes payloads with the codec, maps a
 * failed call to an `RpcError`, and wires `AbortSignal`s to cancellation.
 *
 * Requires the NAPI-RS addon (`@aster-rpc/transport`).
 */
import type { IrohConnection, RpcConnection as NativeRpcConnection } from '@aster-rpc/transport';
import type { Codec } from '../codec.js';
import { RpcError } from '../status.js';
import type { AsterTransport, BidiChannel, CallOptions } from './base.js';
import type { ConnectConfig } from '../config.js';
/** Native call failure → `RpcError`; anything else as before T4. */
export declare function mapTransportError(e: unknown): RpcError;
/** @internal Notice every token `connection` sends on behalf of a user. */
export declare function setOnBehalfOfNotice(connection: object, notice: ((token: string) => void) | undefined): void;
/**
 * Transport over one `aster/1` connection (`IrohConnection`).
 */
export declare class IrohTransport implements AsterTransport {
    /**
     * The connection (a transport built on a selecting channel has none, and
     * a closed-over placeholder stands in).
     */
    readonly conn: IrohConnection;
    readonly codec: Codec;
    /** Session id stamped on every call (0 = shared). */
    readonly sessionId: number;
    private readonly rpc;
    constructor(connection: IrohConnection | object, codec?: Codec, options?: {
        sessionId?: number;
        rpc?: NativeRpcConnection;
        /**
         * The `[connect]` call policy (`deadline_ms`, `retry`, `breaker`) for
         * this connection's channel. Build one transport per connection: the
         * breaker's state lives in the channel. Unset: the one-node defaults.
         */
        connect?: ConnectConfig;
    });
    /**
     * A transport over a native channel (`AsterClient.channel()`): one
     * connection, or `[connect]` peer selection choosing a node per call.
     * Closing it does not close a connection (the client owns them).
     */
    static forChannel(channel: NativeRpcConnection, codec?: Codec): IrohTransport;
    /** The native pooled client this transport calls through. */
    get native(): NativeRpcConnection;
    /**
     * Resolve `coordination:` holder authorities through `reads` (this
     * process's own coordination client, `client.reads()`) instead of a
     * client built from each target's `holder_seeds` (Rust
     * `Selection::use_coordination_reads`). Throws on a transport over one
     * connection.
     */
    useCoordinationReads(reads: {
        native: unknown;
    }): void;
    /**
     * A transport on the same connection pinned to a session: a fresh id from
     * the connection's shared counter (or `sessionId`). Calls on a
     * session-scoped service through it reach one server-side instance.
     */
    openSession(sessionId?: number): IrohTransport;
    /** Set by `closeSession`: later calls fail locally with NOT_FOUND. */
    private sessionClosed;
    private assertSessionOpen;
    /**
     * End this transport's session on the server and release its pooled
     * stream. Idempotent. Rejects with `PERMISSION_DENIED` for another
     * principal's session, `UNAVAILABLE` when the server cannot be reached
     * within a few seconds; the stream is released either way. Throws on a
     * shared (session 0) transport. Calls on this transport afterwards fail
     * locally with NOT_FOUND, without touching the wire.
     */
    closeSession(): Promise<void>;
    unary(service: string, method: string, request: unknown, opts?: CallOptions): Promise<unknown>;
    serverStream(service: string, method: string, request: unknown, opts?: CallOptions): AsyncIterable<unknown>;
    clientStream(service: string, method: string, requests: AsyncIterable<unknown>, opts?: CallOptions): Promise<unknown>;
    bidiStream(service: string, method: string, opts?: CallOptions): BidiChannel;
    close(): Promise<void>;
}
//# sourceMappingURL=iroh.d.ts.map