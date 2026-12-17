/** An entry exists, but its content is not yet complete locally. */
export class ContentPending extends Error {
    code = 'ContentPending';
    hash;
    contentLen;
    bytesLocal;
    status;
    constructor(progress) {
        super(`content pending: ${progress.hash} (${progress.bytesLocal}/${progress.contentLen} bytes, ${progress.status})`);
        this.name = 'ContentPending';
        this.hash = progress.hash;
        this.contentLen = progress.contentLen;
        this.bytesLocal = progress.bytesLocal;
        this.status = progress.status;
    }
}
const installed = new WeakSet();
/** Restore the structured Rust error across NAPI's Error transport. */
export function installContentPending(addon) {
    const prototype = addon.DocHandle?.prototype;
    if (!prototype || installed.has(prototype))
        return;
    installed.add(prototype);
    const getExact = prototype.getExact;
    prototype.getExact = async function (...args) {
        try {
            return await getExact.apply(this, args);
        }
        catch (error) {
            if (isContentPending(error))
                throw new ContentPending(error);
            throw error;
        }
    };
}
function isContentPending(value) {
    if (!(value instanceof Error))
        return false;
    const error = value;
    return error.code === 'ContentPending' && typeof error.hash === 'string'
        && typeof error.contentLen === 'number' && typeof error.bytesLocal === 'number'
        && ['queued', 'downloading', 'no_provider'].includes(error.status);
}
//# sourceMappingURL=content-pending.js.map