/**
 * Shared types and enums for the Aster RPC framework.
 */
/**
 * Serialization mode for Fory codec.
 * @group Serialization
 */
export declare const SerializationMode: {
    /** Cross-language (Fory XLANG). Default and recommended. */
    readonly XLANG: 0;
    /** Language-native. Only for LocalTransport (same trust domain). */
    readonly NATIVE: 1;
    /** Row-oriented. For random-access reads. Reserved. */
    readonly ROW: 2;
};
export type SerializationMode = (typeof SerializationMode)[keyof typeof SerializationMode];
/** RPC streaming pattern. */
export declare const RpcPattern: {
    readonly UNARY: "unary";
    readonly SERVER_STREAM: "server_stream";
    readonly CLIENT_STREAM: "client_stream";
    readonly BIDI_STREAM: "bidi_stream";
};
export type RpcPattern = (typeof RpcPattern)[keyof typeof RpcPattern];
/** Service dispatch scope.
 *
 *  - SHARED:  one service instance shared by all callers, fresh QUIC stream
 *             per RPC call. The default for stateless services.
 *  - SESSION: one service instance per client connection, all calls for that
 *             instance multiplexed onto a single bidirectional QUIC stream.
 *             Use this when the service needs per-peer state. The decorator
 *             still accepts the legacy alias `'stream'` on input.
 */
export declare const RpcScope: {
    readonly SHARED: "shared";
    readonly SESSION: "session";
};
export type RpcScope = (typeof RpcScope)[keyof typeof RpcScope];
/**
 * Exponential backoff configuration.
 * @group Serialization
 */
export interface ExponentialBackoff {
    initialMs: number;
    maxMs: number;
    multiplier: number;
    jitter: number;
}
/** Default backoff: 100ms initial, 30s max, 2x multiplier, 10% jitter. */
export declare const DEFAULT_BACKOFF: ExponentialBackoff;
/** The ALPN protocol identifier for Aster RPC. */
export declare const RPC_ALPN: Uint8Array<ArrayBuffer>;
//# sourceMappingURL=types.d.ts.map