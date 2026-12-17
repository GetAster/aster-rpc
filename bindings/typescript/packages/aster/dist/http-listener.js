import { Upcalls } from './upcalls.js';
/** Startup failed after binding and cleanup also failed. The listener remains owned for retry. */
export class HttpListenerStartError extends Error {
    listener;
    cleanupError;
    constructor(listener, cause, cleanupError) {
        super('listener startup failed and cleanup failed; close error.listener to retry', { cause });
        this.listener = listener;
        this.cleanupError = cleanupError;
        this.name = 'HttpListenerStartError';
    }
}
/** Owns a listener and, for authenticated mode, its private callback table. */
export class HttpListener {
    native;
    upcalls;
    uninstall;
    onClosed;
    closing;
    constructor(native, upcalls, uninstall, onClosed) {
        this.native = native;
        this.upcalls = upcalls;
        this.uninstall = uninstall;
        this.onClosed = onClosed;
    }
    /** @internal */
    static async start(server, options, authenticate, onClosed) {
        options.signal?.throwIfAborted();
        if (typeof authenticate !== 'function')
            throw new TypeError('an RPC authenticator is required');
        for (const [name, value] of Object.entries({ maxPendingAuth: options.maxPendingAuth, maxAuthPayloadBytes: options.maxAuthPayloadBytes })) {
            if (value !== undefined && (!Number.isInteger(value) || value < 0 || value > 0xffffffff)) {
                throw new RangeError(`${name} must be an integer between 0 and 4294967295`);
            }
        }
        const upcalls = new Upcalls();
        const uninstall = upcalls.serveRpcAuthenticator(authenticate);
        let listener;
        try {
            const native = await server.startHttp({
                ...options,
                certificatePem: Buffer.from(options.certificatePem),
                privateKeyPem: Buffer.from(options.privateKeyPem),
            }, upcalls.native);
            listener = new HttpListener(native, upcalls, uninstall, onClosed);
            options.signal?.throwIfAborted();
            return listener;
        }
        catch (error) {
            if (listener) {
                try {
                    await listener.close();
                }
                catch (cleanupError) {
                    throw new HttpListenerStartError(listener, error, cleanupError);
                }
            }
            else {
                uninstall();
                upcalls.close();
            }
            throw error;
        }
    }
    /** @internal Explicit anonymous mode; no authentication callback table is allocated. */
    static async startPublic(server, options, onClosed) {
        options.signal?.throwIfAborted();
        if ((options.maxPendingAuth ?? 0) !== 0 || (options.maxAuthPayloadBytes ?? 0) !== 0) {
            throw new RangeError('public listeners do not accept authentication limits');
        }
        let listener;
        try {
            const native = await server.startPublicHttp({ ...options,
                certificatePem: Buffer.from(options.certificatePem), privateKeyPem: Buffer.from(options.privateKeyPem) });
            listener = new HttpListener(native, undefined, () => { }, onClosed);
            options.signal?.throwIfAborted();
            return listener;
        }
        catch (error) {
            if (listener) {
                try {
                    await listener.close();
                }
                catch (cleanupError) {
                    throw new HttpListenerStartError(listener, error, cleanupError);
                }
            }
            throw error;
        }
    }
    get tcpAddr() { return this.native.tcpAddr; }
    get quicAddr() { return this.native.quicAddr ?? null; }
    /** Application grace in ms. QUIC protocol/socket drain can extend beyond it. */
    stop(graceMs = 0) {
        if (!Number.isFinite(graceMs) || graceMs < 0 || graceMs > 0xffffffff) {
            return Promise.reject(new RangeError('graceMs must be between 0 and 4294967295'));
        }
        if (!this.closing) {
            this.closing = this.native.stop(graceMs).then(() => {
                this.uninstall();
                this.upcalls?.close();
                this.onClosed?.(this);
                this.onClosed = undefined;
            }).catch((error) => { this.closing = undefined; throw error; });
        }
        return this.closing;
    }
    close() { return this.stop(0); }
    [Symbol.asyncDispose]() { return this.close(); }
}
//# sourceMappingURL=http-listener.js.map