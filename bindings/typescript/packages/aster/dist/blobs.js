import { loadNative } from './native.js';
export class BlobCustodyError extends Error {
    kind;
    constructor(kind, cause) {
        super(cause instanceof Error ? cause.message : String(cause), { cause });
        this.kind = kind;
        this.name = 'BlobCustodyError';
    }
}
function failure(error) {
    const message = error instanceof Error ? error.message : String(error);
    const kinds = { ASTER_BLOB_CLOSED: 'closed', ASTER_BLOB_CANCELLED: 'cancelled', ASTER_BLOB_HASH_MISMATCH: 'hash_mismatch', ASTER_BLOB_UNPROTECTED_ROOT: 'unprotected_root', ASTER_BLOB_ERROR: 'native' };
    const kind = kinds[message.split(':', 1)[0]];
    return kind ? new BlobCustodyError(kind, error) : error;
}
async function operation(options, work) {
    options?.signal?.throwIfAborted();
    const token = new (loadNative().BlobCancelToken)();
    const cancel = () => token.cancel();
    options?.signal?.addEventListener('abort', cancel, { once: true });
    try {
        // No Promise.race: native cleanup/commit owns the terminal outcome.
        return await work(token);
    }
    catch (error) {
        throw failure(error);
    }
    finally {
        options?.signal?.removeEventListener('abort', cancel);
    }
}
/** Temporary GC custody without persistent anonymous tags. Close seals admission, not accepted work. */
export class BlobCustody {
    native;
    /** @internal */ constructor(native) {
        this.native = native;
    }
    protect(hash, format = 'raw', options) {
        return operation(options, token => this.native.protect(hash, format, token));
    }
    addBytes(data, format = 'raw', options) {
        return operation(options, token => this.native.addBytes(Buffer.from(data), format, token));
    }
    /** Copy file bytes; never retain a mutable source reference. */
    addPath(path, format = 'raw', options) {
        return operation(options, token => this.native.addPath(path, format, token));
    }
    /** Replace a named root held with exactly this format. Adds no fsync guarantee. */
    retain(hash, format, tag, options) {
        return operation(options, token => this.native.retain(hash, format, tag, token));
    }
    /** Read root bytes without interpreting HashSeq as a Collection. */
    read(hash, options) {
        return operation(options, token => this.native.read(hash, token));
    }
    /** Fetch to the store under custody; cancellation can wait for stalled native transfers. */
    downloadHashFrom(hash, providers, format = 'raw', strategy = 'whole', options) {
        return operation(options, token => this.native.downloadHashFrom(hash, providers, format, strategy, token));
    }
    /**
     * Fetch many raw blobs under custody over one stream per provider attempt.
     * One outcome per hash, in request order: a `report`, or an `error` for a
     * hash no provider served (one failed hash does not reject the call).
     */
    downloadMany(hashes, providers, options) {
        return operation(options, token => this.native.downloadMany(hashes, providers, token));
    }
    close() { this.native.close(); }
    [Symbol.dispose]() { this.close(); }
}
/** @internal Keep native methods bound to their NAPI receiver while adding cooperative host APIs. */
export function wrapBlobsClient(native) {
    const methods = {
        custody: () => new BlobCustody(native.custody()),
        addBytesVerified: (data, expected, format, tag, options) => operation(options, token => native.addBytesVerified(Buffer.from(data), expected, format, tag, token)),
        addPathVerified: (path, expected, format, tag, options) => operation(options, token => native.addPathVerified(path, expected, format, tag, token)),
    };
    return new Proxy(native, { get(target, property) {
            if (Object.hasOwn(methods, property))
                return methods[property];
            const value = Reflect.get(target, property, target);
            return typeof value === 'function' ? value.bind(target) : value;
        } });
}
//# sourceMappingURL=blobs.js.map