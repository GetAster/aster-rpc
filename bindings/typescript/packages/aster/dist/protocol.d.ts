/**
 * RPC envelope types and their wire codec.
 *
 * Spec reference: Aster-SPEC §6.2 (StreamHeader), §6.4 (RpcStatus),
 * §6.9 (AEv1 envelope format).
 *
 * The envelope is **not** Fory-encoded. `StreamHeader`, `CallHeader` and
 * `RpcStatus` use the fixed AEv1 format implemented once in Rust core
 * (`core/src/envelope.rs`); the functions below call it through the NAPI
 * addon, so TypeScript, Python, Rust and the FFI bindings produce the same
 * bytes. Only call payloads go through Fory.
 */
/** First frame on every QUIC stream (HEADER flag). */
export declare class StreamHeader {
    service: string;
    method: string;
    version: number;
    callId: number;
    deadline: number;
    serializationMode: number;
    metadataKeys: string[];
    metadataValues: string[];
    /**
     * Session identifier (multiplexed streams, spec §6). 0 = stateless
     * SHARED pool stream; non-zero = stream belongs to the session with
     * this id on this (peer, connection).
     */
    sessionId: number;
    constructor(init?: Partial<StreamHeader>);
}
/** Per-call header within a session stream (CALL flag). */
export declare class CallHeader {
    method: string;
    callId: number;
    deadline: number;
    metadataKeys: string[];
    metadataValues: string[];
    constructor(init?: Partial<CallHeader>);
}
/** Trailing status frame (TRAILER flag). */
export declare class RpcStatus {
    code: number;
    message: string;
    detailKeys: string[];
    detailValues: string[];
    constructor(init?: Partial<RpcStatus>);
    /** Convert detail arrays to a key-value record. */
    get details(): Record<string, string>;
}
/** Encode a {@link StreamHeader} to AEv1 bytes (payload of a HEADER frame). */
export declare function encodeStreamHeader(h: Partial<StreamHeader>): Uint8Array;
/** Decode AEv1 bytes to a {@link StreamHeader}. Throws on malformed input. */
export declare function decodeStreamHeader(data: Uint8Array): StreamHeader;
/** Encode a {@link CallHeader} to AEv1 bytes (payload of a CALL frame). */
export declare function encodeCallHeader(h: Partial<CallHeader>): Uint8Array;
/** Decode AEv1 bytes to a {@link CallHeader}. Throws on malformed input. */
export declare function decodeCallHeader(data: Uint8Array): CallHeader;
/** Encode an {@link RpcStatus} to AEv1 bytes (payload of a TRAILER frame). */
export declare function encodeRpcStatus(s: Partial<RpcStatus>): Uint8Array;
/** Decode AEv1 bytes to an {@link RpcStatus}. Throws on malformed input. */
export declare function decodeRpcStatus(data: Uint8Array): RpcStatus;
//# sourceMappingURL=protocol.d.ts.map