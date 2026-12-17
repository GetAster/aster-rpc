/**
 * Wire-level frame read/write.
 *
 * Spec reference: Aster-SPEC §6.1 (stream framing), §5.6 (compression)
 *
 * Frame layout (on a QUIC stream):
 *
 *     +----------+-------+----------+
 *     | Length   | Flags | Payload  |
 *     | 4 bytes  |1 byte | variable |
 *     | LE u32   |       |          |
 *     +----------+-------+----------+
 *
 * Frame encode/decode and zstd payload compression are Rust core
 * (`core/src/framing.rs`) via the NAPI addon -- one implementation for every
 * binding, on Node and Bun alike. The RPC paths no longer frame in JS: since
 * T4 the server is `aster::rpc::Server` and the client `RpcConnection`, so the
 * stream I/O helpers are gone. What is left is the pure codec, kept for
 * tooling and the conformance vectors.
 */
/** Bit 0 -- payload is zstd-compressed. */
export declare const COMPRESSED = 1;
/** Bit 1 -- trailing status frame. */
export declare const TRAILER = 2;
/** Bit 2 -- stream header (first frame). */
export declare const HEADER = 4;
/** Bit 3 -- Fory row schema frame. */
export declare const ROW_SCHEMA = 8;
/** Bit 4 -- per-call header in a session stream. */
export declare const CALL = 16;
/** Bit 5 -- cancel current call in a session stream. */
export declare const CANCEL = 32;
/** Bit 6 -- last request frame for this call on a multiplexed stream. */
export declare const END_STREAM = 64;
/** Raised when a framing violation is detected. */
export declare class FramingError extends Error {
    constructor(message: string);
}
/**
 * Encode a frame to raw wire bytes, payload unchanged. Use for envelope and
 * control frames; data frames go through {@link encodePayloadFrame}.
 *
 * @throws FramingError for an empty payload without TRAILER/CANCEL, or a
 *   frame larger than MAX_FRAME_SIZE.
 */
export declare function encodeFrame(payload: Uint8Array, flags?: number): Uint8Array;
/**
 * Encode a data frame, zstd-compressing the payload (and setting COMPRESSED)
 * when it is larger than `threshold` bytes (default 4096) and compression
 * actually shrinks it (Aster-SPEC §5.6).
 */
export declare function encodePayloadFrame(payload: Uint8Array, flags?: number, threshold?: number): Uint8Array;
/** Result of reading a frame: [payload, flags]. */
export type FrameResult = [payload: Uint8Array, flags: number];
/** Decode complete wire bytes into `[payload, flags]` (payload as sent). */
export declare function decodeFrame(wire: Uint8Array): FrameResult;
/**
 * The logical payload of a received frame: zstd-decompressed (refusing more
 * than 16 MiB of output) when `flags` carries COMPRESSED, else `payload`.
 */
export declare function payloadOf(payload: Uint8Array, flags: number): Uint8Array;
//# sourceMappingURL=framing.d.ts.map