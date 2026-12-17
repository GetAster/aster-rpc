import type { BlobsClient as NativeBlobsClient, BlobCustody as NativeCustody, BlobFetchOutcome, FetchReport } from '@aster-rpc/transport';
import type { BlobFormat, FetchStrategy } from './data-plane.js';
export interface BlobOperationOptions {
    signal?: AbortSignal;
}
export type BlobCustodyErrorKind = 'closed' | 'cancelled' | 'hash_mismatch' | 'unprotected_root' | 'native';
export declare class BlobCustodyError extends Error {
    readonly kind: BlobCustodyErrorKind;
    constructor(kind: BlobCustodyErrorKind, cause: unknown);
}
/** Temporary GC custody without persistent anonymous tags. Close seals admission, not accepted work. */
export declare class BlobCustody implements Disposable {
    private readonly native;
    /** @internal */ constructor(native: NativeCustody);
    protect(hash: string, format?: BlobFormat, options?: BlobOperationOptions): Promise<void>;
    addBytes(data: Uint8Array, format?: BlobFormat, options?: BlobOperationOptions): Promise<string>;
    /** Copy file bytes; never retain a mutable source reference. */
    addPath(path: string, format?: BlobFormat, options?: BlobOperationOptions): Promise<string>;
    /** Replace a named root held with exactly this format. Adds no fsync guarantee. */
    retain(hash: string, format: BlobFormat, tag: string, options?: BlobOperationOptions): Promise<void>;
    /** Read root bytes without interpreting HashSeq as a Collection. */
    read(hash: string, options?: BlobOperationOptions): Promise<Uint8Array>;
    /** Fetch to the store under custody; cancellation can wait for stalled native transfers. */
    downloadHashFrom(hash: string, providers: string[], format?: BlobFormat, strategy?: FetchStrategy, options?: BlobOperationOptions): Promise<FetchReport>;
    /**
     * Fetch many raw blobs under custody over one stream per provider attempt.
     * One outcome per hash, in request order: a `report`, or an `error` for a
     * hash no provider served (one failed hash does not reject the call).
     */
    downloadMany(hashes: string[], providers: string[], options?: BlobOperationOptions): Promise<BlobFetchOutcome[]>;
    close(): void;
    [Symbol.dispose](): void;
}
export type BlobsClient = Omit<NativeBlobsClient, 'custody' | 'addBytesVerified' | 'addPathVerified'> & {
    custody(): BlobCustody;
    addBytesVerified(data: Uint8Array, expectedHash: string, format: BlobFormat, tag: string, options?: BlobOperationOptions): Promise<string>;
    addPathVerified(path: string, expectedHash: string, format: BlobFormat, tag: string, options?: BlobOperationOptions): Promise<string>;
};
/** @internal Keep native methods bound to their NAPI receiver while adding cooperative host APIs. */
export declare function wrapBlobsClient(native: NativeBlobsClient): BlobsClient;
//# sourceMappingURL=blobs.d.ts.map