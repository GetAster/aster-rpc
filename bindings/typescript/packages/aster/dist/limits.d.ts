/**
 * Security limits for the Aster RPC framework.
 *
 * All size caps, entry limits, and validation constants live here.
 * Import from this module -- never hardcode limits elsewhere.
 *
 * Spec reference: 260401_Aster-SPEC.md S-Security, 260401_Aster-ContractIdentity.md S11.4.4.1
 */
/** Maximum wire frame size in bytes (16 MiB). Spec S4.3. */
export declare const MAX_FRAME_SIZE: number;
/** Maximum decompressed payload size (16 MiB). Prevents zstd decompression bombs. */
export declare const MAX_DECOMPRESSED_SIZE: number;
/** Default timeout for reading a frame from a QUIC stream (seconds). */
export declare const DEFAULT_FRAME_READ_TIMEOUT_S = 30;
/** Server-side upper bound on handler execution time (5 minutes).
 *  Applied regardless of client deadline. If the client sends no deadline
 *  (deadline=0), this is used as the default. If the client sends
 *  a deadline further in the future, it is clamped to this value. */
export declare const MAX_HANDLER_TIMEOUT_S = 300;
/** Maximum number of items in a client-stream or bidi-stream before
 *  the server stops accepting. Prevents memory exhaustion from a
 *  malicious client sending millions of tiny frames. */
export declare const MAX_CLIENT_STREAM_ITEMS = 100000;
/** Maximum number of key-value pairs in StreamHeader/CallHeader metadata. */
export declare const MAX_METADATA_ENTRIES = 64;
/** Maximum total size of all metadata keys + values in bytes. */
export declare const MAX_METADATA_TOTAL_BYTES = 8192;
/** Maximum length of a single metadata key. */
export declare const MAX_METADATA_KEY_LEN = 256;
/** Maximum length of a single metadata value. */
export declare const MAX_METADATA_VALUE_LEN = 4096;
/** Maximum length of the RpcStatus message string. */
export declare const MAX_STATUS_MESSAGE_LEN = 4096;
/** Maximum number of detail key-value pairs in an RpcStatus. */
export declare const MAX_STATUS_DETAIL_ENTRIES = 32;
/** Maximum number of channels per ServiceSummary. */
export declare const MAX_CHANNELS_PER_SERVICE = 100;
/** Expected hex string lengths for credential/identity fields. */
export declare const HEX_FIELD_LENGTHS: Record<string, number>;
/** Maximum number of entries in a contract collection index. */
export declare const MAX_COLLECTION_INDEX_ENTRIES = 10000;
/** Maximum length of a collection entry name. */
export declare const MAX_COLLECTION_ENTRY_NAME_LEN = 256;
/** Maximum number of entries in a registry ACL list. */
export declare const MAX_ACL_LIST_SIZE = 10000;
/** Maximum number of methods in a ContractManifest. */
export declare const MAX_MANIFEST_METHODS = 10000;
/** Maximum number of fields per method in a ContractManifest. */
export declare const MAX_MANIFEST_FIELDS_PER_METHOD = 1000;
/** Maximum number of type hashes in a ContractManifest. */
export declare const MAX_MANIFEST_TYPE_HASHES = 100000;
/** Maximum gossip message payload before JSON parsing. */
export declare const MAX_GOSSIP_PAYLOAD_SIZE: number;
/** Maximum nesting depth for JSON deserialization from untrusted sources. */
export declare const MAX_JSON_DEPTH = 50;
/** Maximum length of a service name. */
export declare const MAX_SERVICE_NAME_LEN = 256;
/** Maximum length of a method name. */
export declare const MAX_METHOD_NAME_LEN = 256;
/** Raised when a security limit is exceeded. Maps to RESOURCE_EXHAUSTED. */
export declare class LimitExceeded extends Error {
    readonly field: string;
    readonly limit: number;
    readonly actual: number | undefined;
    constructor(field: string, limit: number, actual?: number);
}
/** Validate that a hex-encoded field has the expected length. */
export declare function validateHexField(name: string, value: string): void;
/** Validate metadata key-value pairs against limits. */
export declare function validateMetadata(keys: string[], values: string[]): void;
/** Truncate an RpcStatus message to the maximum allowed length. */
export declare function validateStatusMessage(message: string): string;
//# sourceMappingURL=limits.d.ts.map