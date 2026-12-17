import { HttpListener } from './http-listener.js';
/**
 * dispatch.ts -- JS handlers on `aster::rpc::Server` (plan T4, design
 * `261003_dynamic-dispatch-design.md` §2, §4.3).
 *
 * Rust owns the wire: accept, framing, header decode, routing, sessions
 * (§7.5), Gate 3 (`requires`), deadlines and frame limits. This module owns
 * what only JS can do:
 *
 * - the handler table, indexed `[serviceIdx][methodIdx]` from the lowered
 *   `DynamicService`s (`lowering.ts`);
 * - per-session instances (`session_key` → instance; `close()` hooks on
 *   `SessionClosed`);
 * - the `CallContext` built from the call event, and the interceptor chain
 *   (pre-dispatch with `request = null`, then request, handler, response);
 * - payload decode/encode with the codec;
 * - mapping a handler's outcome to a status (design §2.7): an `RpcError`
 *   passes through, a payload that does not decode is `INVALID_ARGUMENT`,
 *   anything else `INTERNAL`.
 *
 * Deadlines are Rust's: when one passes, Rust answers `DEADLINE_EXCEEDED`
 * and the handler's `ctx.signal` aborts. A peer cancel (streaming calls)
 * aborts it too.
 */
import { IrohTransport } from './transport/iroh.js';
import { openPeerEvents } from './peer-events.js';
import { toNativeConfig } from './config.js';
import { createXlangCodec } from './xlang.js';
import { RpcError, StatusCode } from './status.js';
import { RpcPattern } from './types.js';
import { CallContext, applyRequestInterceptors, applyResponseInterceptors, } from './interceptors/base.js';
import { withRequestContext, createLogger } from './logging.js';
import { withInboundTrace } from './tracing.js';
import { MAX_CLIENT_STREAM_ITEMS } from './limits.js';
import { lowerService } from './lowering.js';
import { DispatchLoop, DispatchEventKind, DispatchFlags, CancelReason, SubmitResult, submitWithBackpressure, } from './dispatch-server.js';
const EMPTY = new Uint8Array(0);
const CANCELLED = Symbol('cancelled');
/** Request payloads taken per `recvBatch` crossing (client-stream / bidi). */
const RECV_BATCH = 256;
/** A payload that did not decode: `INVALID_ARGUMENT` (design §2.7). */
class DecodeError extends Error {
}
/** Per-call cancellation state, kept while the handler runs. */
class CallState {
    cancelled = 0; // 0 = live; otherwise a CancelReason
    controller;
    wake;
    cancelledP;
    signal() {
        if (!this.controller) {
            this.controller = new AbortController();
            if (this.cancelled)
                this.controller.abort(this.abortReason());
        }
        return this.controller.signal;
    }
    /** Resolves when the call is cancelled. */
    whenCancelled() {
        if (!this.cancelledP) {
            this.cancelledP = this.cancelled
                ? Promise.resolve()
                : new Promise((r) => { this.wake = r; });
        }
        return this.cancelledP;
    }
    cancel(reason) {
        if (this.cancelled)
            return;
        this.cancelled = reason || CancelReason.Peer;
        this.controller?.abort(this.abortReason());
        this.wake?.();
    }
    abortReason() {
        return this.cancelled === CancelReason.Deadline
            ? new RpcError(StatusCode.DEADLINE_EXCEEDED, 'deadline exceeded')
            : new RpcError(StatusCode.CANCELLED, 'call cancelled');
    }
}
/** The `CallContext` of a dispatched call (lazy transport, cancel signal). */
class DispatchCallContext extends CallContext {
    state;
    constructor(init, state, native, connectionId, attributes, nodeProperties, callId, codec) {
        super(init);
        this.state = state;
        this._nodePropertiesLoader = nodeProperties;
        this._callerLoader = () => {
            if (callId === undefined)
                return undefined;
            const client = native.caller(callId);
            return client ? IrohTransport.forChannel(client, codec) : undefined;
        };
        if (callId !== undefined)
            this._admissionLoader = () => native.admission(callId);
        if (connectionId)
            this._transport = () => native.transportSnapshot(connectionId);
        const principal = init.principal ?? init.peer;
        if (attributes && !init.attributes && principal) {
            this._attributesLoader = () => attributes(principal);
        }
    }
    get signal() {
        return this.state.signal();
    }
    isCancelled() {
        // Rust enforces the deadline and reports it as a cancel event; the clock
        // check covers the moment between the deadline and that event.
        return this.state.cancelled !== 0 || this.expired;
    }
    cancelled() {
        return this.state.whenCancelled();
    }
}
/**
 * Aster RPC server: the registry's services served by `aster::rpc::Server`
 * on a node (started with `aster/1` among its ALPNs).
 *
 * @example
 * ```ts
 * const server = new RpcServer({ registry, codec });
 * await server.start(node);   // or `await server.serve(node)` (resolves on close)
 * ```
 */
export class RpcServer {
    registry;
    codec;
    interceptors;
    logger;
    opts;
    table = [];
    calls = new Map();
    loop = null;
    native = null;
    httpListeners = new Set();
    /** `nodeProperties()` of the generation last read (handlers share it). */
    nodeProps;
    loadNodeProperties = () => this.nodeProperties();
    closedP = null;
    resolveClosed = null;
    closing = null;
    constructor(opts) {
        this.opts = opts;
        this.registry = opts.registry;
        this.codec = opts.codec ?? createXlangCodec();
        this.interceptors = opts.interceptors ?? [];
        this.logger = opts.logger ?? createLogger();
    }
    /** The service registry used by this server. */
    get serviceRegistry() {
        return this.registry;
    }
    /** The native dispatch server (after `start`). */
    get dispatchServer() {
        return this.native;
    }
    /**
     * This node's `aster.ops.NodeConfig` properties now (what handlers read
     * as `ctx.nodeProperties`), re-read only when the generation changes.
     * They describe the node and never authorise anything.
     */
    nodeProperties() {
        const srv = this.native;
        if (!srv)
            return { generation: 0, name: '', tags: [], attributes: {} };
        const generation = srv.nodeConfigGeneration();
        const cached = this.nodeProps;
        if (cached && cached.generation === generation)
            return cached;
        const props = srv.nodeProperties();
        this.nodeProps = Object.freeze({ ...props, tags: Object.freeze([...props.tags]), attributes: Object.freeze({ ...props.attributes }) });
        return this.nodeProps;
    }
    /** Calls Rust still tracks (in flight, unanswered). */
    get liveCalls() {
        return this.native?.liveCalls() ?? 0;
    }
    /**
     * Attribute bridge (design §2.6): the attributes Gate 3 checks `requires`
     * against for `peer`. `null` clears them. For a peer with a live
     * enrollment session the credential sets the maximum roles: `aster.role`
     * here throws (narrow it with `AsterServer.restrictPeerRoles`).
     */
    setPeerAttributes(peer, attributes) {
        const attrs = attributes instanceof Map ? Object.fromEntries(attributes) : attributes;
        this.native?.setPeerAttributes(peer, attrs && Object.keys(attrs).length ? attrs : null);
    }
    /** Start serving on `node` (the native `Node`, or the `Node` wrapper). */
    async start(node) {
        if (this.loop)
            return;
        const nativeNode = node.native ?? node;
        await this.startLoop({ node: nativeNode });
    }
    /**
     * Start the Rust `AsterServer` from `config` (its own node) and serve on
     * it. This is the path `AsterServer` uses: the configuration's
     * `[enrollment]` section installs Enrollment there, so Gate 0 admits
     * enrolled peers only and `requires` reads each peer's credential roles.
     * `close()` shuts the node down; reach it with `dispatchServer.node()`.
     */
    async startWithConfig(config) {
        if (this.loop)
            return;
        await this.startLoop({ config: toNativeConfig(config) });
    }
    async startLoop(target) {
        this.table = this.registry.getAllServices().map((info) => this.entryOf(info));
        const services = this.table.map((e) => lowerService(e.info));
        this.closedP = new Promise((r) => { this.resolveClosed = r; });
        this.loop = await DispatchLoop.start({
            ...target,
            services,
            delivery: this.opts.delivery,
            builtinNodeInfo: this.opts.builtinNodeInfo,
            builtinTopology: this.opts.builtinTopology,
            topologyRequires: this.opts.topologyRequires,
            maxSessionsPerConnection: this.opts.maxSessionsPerConnection,
            handlerTimeoutMs: this.opts.handlerTimeoutMs,
            responseBufferBytes: this.opts.responseBufferBytes,
            ringCapacity: this.opts.ringCapacity,
            maxForeignInflight: this.opts.maxForeignInflight,
            acceptOnBehalfOf: target.config ? this.opts.acceptOnBehalfOf : undefined,
            auditOutbox: target.config ? this.opts.auditOutbox : undefined,
            expose: this.opts.expose,
            gateAttributes: target.node ? this.opts.gateAttributes?.native : undefined,
            onCall: (ev, srv) => this.onCall(ev, srv),
            onEvent: (ev, srv) => this.onEvent(ev, srv),
        });
        this.native = this.loop.native;
        this.logger.debug('server started', { services: services.map((s) => s.name).join(',') });
    }
    /** Start serving on `node` and resolve once `close()` is called. */
    async serve(node) {
        await this.start(node);
        await this.closedP;
    }
    /** Resolves once the server is closed. */
    async waitUntilStopped() {
        if (this.closedP)
            await this.closedP;
    }
    /** Start an authenticated PEM HTTPS/optional WebTransport listener. */
    async startHttp(options, authenticate) {
        if (!this.native || this.closing)
            throw new Error('RPC server is not running');
        const listener = await HttpListener.start(this.native, options, authenticate, (closed) => this.httpListeners.delete(closed));
        if (this.closing) {
            await listener.close();
            throw new Error('RPC server is closing');
        }
        this.httpListeners.add(listener);
        return listener;
    }
    /** Explicit anonymous HTTPS/WebTransport. Attribute gates remain enforced; sessions are disabled. */
    async startPublicHttp(options) {
        if (!this.native || this.closing)
            throw new Error('RPC server is not running');
        const listener = await HttpListener.startPublic(this.native, options, (closed) => this.httpListeners.delete(closed));
        if (this.closing) {
            await listener.close();
            throw new Error('RPC server is closing');
        }
        this.httpListeners.add(listener);
        return listener;
    }
    /**
     * Drain (Rust `aster::rpc::drain`): refuse new connections and calls
     * (`UNAVAILABLE`, {@link RpcError.isDraining}), close connections as they
     * go idle, let in-flight calls and calls on live sessions run until
     * `graceMs`, then close what remains, cancelling it. The server keeps
     * refusing until {@link close}, which should follow. A second call while
     * a drain runs resolves with the same report.
     */
    async drain(graceMs) {
        if (!this.native || this.closing)
            throw new Error('RPC server is not running');
        return this.native.drain(graceMs);
    }
    /** Whether {@link drain} has started. */
    get isDraining() {
        return this.native?.isDraining ?? false;
    }
    /** The peers connected now and a stream of changes after them (see `peer-events.ts`). */
    async peerEvents() {
        if (!this.native || this.closing)
            throw new Error('RPC server is not running');
        return openPeerEvents(await this.native.peerEvents());
    }
    /** Stop serving. The node stays up. */
    close() {
        if (this.closing)
            return this.closing;
        this.closing = (async () => {
            for (const st of this.calls.values())
                st.cancel(CancelReason.Peer);
            if (this.loop)
                await this.loop.close();
            for (const listener of this.httpListeners)
                await listener.close();
            this.httpListeners.clear();
            this.resolveClosed?.();
        })();
        return this.closing;
    }
    // ── table ────────────────────────────────────────────────────────────────
    entryOf(info) {
        const methods = [];
        for (const [name, mi] of info.methods) {
            const handler = mi.handler;
            if (!handler)
                throw new Error(`${info.name}.${name}: no handler`);
            methods.push({
                info: mi,
                name,
                handler,
                pattern: mi.pattern,
                acceptsCtx: mi.acceptsCtx === true,
            });
        }
        return {
            info,
            session: info.scoped === 'session' || info.scoped === 'stream',
            instance: info.instance,
            sessions: new Map(),
            methods,
        };
    }
    instanceFor(svc, ev) {
        if (!svc.session)
            return svc.instance;
        const key = ev.sessionKey;
        let inst = svc.sessions.get(key);
        if (inst === undefined) {
            // NEW_SESSION, or a key not seen yet: a fresh instance of the class.
            const Ctor = svc.instance.constructor;
            inst = new Ctor();
            svc.sessions.set(key, inst);
        }
        return inst;
    }
    closeSession(key) {
        for (const svc of this.table) {
            const inst = svc.sessions.get(key);
            if (inst === undefined)
                continue;
            svc.sessions.delete(key);
            const hook = inst?.close ?? inst?.onSessionClose;
            if (typeof hook === 'function') {
                try {
                    const r = hook.call(inst);
                    if (r && typeof r.catch === 'function') {
                        r.catch((e) => this.logger.warn('session close() failed', { error: String(e) }));
                    }
                }
                catch (e) {
                    this.logger.warn('session close() failed', { error: String(e) });
                }
            }
            return;
        }
    }
    // ── events ───────────────────────────────────────────────────────────────
    onEvent(ev, srv) {
        switch (ev.kind) {
            case DispatchEventKind.Cancelled:
                this.calls.get(ev.callId)?.cancel(ev.reason);
                break;
            case DispatchEventKind.SessionClosed:
                this.closeSession(ev.sessionKey);
                break;
            case DispatchEventKind.ConnectionClosed:
                this.opts.onConnectionClosed?.(ev.connectionId, ev.peer ?? '');
                break;
            case DispatchEventKind.NonRpc: {
                const conn = srv.takeConnection(ev.connectionId);
                if (!conn)
                    break;
                if (this.opts.onNonRpc) {
                    try {
                        this.opts.onNonRpc(ev.alpn ?? '', conn);
                    }
                    catch (e) {
                        this.logger.error('non-RPC connection handler failed', { error: String(e) });
                    }
                }
                else {
                    try {
                        conn.close(0, 'unexpected alpn');
                    }
                    catch { /* ignore */ }
                }
                break;
            }
            default:
                // ResponseWritable / ResponseClosed: this binding waits with
                // `waitWritable` rather than the event-driven reserve.
                break;
        }
    }
    onCall(ev, srv) {
        const id = ev.callId;
        const svc = this.table[ev.serviceIdx];
        const m = svc?.methods[ev.methodIdx];
        if (!svc || !m) {
            srv.respond(id, EMPTY, StatusCode.UNIMPLEMENTED, 'method not registered');
            return;
        }
        const state = new CallState();
        this.calls.set(id, state);
        const ctx = new DispatchCallContext({
            service: svc.info.name,
            method: m.name,
            callId: String(ev.wireCallId || id),
            sessionId: ev.sessionId ? String(ev.sessionId) : undefined,
            // With `HasPrincipal`, `peer` is the authenticator's principal and
            // `transportPeer` the transport's caller id.
            peer: ev.transportPeer ?? ev.peer ?? undefined,
            principal: ev.peer ?? undefined,
            irohAuthenticated: !!(ev.flags & DispatchFlags.IrohAuthenticated),
            onBehalfOf: ev.onBehalfOf ?? undefined,
            metadata: ev.metadata ?? {},
            attributes: ev.attributes ?? undefined,
            deadline: ev.deadlineMs ? ev.deadlineMs / 1000 : undefined,
            isStreaming: m.pattern !== RpcPattern.UNARY,
            pattern: m.pattern,
            idempotent: m.info.idempotent,
        }, state, srv, ev.connectionId, (ev.flags & DispatchFlags.IrohAuthenticated) ? this.opts.peerAttributes : undefined, this.loadNodeProperties, id, this.codec);
        let run;
        try {
            const instance = this.instanceFor(svc, ev);
            run = withRequestContext({ service: svc.info.name, method: m.name, requestId: ctx.callId, peer: ctx.principal }, 
            // The call's server span is the current trace context for the handler.
            () => withInboundTrace(ev.traceparent, ev.baggage, () => this.run(srv, ev, m, instance, ctx, state)));
        }
        catch (e) {
            run = Promise.reject(e);
        }
        run
            .catch((e) => this.fail(srv, id, m, e, state))
            .finally(() => this.calls.delete(id));
    }
    /** Answer a failed call with its status (design §2.7). */
    fail(srv, id, m, e, state) {
        if (state.cancelled)
            return; // Rust already answered (deadline) or the peer left.
        let code = StatusCode.INTERNAL;
        let message;
        let details;
        if (e instanceof RpcError) {
            code = e.code;
            message = e.message.replace(/^\[[^\]]+\] /, '');
            details = Object.keys(e.details).length ? e.details : undefined;
        }
        else if (e instanceof DecodeError) {
            code = StatusCode.INVALID_ARGUMENT;
            message = e.message;
        }
        else {
            message = e instanceof Error ? e.message : String(e);
            this.logger.error('handler error', { method: m.name, error: String(e) });
        }
        const streaming = m.pattern === RpcPattern.SERVER_STREAM || m.pattern === RpcPattern.BIDI_STREAM;
        const op = streaming
            ? () => srv.finish(id, code, message, details)
            : () => srv.respond(id, EMPTY, code, message, details);
        const r = op();
        if (r > 0)
            void submitWithBackpressure(srv, id, op);
    }
    decode(payload, type) {
        try {
            return this.codec.decode(payload, type);
        }
        catch (e) {
            throw new DecodeError(`request payload did not decode: ${e instanceof Error ? e.message : String(e)}`);
        }
    }
    async run(srv, ev, m, instance, ctx, state) {
        const id = ev.callId;
        const ints = this.interceptors;
        if (ints.length)
            await applyRequestInterceptors(ints, ctx, null);
        const reqType = m.info.requestType;
        const respType = m.info.responseType;
        const call = (arg) => CallContext.runWith(ctx, () => (m.acceptsCtx ? m.handler.call(instance, arg, ctx) : m.handler.call(instance, arg)));
        switch (m.pattern) {
            case RpcPattern.UNARY: {
                let request = this.decode(ev.request, reqType);
                if (ints.length)
                    request = await applyRequestInterceptors(ints, ctx, request);
                let response = await call(request);
                if (ints.length)
                    response = await applyResponseInterceptors(ints, ctx, response);
                return this.respond(srv, id, this.codec.encode(response, respType));
            }
            case RpcPattern.CLIENT_STREAM: {
                let response = await call(this.requests(srv, ev, reqType, ctx, true));
                if (ints.length)
                    response = await applyResponseInterceptors(ints, ctx, response);
                return this.respond(srv, id, this.codec.encode(response, respType));
            }
            case RpcPattern.SERVER_STREAM: {
                let request = this.decode(ev.request, reqType);
                if (ints.length)
                    request = await applyRequestInterceptors(ints, ctx, request);
                return this.stream(srv, id, call(request), respType, ctx, state);
            }
            case RpcPattern.BIDI_STREAM:
                return this.stream(srv, id, call(this.requests(srv, ev, reqType, ctx, false)), respType, ctx, state);
            default:
                throw new RpcError(StatusCode.INTERNAL, `unknown pattern: ${m.pattern}`);
        }
    }
    respond(srv, id, payload) {
        const r = srv.respond(id, payload);
        if (r > 0) {
            return submitWithBackpressure(srv, id, () => srv.respond(id, payload)).then(() => undefined);
        }
    }
    /** The request stream: the event's first request, then `recv` until the end. */
    async *requests(srv, ev, reqType, ctx, intercept) {
        const ints = intercept ? this.interceptors : [];
        let n = 0;
        let batch = ev.request ? [ev.request] : [];
        const firstIsEnd = (ev.flags & DispatchFlags.FirstIsEnd) !== 0;
        while (batch.length) {
            for (const payload of batch) {
                if (++n > MAX_CLIENT_STREAM_ITEMS) {
                    throw new RpcError(StatusCode.RESOURCE_EXHAUSTED, `client stream exceeded ${MAX_CLIENT_STREAM_ITEMS} items`);
                }
                let request = this.decode(payload, reqType);
                if (ints.length)
                    request = await applyRequestInterceptors(ints, ctx, request);
                yield request;
            }
            if (n === 1 && firstIsEnd)
                return;
            // One crossing per burst of requests already received.
            batch = await srv.recvBatch(ev.callId, RECV_BATCH);
        }
    }
    /** Drive a handler's async iterable of responses, then the trailer. */
    async stream(srv, id, source, respType, ctx, state) {
        const ints = this.interceptors;
        const iterable = await source;
        // An async generator's body runs on `next()`, not when the handler
        // returns it: resume it inside the call's context so
        // `CallContext.current()` works there too.
        const it = CallContext.runWith(ctx, () => iterable[Symbol.asyncIterator]());
        const next = () => CallContext.runWith(ctx, () => it.next());
        const cancelled = state.whenCancelled().then(() => CANCELLED);
        try {
            while (true) {
                const step = await Promise.race([next(), cancelled]);
                if (step === CANCELLED || state.cancelled)
                    return;
                if (step.done)
                    break;
                let item = step.value;
                if (ints.length)
                    item = await applyResponseInterceptors(ints, ctx, item);
                const payload = this.codec.encode(item, respType);
                let r = srv.send(id, payload);
                if (r > 0)
                    r = await submitWithBackpressure(srv, id, () => srv.send(id, payload));
                if (r < 0) {
                    // Closed / gone (peer cancel, deadline): stop producing.
                    if (r === SubmitResult.Invalid)
                        throw new RpcError(StatusCode.INTERNAL, 'empty stream item');
                    return;
                }
            }
            let r = srv.finish(id);
            if (r > 0)
                r = await submitWithBackpressure(srv, id, () => srv.finish(id));
        }
        finally {
            if (state.cancelled) {
                // Let the generator run its `finally` blocks.
                void Promise.resolve(CallContext.runWith(ctx, () => it.return?.())).catch(() => { });
            }
        }
    }
}
//# sourceMappingURL=dispatch.js.map