/**
 * Shared types and enums for the Aster RPC framework.
 */
/**
 * Serialization mode for Fory codec.
 * @group Serialization
 */
export const SerializationMode = {
    /** Cross-language (Fory XLANG). Default and recommended. */
    XLANG: 0,
    /** Language-native. Only for LocalTransport (same trust domain). */
    NATIVE: 1,
    /** Row-oriented. For random-access reads. Reserved. */
    ROW: 2,
    // JSON (3) is retired across all bindings (Aster-SPEC §5.1).
};
/** RPC streaming pattern. */
export const RpcPattern = {
    UNARY: 'unary',
    SERVER_STREAM: 'server_stream',
    CLIENT_STREAM: 'client_stream',
    BIDI_STREAM: 'bidi_stream',
};
/** Service dispatch scope.
 *
 *  - SHARED:  one service instance shared by all callers, fresh QUIC stream
 *             per RPC call. The default for stateless services.
 *  - SESSION: one service instance per client connection, all calls for that
 *             instance multiplexed onto a single bidirectional QUIC stream.
 *             Use this when the service needs per-peer state. The decorator
 *             still accepts the legacy alias `'stream'` on input.
 */
export const RpcScope = {
    SHARED: 'shared',
    SESSION: 'session',
};
/** Default backoff: 100ms initial, 30s max, 2x multiplier, 10% jitter. */
export const DEFAULT_BACKOFF = {
    initialMs: 100,
    maxMs: 30_000,
    multiplier: 2.0,
    jitter: 0.1,
};
/** The ALPN protocol identifier for Aster RPC. */
export const RPC_ALPN = new TextEncoder().encode('aster/1');
//# sourceMappingURL=types.js.map