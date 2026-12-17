import { loadNative } from './native.js';
import { Upcalls } from './upcalls.js';
async function operation(options, work) {
    options?.signal?.throwIfAborted();
    const token = new (loadNative().RawWtCancel)();
    const cancel = () => token.cancel();
    options?.signal?.addEventListener('abort', cancel, { once: true });
    try {
        return await work(token);
    }
    finally {
        options?.signal?.removeEventListener('abort', cancel);
    }
}
function uint32(value, name) {
    if (!Number.isInteger(value) || value < 0 || value > 0xffffffff)
        throw new RangeError(`${name} must be a uint32`);
    return value;
}
function config(options) {
    for (const key of ['maxSessions', 'maxStreams', 'maxDatagrams', 'maxDatagramBytes', 'maxReadBytes']) {
        const value = options[key];
        if (value !== undefined && (uint32(value, key) === 0))
            throw new RangeError(`${key} must be positive`);
    }
    return { ...options, certificatePem: Buffer.from(options.certificatePem), privateKeyPem: Buffer.from(options.privateKeyPem) };
}
/** Raw media endpoint, separate from framed RPC. Admission authenticates CONNECT before upgrade. */
export class WebTransportListener {
    native;
    upcalls;
    uninstall;
    closing;
    constructor(native, upcalls, uninstall) {
        this.native = native;
        this.upcalls = upcalls;
        this.uninstall = uninstall;
    }
    static async start(options, authenticate) {
        options.signal?.throwIfAborted();
        if (typeof authenticate !== 'function')
            throw new TypeError('authenticator is required');
        const nativeOptions = config(options);
        const upcalls = new Upcalls();
        const uninstall = upcalls.serveRpcAuthenticator(authenticate);
        let listener;
        try {
            listener = new WebTransportListener(await loadNative().rawWtStart(nativeOptions, upcalls.native), upcalls, uninstall);
            options.signal?.throwIfAborted();
            return listener;
        }
        catch (error) {
            if (listener)
                await listener.close();
            else {
                uninstall();
                upcalls.close();
            }
            throw error;
        }
    }
    static async startPublic(options) {
        options.signal?.throwIfAborted();
        const listener = new WebTransportListener(await loadNative().rawWtStart(config(options)));
        try {
            options.signal?.throwIfAborted();
            return listener;
        }
        catch (error) {
            await listener.close();
            throw error;
        }
    }
    get tcpAddr() { return this.native.tcpAddr; }
    get quicAddr() { return this.native.quicAddr; }
    async accept(options) {
        return new WebTransportSession(await operation(options, token => this.native.accept(token)));
    }
    stop(graceMs = 0) {
        uint32(graceMs, 'graceMs');
        return this.closing ??= this.native.stop(graceMs).then(() => { this.uninstall?.(); this.upcalls?.close(); })
            .catch(error => { this.closing = undefined; throw error; });
    }
    close() { return this.stop(); }
    [Symbol.asyncDispose]() { return this.close(); }
}
/** Owns a session. close() closes the entire underlying QUIC connection. */
export class WebTransportSession {
    native;
    /** @internal */ constructor(native) {
        this.native = native;
    }
    info() { return JSON.parse(this.native.info()); }
    stats() { return JSON.parse(this.native.stats()); }
    /** Exact integer JSON, available without IEEE-754 conversion. */
    statsJson() { return this.native.stats(); }
    get maxDatagramSize() { return this.native.maxDatagramSize() ?? null; }
    sendDatagram(data) { this.native.sendDatagram(Buffer.from(data.buffer, data.byteOffset, data.byteLength)); }
    receiveDatagram(options) { return operation(options, token => this.native.receiveDatagram(token)); }
    async acceptBi(options) { return new WebTransportStream(await operation(options, token => this.native.acceptBi(token))); }
    async acceptUni(options) { return new WebTransportStream(await operation(options, token => this.native.acceptUni(token))); }
    async openBi(options) { return new WebTransportStream(await operation(options, token => this.native.openBi(token))); }
    async openUni(options) { return new WebTransportStream(await operation(options, token => this.native.openUni(token))); }
    close(code = 0, reason = new Uint8Array()) { this.native.close(uint32(code, 'code'), Buffer.from(reason)); }
    async closed(options) { return JSON.parse(await operation(options, token => this.native.closed(token))); }
    [Symbol.dispose]() { this.close(); }
}
/** Keep alive after FIN until transportAcked or explicit reset. Releasing it aborts unfinished directions. */
export class WebTransportStream {
    native;
    /** @internal */ constructor(native) {
        this.native = native;
    }
    info() { return JSON.parse(this.native.info()); }
    /** Empty bytes are EOF. Reads preserve unread data when cancelled. */
    read(maximum = 65536, options) { return operation(options, token => this.native.read(uint32(maximum, 'maximum'), token)); }
    /** Cancellation after writing starts resets the send direction; a prefix may have reached the peer. */
    write(data, options) { return operation(options, token => this.native.write(Buffer.from(data.buffer, data.byteOffset, data.byteLength), token)); }
    finish(options) { return operation(options, token => this.native.finish(token)); }
    reset(code = 0) { return this.native.reset(uint32(code, 'code')); }
    stop(code = 0) { return this.native.stop(uint32(code, 'code')); }
    setPriority(priority) {
        if (!Number.isInteger(priority) || priority < -2147483648 || priority > 2147483647)
            throw new RangeError('priority must be an int32');
        return this.native.setPriority(priority);
    }
    async priority() { return await this.native.priority() ?? null; }
    /** Delivery to peer transport, not application receipt. False means reset/loss. */
    transportAcked(options) { return operation(options, token => this.native.transportAcked(token)); }
    async close() { const info = this.info(); if (info.has_send)
        await this.reset(); if (info.has_receive)
        await this.stop(); }
    [Symbol.asyncDispose]() { return this.close(); }
}
//# sourceMappingURL=webtransport.js.map