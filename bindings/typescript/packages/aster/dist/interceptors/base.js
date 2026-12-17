/**
 * Base interceptor primitives and helpers.
 *
 * Interceptors form a middleware chain for RPC calls:
 * - Request path: interceptor1 -> interceptor2 -> ... -> handler
 * - Response path: same order
 * - Error path: reverse order (LIFO)
 */
import { AsyncLocalStorage } from 'node:async_hooks';
import { RpcError, StatusCode } from '../status.js';
/**
 * Async-local storage holding the CallContext for the currently-dispatching
 * RPC. Set by the server dispatcher before invoking a handler; used by
 * {@link CallContext.current} to provide implicit access from within
 * handlers and downstream async code.
 */
const _callContextStorage = new AsyncLocalStorage();
/** The `signal` of a context that is not attached to a dispatched call. */
const NEVER_ABORTED = new AbortController().signal;
const NO_NODE_PROPERTIES = Object.freeze({
    generation: 0,
    name: '',
    tags: Object.freeze([]),
    attributes: Object.freeze({}),
});
export class CallContext {
    _callerLoader;
    /** Owned client transport on this exact handler connection, or undefined for HTTP.
     * Never dials or inherits incoming credentials or deadlines. */
    caller() { return this._callerLoader?.(); }
    service;
    method;
    callId;
    sessionId;
    /**
     * The transport's caller id: the iroh node id over QUIC (see
     * {@link provenance}). Distinct from {@link principal} when an
     * authenticator resolved one.
     */
    peer;
    /**
     * The verified caller: the authenticator's principal when it resolved
     * one, else {@link peer}. Attributes and `requires` are keyed by it.
     */
    principal;
    /** True only for native Iroh endpoint authentication, never an HTTP/WT auth callback. */
    irohAuthenticated;
    /**
     * For a call a gateway forwarded on behalf of a user: the verified
     * identity ({@link principal} is then the user's `iss|sub` and
     * {@link peer} the gateway). `undefined` for a call made by the peer as
     * itself.
     */
    onBehalfOf;
    /** Server side: reads this node's NodeConfig properties on first access. */
    _nodePropertiesLoader;
    _admissionLoader;
    _admission;
    _nodeProperties;
    _tokenClaims;
    metadata;
    _attributes;
    /** Server side: resolves `attributes` on first access when the call carried none. */
    _attributesLoader;
    deadline; // Unix seconds
    isStreaming;
    pattern;
    idempotent;
    _peerAddr;
    _relayUrl;
    _rttMicros;
    /**
     * Server side: reads the connection's selected path on first access to
     * `peerAddr` / `relayUrl` / `rttMicros` (one native call, only when
     * asked for).
     */
    _transport;
    constructor(init) {
        this.service = init.service;
        this.method = init.method;
        this.callId = init.callId ?? crypto.randomUUID();
        this.sessionId = init.sessionId;
        this.peer = init.peer;
        this.principal = init.principal ?? init.peer;
        this.irohAuthenticated = init.irohAuthenticated ?? false;
        this.onBehalfOf = init.onBehalfOf;
        this._nodeProperties = init.nodeProperties;
        this.metadata = init.metadata ?? {};
        this._attributes = init.attributes ?? {};
        this.deadline = init.deadline;
        this.isStreaming = init.isStreaming ?? false;
        this.pattern = init.pattern;
        this.idempotent = init.idempotent ?? false;
        this._peerAddr = init.peerAddr;
        this._relayUrl = init.relayUrl;
        this._rttMicros = init.rttMicros;
    }
    /** The caller's attributes (admission / Gate 3), e.g. `aster.role`. */
    get attributes() {
        const load = this._attributesLoader;
        if (load) {
            this._attributesLoader = undefined;
            try {
                const a = load();
                if (a)
                    this._attributes = a;
            }
            catch { /* keep empty */ }
        }
        return this._attributes;
    }
    set attributes(v) {
        this._attributesLoader = undefined;
        this._attributes = v;
    }
    /**
     * Who acted on behalf of {@link principal}: the forwarding gateway's node
     * id (also {@link peer}) for a gateway-forwarded token; for a caller-bound
     * token the token's `act.sub` (the peer's node id when it names none).
     * `undefined` for a call made by the peer as itself.
     */
    get actor() {
        return this.onBehalfOf?.actor;
    }
    /**
     * Every claim of the verified forwarded token, as signed (a provider
     * token's custom claims such as `tenant` included), deeply frozen;
     * `undefined` for a call without a verified forwarded token (Rust
     * `CallContext::token_claims`). Never take identity from unverified
     * metadata.
     */
    get tokenClaims() {
        const json = this.onBehalfOf?.claimsJson;
        if (json === undefined)
            return undefined;
        if (this._tokenClaims === undefined) {
            const parsed = JSON.parse(json);
            const freeze = (value) => {
                if (value !== null && typeof value === "object" && !Object.isFrozen(value)) {
                    Object.freeze(value);
                    for (const inner of Object.values(value))
                        freeze(inner);
                }
            };
            freeze(parsed);
            this._tokenClaims = parsed;
        }
        return this._tokenClaims;
    }
    /**
     * How the user signed in (the token's `amr`, e.g. `webauthn`, `pwd`,
     * `apikey`), for a forwarded call; empty otherwise.
     */
    get authMethods() {
        return this.onBehalfOf?.authMethods ?? [];
    }
    /**
     * Throw `PERMISSION_DENIED` unless the user signed in with `method` (one
     * of {@link authMethods}, e.g. `AMR_WEBAUTHN`). A call made by the peer as
     * itself carries no sign-in method and is refused too. Use it after
     * `requires` in methods that need a stronger sign-in.
     */
    requireAuthMethod(method) {
        if (this.authMethods.includes(method))
            return;
        throw new RpcError(StatusCode.PERMISSION_DENIED, `this method needs a sign-in with ${method}`);
    }
    /**
     * **This node's** `aster.ops.NodeConfig` properties (name, tags, typed
     * attributes). They describe the node, not the caller, and never
     * authorise. Empty when no record is set or the service is off.
     */
    /**
     * What admitted the peer (Rust `CallContext::admission`; C ABI 9.5): internal
     * or from another root, the root (a foreign peer's organisation or tenant),
     * what it signed exactly as signed, and a foreign peer's grant. `undefined`
     * without enrollment. Read it while the call is live. A foreign root's
     * claims are never in `attributes`.
     */
    get admission() {
        const load = this._admissionLoader;
        if (load) {
            this._admissionLoader = undefined;
            try {
                const json = load();
                if (json)
                    this._admission = JSON.parse(json);
            }
            catch { /* none */ }
        }
        return this._admission;
    }
    get nodeProperties() {
        const load = this._nodePropertiesLoader;
        if (load) {
            this._nodePropertiesLoader = undefined;
            try {
                this._nodeProperties = load();
            }
            catch { /* keep empty */ }
        }
        return this._nodeProperties ?? NO_NODE_PROPERTIES;
    }
    /** One of this node's NodeConfig attributes, by key (see {@link nodeProperties}). */
    nodeAttribute(key) {
        const attributes = this.nodeProperties.attributes;
        return Object.prototype.hasOwnProperty.call(attributes, key) ? attributes[key] : undefined;
    }
    _loadTransport() {
        const load = this._transport;
        if (!load)
            return;
        this._transport = undefined;
        try {
            const snap = load();
            if (snap) {
                if (snap.peerAddr)
                    this._peerAddr = { host: snap.peerAddr.host, port: snap.peerAddr.port };
                this._relayUrl = snap.relayUrl ?? undefined;
                this._rttMicros = snap.rttMicros ?? undefined;
            }
        }
        catch { /* connection gone */ }
    }
    /**
     * Peer's UDP `{ host, port }` when the selected QUIC path is direct.
     * `undefined` when the call is being relayed.
     */
    get peerAddr() {
        this._loadTransport();
        return this._peerAddr;
    }
    set peerAddr(v) {
        this._loadTransport();
        this._peerAddr = v;
    }
    /**
     * Relay server URL when the selected path goes through a relay.
     * `undefined` for direct paths. The peer's own IP is not visible
     * through a relay path.
     */
    get relayUrl() {
        this._loadTransport();
        return this._relayUrl;
    }
    set relayUrl(v) {
        this._loadTransport();
        this._relayUrl = v;
    }
    /**
     * Round-trip-time for the selected path in microseconds, or
     * `undefined` if not yet measured.
     */
    get rttMicros() {
        this._loadTransport();
        return this._rttMicros;
    }
    set rttMicros(v) {
        this._loadTransport();
        this._rttMicros = v;
    }
    /**
     * Aborted when the call is cancelled on the server: the peer cancelled or
     * went away, or the deadline (enforced by Rust) passed. Pass it to work
     * the handler starts (`fetch`, timers, child calls). Outside a dispatched
     * call it never aborts.
     */
    get signal() {
        return NEVER_ABORTED;
    }
    /**
     * How the transport learned {@link peer}: `iroh_authenticated` (the QUIC
     * handshake proved the node id) or `other` (any other transport: treat the
     * id as a hint, never as an authority).
     */
    get provenance() {
        return this.irohAuthenticated ? 'iroh_authenticated' : 'other';
    }
    /**
     * Whether the call is over before the handler finished: the peer
     * cancelled it, the stream failed under it, or its deadline passed.
     */
    isCancelled() {
        return this.signal.aborted || this.expired;
    }
    /**
     * Resolves once {@link isCancelled} becomes true (never for a call that
     * completes normally). Race it against long work for an early exit:
     * `await Promise.race([work(ctx.signal), ctx.cancelled()])`.
     */
    cancelled() {
        const signal = this.signal;
        if (this.isCancelled())
            return Promise.resolve();
        return new Promise((resolve) => signal.addEventListener('abort', () => resolve(), { once: true }));
    }
    /** Seconds until deadline, or undefined if no deadline set. */
    get remainingSeconds() {
        if (this.deadline === undefined)
            return undefined;
        return Math.max(0, this.deadline - Date.now() / 1000);
    }
    /** True if deadline has passed. */
    get expired() {
        const remaining = this.remainingSeconds;
        return remaining !== undefined && remaining <= 0;
    }
    /**
     * Return the CallContext for the RPC currently being dispatched, or
     * ``undefined`` when called outside a handler invocation.
     */
    static current() {
        return _callContextStorage.getStore();
    }
    /**
     * Run ``fn`` with this CallContext installed as the current async-local
     * context. Used by the server dispatcher; application code normally uses
     * {@link CallContext.current} to read the context.
     */
    static runWith(ctx, fn) {
        return _callContextStorage.run(ctx, fn);
    }
}
/**
 * Return true if ``handler`` declares more than one positional parameter,
 * which we take as a signal that it expects a ``CallContext`` as the
 * second argument. TypeScript erases types at runtime, so we cannot
 * inspect the exact parameter type; ``Function.length`` is the only
 * signal available.
 */
export function handlerAcceptsCtx(handler) {
    return handler.length > 1;
}
/** Convert relative deadline (seconds) to absolute Unix seconds, or undefined. */
export function deadlineFromRelativeSecs(secs) {
    return secs > 0 ? Date.now() / 1000 + secs : undefined;
}
/** Build a CallContext from common parameters. */
export function buildCallContext(opts) {
    return new CallContext({
        ...opts,
        deadline: deadlineFromRelativeSecs(opts.deadlineSecs ?? 0),
    });
}
/** Apply request interceptors in order. */
export async function applyRequestInterceptors(interceptors, ctx, request) {
    let current = request;
    for (const i of interceptors) {
        if (i.onRequest)
            current = await i.onRequest(ctx, current);
    }
    return current;
}
/** Apply response interceptors in order. */
export async function applyResponseInterceptors(interceptors, ctx, response) {
    let current = response;
    for (const i of interceptors) {
        if (i.onResponse)
            current = await i.onResponse(ctx, current);
    }
    return current;
}
/** Apply error interceptors in reverse order (LIFO). */
export async function applyErrorInterceptors(interceptors, ctx, error) {
    let current = error;
    for (let idx = interceptors.length - 1; idx >= 0; idx--) {
        if (current === null)
            return null;
        const i = interceptors[idx];
        if (i.onError)
            current = await i.onError(ctx, current);
    }
    return current;
}
/** Normalize any error into an RpcError. */
export function normalizeError(error) {
    if (error instanceof RpcError)
        return error;
    if (error instanceof Error && error.name === 'TimeoutError') {
        return new RpcError(StatusCode.DEADLINE_EXCEEDED, 'deadline exceeded');
    }
    if (error instanceof Error) {
        return new RpcError(StatusCode.UNKNOWN, error.message);
    }
    return new RpcError(StatusCode.UNKNOWN, String(error));
}
//# sourceMappingURL=base.js.map