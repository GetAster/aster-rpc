/**
 * IrohTransport -- the client over a real `aster/1` QUIC connection.
 *
 * A thin layer over the native `RpcConnection` (`aster::rpc::RpcConnection`,
 * design `261003_dynamic-dispatch-design.md` §3): Rust builds the header, frames,
 * compresses, pools unary streams, enforces the deadline and decodes the
 * trailer. This class only encodes/decodes payloads with the codec, maps a
 * failed call to an `RpcError`, and wires `AbortSignal`s to cancellation.
 *
 * Requires the NAPI-RS addon (`@aster-rpc/transport`).
 */
import { traceMetadata } from '../tracing.js';
import { createXlangCodec } from '../xlang.js';
import { StatusCode, RpcError } from '../status.js';
import { loadNative } from '../native.js';
/** The message prefix of a native call failure (JSON status follows). */
const STATUS_PREFIX = 'aster-rpc-status:';
/** Native call failure → `RpcError`; anything else as before T4. */
export function mapTransportError(e) {
    if (e instanceof RpcError)
        return e;
    const msg = e instanceof Error ? e.message : String(e);
    const at = msg.indexOf(STATUS_PREFIX);
    if (at >= 0) {
        try {
            const st = JSON.parse(msg.slice(at + STATUS_PREFIX.length));
            const details = st.details && Object.keys(st.details).length ? st.details : undefined;
            return RpcError.fromStatus(st.code, st.message, details);
        }
        catch {
            /* fall through */
        }
    }
    const lower = msg.toLowerCase();
    if (['reset', 'connection closed', 'connection lost'].some((kw) => lower.includes(kw))) {
        return new RpcError(StatusCode.UNAVAILABLE, `stream reset: ${msg}`);
    }
    return new RpcError(StatusCode.UNKNOWN, msg);
}
/** The call metadata entry carrying a user's JWT (Rust `ON_BEHALF_OF_METADATA`). */
const ON_BEHALF_OF_METADATA = 'aster-on-behalf-of';
/**
 * Per connection: what to tell about each token sent `onBehalfOf` (the
 * client's issuer-key publisher refreshes an issuer whose `kid` it has not
 * published). Set by `AsterClientWrapper` when it runs a publisher.
 */
const _onBehalfOfNotice = new WeakMap();
/** @internal Notice every token `connection` sends on behalf of a user. */
export function setOnBehalfOfNotice(connection, notice) {
    if (notice)
        _onBehalfOfNotice.set(connection, notice);
    else
        _onBehalfOfNotice.delete(connection);
}
function metadataList(opts, connection) {
    // The current trace context rides along as `traceparent` / `baggage`
    // (Rust parents the client span on it); explicit metadata wins.
    const merged = { ...traceMetadata(), ...opts?.metadata };
    const token = opts?.onBehalfOf;
    if (token) {
        merged[ON_BEHALF_OF_METADATA] = token;
        try {
            _onBehalfOfNotice.get(connection)?.(token);
        }
        catch { /* a notice never fails the call */ }
    }
    let out;
    for (const k in merged) {
        (out ??= []).push(k, String(merged[k]));
    }
    return out;
}
/** The peer-selection arguments of a native call: selector and report. */
function selection(opts) {
    return [opts?.select, nativeReport(opts?.report)];
}
function nativeReport(report) {
    return report?.native;
}
function deadlineMs(opts) {
    const s = opts?.deadlineSecs;
    return s && s > 0 ? s * 1000 : 0;
}
function cancelledError() {
    return RpcError.fromStatus(StatusCode.CANCELLED, 'call cancelled');
}
/** The native `RpcConnection` for `connection` (one per connection). */
const _rpcByConn = new WeakMap();
function rpcOf(connection) {
    let rpc = _rpcByConn.get(connection);
    if (!rpc) {
        rpc = new (loadNative().RpcConnection)(connection);
        _rpcByConn.set(connection, rpc);
    }
    return rpc;
}
/** Queued and in-flight request item ceiling (including zero-byte items). */
const MAX_PENDING_REQUESTS = 1024;
/** Pause at 8 MiB, allowing the just-encoded legal 16 MiB frame: at most 24 MiB. */
const MAX_RETAINED_REQUEST_BYTES = 8 * 1024 * 1024;
/**
 * Writes a request stream with at most one native write in flight; requests
 * produced meanwhile go out together in the next write (`sendMany`).
 */
class RequestPump {
    call;
    pending = [];
    inflight = null;
    pendingBytes = 0;
    retainedBytes = 0;
    retainedItems = 0;
    wakeStopped;
    stopSignal = new Promise((resolve) => { this.wakeStopped = resolve; });
    error = undefined;
    stopped = false;
    constructor(call) {
        this.call = call;
    }
    async push(payload) {
        if (this.stopped)
            return;
        if (this.error !== undefined)
            throw this.error;
        this.pending.push(payload);
        this.pendingBytes += payload.byteLength;
        this.retainedBytes += payload.byteLength;
        this.retainedItems++;
        // Assign the promise before run starts: even a synchronous native validation
        // throw must leave finally's null state intact, rather than a settled write
        // promise that flush would await forever.
        if (!this.inflight)
            this.inflight = Promise.resolve().then(() => this.run());
        if (this.retainedItems >= MAX_PENDING_REQUESTS || this.retainedBytes >= MAX_RETAINED_REQUEST_BYTES) {
            // Only one producer calls push. Pause before it advances/encodes another item;
            // account for the native batch as well as requests waiting behind it.
            await Promise.race([this.inflight, this.stopSignal]);
            if (!this.stopped && this.error !== undefined)
                throw this.error;
        }
    }
    async run() {
        try {
            while (!this.stopped && this.pending.length) {
                const batch = this.pending;
                const bytes = this.pendingBytes;
                this.pending = [];
                this.pendingBytes = 0;
                try {
                    if (batch.length === 1)
                        await this.call.send(batch[0]);
                    else
                        await this.call.sendMany(batch, false);
                }
                finally {
                    this.retainedBytes -= bytes;
                    this.retainedItems -= batch.length;
                }
            }
        }
        catch (e) {
            this.error = e;
            this.clearPending();
        }
        finally {
            this.inflight = null;
        }
    }
    clearPending() {
        this.retainedBytes -= this.pendingBytes;
        this.retainedItems -= this.pending.length;
        this.pending = [];
        this.pendingBytes = 0;
    }
    stop() {
        this.stopped = true;
        this.clearPending();
        this.wakeStopped();
    }
    async flush() {
        while (this.inflight && !this.stopped)
            await Promise.race([this.inflight, this.stopSignal]);
        if (this.error !== undefined)
            throw this.error;
    }
}
/**
 * Transport over one `aster/1` connection (`IrohConnection`).
 */
export class IrohTransport {
    /**
     * The connection (a transport built on a selecting channel has none, and
     * a closed-over placeholder stands in).
     */
    conn;
    codec;
    /** Session id stamped on every call (0 = shared). */
    sessionId;
    rpc;
    constructor(connection, codec, options) {
        this.conn = connection;
        this.codec = codec ?? createXlangCodec();
        this.sessionId = options?.sessionId ?? 0;
        this.rpc = options?.rpc
            ?? (options?.connect
                ? new (loadNative().RpcConnection)(connection, options.connect)
                : rpcOf(connection));
    }
    /**
     * A transport over a native channel (`AsterClient.channel()`): one
     * connection, or `[connect]` peer selection choosing a node per call.
     * Closing it does not close a connection (the client owns them).
     */
    static forChannel(channel, codec) {
        const placeholder = { close() { } };
        return new IrohTransport(placeholder, codec, { rpc: channel });
    }
    /** The native pooled client this transport calls through. */
    get native() {
        return this.rpc;
    }
    /**
     * Resolve `coordination:` holder authorities through `reads` (this
     * process's own coordination client, `client.reads()`) instead of a
     * client built from each target's `holder_seeds` (Rust
     * `Selection::use_coordination_reads`). Throws on a transport over one
     * connection.
     */
    useCoordinationReads(reads) {
        this.rpc.useCoordinationReads(reads.native);
    }
    /**
     * A transport on the same connection pinned to a session: a fresh id from
     * the connection's shared counter (or `sessionId`). Calls on a
     * session-scoped service through it reach one server-side instance.
     */
    openSession(sessionId) {
        return new IrohTransport(this.conn, this.codec, {
            sessionId: sessionId ?? this.rpc.nextSessionId(),
            rpc: this.rpc,
        });
    }
    /** Set by `closeSession`: later calls fail locally with NOT_FOUND. */
    sessionClosed = false;
    assertSessionOpen() {
        if (this.sessionClosed) {
            throw new RpcError(StatusCode.NOT_FOUND, `session ${this.sessionId} is closed`);
        }
    }
    /**
     * End this transport's session on the server and release its pooled
     * stream. Idempotent. Rejects with `PERMISSION_DENIED` for another
     * principal's session, `UNAVAILABLE` when the server cannot be reached
     * within a few seconds; the stream is released either way. Throws on a
     * shared (session 0) transport. Calls on this transport afterwards fail
     * locally with NOT_FOUND, without touching the wire.
     */
    async closeSession() {
        if (this.sessionId === 0) {
            throw new RpcError(StatusCode.FAILED_PRECONDITION, 'closeSession: this transport has no session');
        }
        this.sessionClosed = true;
        try {
            await this.rpc.closeSession(this.sessionId);
        }
        catch (e) {
            throw mapTransportError(e);
        }
    }
    async unary(service, method, request, opts) {
        this.assertSessionOpen();
        const payload = this.codec.encode(request, opts?.hintType);
        const signal = opts?.signal;
        let token;
        let onAbort;
        if (signal) {
            if (signal.aborted)
                throw cancelledError();
            token = new (loadNative().CancelToken)();
            const t = token;
            onAbort = () => t.cancel();
            signal.addEventListener('abort', onAbort, { once: true });
        }
        let response;
        try {
            response = await this.rpc.unary(service, method, opts?.version ?? 1, opts?.sessionId ?? this.sessionId, deadlineMs(opts), metadataList(opts, this.conn), opts?.serializationMode, opts?.callId, payload, token, ...selection(opts), opts?.idempotent);
        }
        catch (e) {
            throw mapTransportError(e);
        }
        finally {
            if (onAbort)
                signal.removeEventListener('abort', onAbort);
        }
        // An OK call with no response frame (the handler returned nothing).
        if (response.byteLength === 0)
            return undefined;
        return this.codec.decode(response);
    }
    async *serverStream(service, method, request, opts) {
        this.assertSessionOpen();
        const payload = this.codec.encode(request, opts?.hintType);
        const signal = opts?.signal;
        if (signal?.aborted)
            throw cancelledError();
        let call;
        try {
            call = await this.rpc.serverStream(service, method, opts?.version ?? 1, opts?.sessionId ?? this.sessionId, deadlineMs(opts), metadataList(opts, this.conn), opts?.serializationMode, opts?.callId, payload, ...selection(opts), opts?.idempotent);
        }
        catch (e) {
            throw mapTransportError(e);
        }
        // The signal may have fired while the native call was opening.
        if (signal?.aborted) {
            void call.cancel();
            throw cancelledError();
        }
        const onAbort = () => void call.cancel();
        signal?.addEventListener('abort', onAbort, { once: true });
        let done = false;
        try {
            while (true) {
                let item;
                try {
                    item = await call.next();
                }
                catch (e) {
                    done = true;
                    throw mapTransportError(e);
                }
                if (item === null) {
                    done = true;
                    return;
                }
                yield this.codec.decode(item);
            }
        }
        finally {
            signal?.removeEventListener('abort', onAbort);
            // The consumer stopped early (break / throw): cancel the call.
            if (!done)
                void call.cancel();
        }
    }
    async clientStream(service, method, requests, opts) {
        this.assertSessionOpen();
        const signal = opts?.signal;
        if (signal?.aborted)
            throw cancelledError();
        let call;
        try {
            call = await this.rpc.clientStream(service, method, opts?.version ?? 1, opts?.sessionId ?? this.sessionId, deadlineMs(opts), metadataList(opts, this.conn), opts?.serializationMode, opts?.callId, ...selection(opts), opts?.idempotent);
        }
        catch (e) {
            throw mapTransportError(e);
        }
        // The signal may have fired while the native call was opening.
        if (signal?.aborted) {
            void call.cancel();
            throw cancelledError();
        }
        const onAbort = () => void call.cancel();
        signal?.addEventListener('abort', onAbort, { once: true });
        const pump = new RequestPump(call);
        let terminal = false;
        let sourceClosed = false;
        let iterator;
        // Neither a pending next() nor an uncooperative return() may delay the RPC.
        const closeRequests = () => {
            terminal = true;
            pump.stop();
            if (sourceClosed)
                return;
            sourceClosed = true;
            try {
                void Promise.resolve(iterator?.return?.()).catch(() => { });
            }
            catch { /* Best-effort source cleanup. */ }
        };
        const response = Promise.resolve().then(() => call.response()).then((out) => { closeRequests(); return out; }, (error) => { closeRequests(); throw mapTransportError(error); });
        const producing = (async () => {
            let writing = false;
            try {
                const asyncIterator = requests[Symbol.asyncIterator]?.();
                iterator = asyncIterator ?? requests[Symbol.iterator]();
                while (!terminal) {
                    const item = await iterator.next();
                    if (terminal)
                        break;
                    if (item.done) {
                        sourceClosed = true;
                        writing = true;
                        await pump.flush();
                        if (!terminal)
                            await call.finish();
                        break;
                    }
                    // for-await unwraps promised values from synchronous iterators only.
                    const value = asyncIterator ? item.value : await item.value;
                    if (terminal)
                        break;
                    const payload = this.codec.encode(value, opts?.hintType);
                    writing = true;
                    await pump.push(payload);
                    writing = false;
                }
            }
            catch (error) {
                if (!terminal) {
                    const nativeFailure = String(error?.message ?? error).includes(STATUS_PREFIX)
                        ? mapTransportError(error) : undefined;
                    const terminalSendCodes = [
                        StatusCode.CANCELLED,
                        StatusCode.INVALID_ARGUMENT,
                        StatusCode.DEADLINE_EXCEEDED,
                    ];
                    if (nativeFailure && terminalSendCodes.includes(nativeFailure.code)) {
                        // RequestSink reports completed/cancelled/deadline calls with these
                        // codes; the response owns the peer's actual terminal status.
                        await response;
                        throw nativeFailure;
                    }
                    if (writing && nativeFailure?.code === StatusCode.UNAVAILABLE && nativeFailure.message.includes('stopped by peer')) {
                        // A server that refuses the call (Gate 3) or answers early stops
                        // the request side, so the write fails ("sending stopped by peer",
                        // UNAVAILABLE) before its status arrives: that status, or the
                        // early reply, is the outcome. The write failure only when the
                        // response half failed for a transport reason too.
                        try {
                            return await response;
                        }
                        catch (outcome) {
                            if (outcome instanceof RpcError && outcome.code !== StatusCode.UNAVAILABLE)
                                throw outcome;
                            throw nativeFailure;
                        }
                    }
                    // Local framing validation or a failed write need not end the reader.
                    // Cancel it and report that original failure without waiting for a reply.
                    closeRequests();
                    void Promise.resolve(call.cancel()).catch(() => { });
                    throw nativeFailure ?? error;
                }
            }
            // Finishing the request half does not finish the response half.
            return await response;
        })();
        try {
            const out = await Promise.race([response, producing]);
            return out.byteLength ? this.codec.decode(out) : undefined;
        }
        finally {
            closeRequests();
            signal?.removeEventListener('abort', onAbort);
        }
    }
    bidiStream(service, method, opts) {
        this.assertSessionOpen();
        const codec = this.codec;
        const signal = opts?.signal;
        const ready = this.rpc
            .bidi(service, method, opts?.version ?? 1, opts?.sessionId ?? this.sessionId, deadlineMs(opts), metadataList(opts, this.conn), opts?.serializationMode, opts?.callId, ...selection(opts), opts?.idempotent)
            .then((call) => {
            if (signal) {
                if (signal.aborted)
                    void call.cancel();
                else
                    signal.addEventListener('abort', () => void call.cancel(), { once: true });
            }
            return call;
        });
        ready.catch(() => { });
        const open = async () => {
            try {
                return await ready;
            }
            catch (e) {
                throw mapTransportError(e);
            }
        };
        let trailer = null;
        let finished = false;
        const next = async () => {
            if (trailer)
                return { done: true, value: undefined };
            try {
                const call = await open();
                const item = await call.next();
                if (item === null) {
                    trailer = [StatusCode.OK, ''];
                    return { done: true, value: undefined };
                }
                return { done: false, value: codec.decode(item) };
            }
            catch (e) {
                const err = mapTransportError(e);
                trailer = [err.code, err.message];
                throw err;
            }
        };
        return {
            async send(msg) {
                const call = await open();
                try {
                    await call.send(codec.encode(msg, opts?.hintType));
                }
                catch (e) {
                    throw mapTransportError(e);
                }
            },
            [Symbol.asyncIterator]() {
                return {
                    next,
                    async return() {
                        // The consumer stopped reading before the end: cancel.
                        if (!trailer) {
                            trailer = [StatusCode.CANCELLED, 'call cancelled'];
                            void (await open()).cancel();
                        }
                        return { done: true, value: undefined };
                    },
                };
            },
            async close() {
                if (finished)
                    return;
                finished = true;
                const call = await open();
                try {
                    await call.finish();
                }
                catch (e) {
                    throw mapTransportError(e);
                }
            },
            async waitForTrailer() {
                try {
                    while (!(await next()).done) { /* drain */ }
                }
                catch {
                    /* recorded in `trailer` */
                }
                return trailer ?? [StatusCode.OK, ''];
            },
            async cancel() {
                trailer ??= [StatusCode.CANCELLED, 'call cancelled'];
                await (await open()).cancel();
            },
        };
    }
    async close() {
        try {
            this.conn.close(0, 'normal close');
        }
        catch {
            /* already closed */
        }
    }
}
//# sourceMappingURL=iroh.js.map