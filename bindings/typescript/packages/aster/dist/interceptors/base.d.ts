/**
 * Base interceptor primitives and helpers.
 *
 * Interceptors form a middleware chain for RPC calls:
 * - Request path: interceptor1 -> interceptor2 -> ... -> handler
 * - Response path: same order
 * - Error path: reverse order (LIFO)
 */
import type { IrohTransport } from '../transport/iroh.js';
import { RpcError } from '../status.js';
import type { RpcPattern } from '../types.js';
/** How the transport learned a call's peer id ({@link CallContext.provenance}). */
export type PeerProvenance = 'iroh_authenticated' | 'other';
/**
 * The verified identity of a call a gateway forwarded on behalf of a user
 * (the `aster-on-behalf-of` entry; Rust `ForwardedIdentity`).
 * @group Gateway identity
 */
export interface ForwardedIdentity {
    /** `iss|sub`: the user, which is the call's {@link CallContext.principal}. */
    readonly principal: string;
    /**
     * Who acted for the user: the forwarding gateway's node id ({@link CallContext.peer})
     * for a gateway-forwarded token; for a caller-bound token the token's `act.sub`, or the
     * peer's node id when it names none.
     */
    readonly actor: string;
    /** A caller-bound token's `act.client_id`, which vouched for the actor; absent when the token names none. */
    readonly actorVouchedBy?: string;
    /** The token's `act.asserted`: the client named the actor rather than proving it. */
    readonly actorAsserted: boolean;
    /** Whether the token was bound to the calling peer's key (`cnf.jkt`) rather than forwarded by a gateway. */
    readonly callerBound: boolean;
    /** `"caller"` or `"gateway"`: how the identity reached the call. */
    readonly binding: string;
    /** The token's issuer: a provider's URL, or the gateway's node id for an edge-minted token. */
    readonly issuer: string;
    readonly subject: string;
    /** The roles the token granted (what `requires` checked). */
    readonly roles: readonly string[];
    /** How the user signed in (`amr`, e.g. `webauthn`, `pwd`, `apikey`). */
    readonly authMethods: readonly string[];
    /** The token id (`jti`; empty when the token has none). */
    readonly jti: string;
    /** The token's expiry, Unix seconds. */
    readonly expiresAt: number;
    /**
     * Every claim of the verified token as one JSON object string; read it
     * through {@link CallContext.tokenClaims}.
     */
    readonly claimsJson?: string;
}
/**
 * A typed `aster.ops.NodeConfig` attribute value.
 * @group Gateway identity
 */
export type NodeAttribute = {
    type: 'bool';
    value: boolean;
} | {
    type: 'int';
    value: number;
} | {
    type: 'float';
    value: number;
} | {
    type: 'string';
    value: string;
};
/**
 * **This node's** properties (name, tags, typed attributes) as the root or
 * an issuer last set them through `aster.ops.NodeConfig`. They describe the
 * node, not the caller, and never authorise: `requires` never reads them.
 * @group Gateway identity
 */
export interface NodeProperties {
    /** The NodeConfig generation in effect (0: never set, or NodeConfig off). */
    readonly generation: number;
    readonly name: string;
    readonly tags: readonly string[];
    readonly attributes: Readonly<Record<string, NodeAttribute>>;
}
/** Peer's UDP socket address when the selected QUIC path is direct. */
export interface PeerAddr {
    host: string;
    port: number;
}
/**
 * Context describing a single RPC invocation.
 * @group Interceptors
 */
/** What admitted a call's peer (Rust `CallContext::admission`). */
export interface CallerAdmission {
    /** `internal` (this root) or `foreign` (another root). */
    origin: 'internal' | 'foreign';
    /** The root that vouches for the peer, hex; null when a foreign peer presented only a token. */
    root: string | null;
    /** What `root` and its issuers signed, exactly as signed. */
    claims: {
        attributes: Record<string, {
            type: 'bool' | 'int' | 'float' | 'string';
            value: unknown;
        }>;
        scopes: string[];
        tags: string[];
        credential_id: string | null;
        expires_at: number | null;
        /** Issuer keys, hex, leaf first; the last is the root. */
        issuers: string[];
    } | null;
    /** A foreign peer's grant. */
    granted: {
        roles: string[];
        attributes: Record<string, string>;
        expires_at: number;
    } | null;
}
export declare class CallContext {
    protected _callerLoader?: () => IrohTransport | undefined;
    /** Owned client transport on this exact handler connection, or undefined for HTTP.
     * Never dials or inherits incoming credentials or deadlines. */
    caller(): IrohTransport | undefined;
    service: string;
    method: string;
    callId: string;
    sessionId: string | undefined;
    /**
     * The transport's caller id: the iroh node id over QUIC (see
     * {@link provenance}). Distinct from {@link principal} when an
     * authenticator resolved one.
     */
    peer: string | undefined;
    /**
     * The verified caller: the authenticator's principal when it resolved
     * one, else {@link peer}. Attributes and `requires` are keyed by it.
     */
    principal: string | undefined;
    /** True only for native Iroh endpoint authentication, never an HTTP/WT auth callback. */
    readonly irohAuthenticated: boolean;
    /**
     * For a call a gateway forwarded on behalf of a user: the verified
     * identity ({@link principal} is then the user's `iss|sub` and
     * {@link peer} the gateway). `undefined` for a call made by the peer as
     * itself.
     */
    readonly onBehalfOf: ForwardedIdentity | undefined;
    /** Server side: reads this node's NodeConfig properties on first access. */
    protected _nodePropertiesLoader?: () => NodeProperties | undefined;
    protected _admissionLoader?: () => string | null | undefined;
    private _admission?;
    private _nodeProperties;
    private _tokenClaims;
    metadata: Record<string, string>;
    private _attributes;
    /** Server side: resolves `attributes` on first access when the call carried none. */
    protected _attributesLoader?: () => Record<string, string> | undefined;
    deadline: number | undefined;
    isStreaming: boolean;
    pattern: RpcPattern | undefined;
    idempotent: boolean;
    private _peerAddr;
    private _relayUrl;
    private _rttMicros;
    /**
     * Server side: reads the connection's selected path on first access to
     * `peerAddr` / `relayUrl` / `rttMicros` (one native call, only when
     * asked for).
     */
    protected _transport?: () => {
        peerAddr?: PeerAddr | null;
        relayUrl?: string | null;
        rttMicros?: number | null;
    } | null | undefined;
    constructor(init: {
        service: string;
        method: string;
        callId?: string;
        sessionId?: string;
        peer?: string;
        principal?: string;
        irohAuthenticated?: boolean;
        onBehalfOf?: ForwardedIdentity;
        nodeProperties?: NodeProperties;
        metadata?: Record<string, string>;
        attributes?: Record<string, string>;
        deadline?: number;
        isStreaming?: boolean;
        pattern?: RpcPattern;
        idempotent?: boolean;
        peerAddr?: PeerAddr;
        relayUrl?: string;
        rttMicros?: number;
    });
    /** The caller's attributes (admission / Gate 3), e.g. `aster.role`. */
    get attributes(): Record<string, string>;
    set attributes(v: Record<string, string>);
    /**
     * Who acted on behalf of {@link principal}: the forwarding gateway's node
     * id (also {@link peer}) for a gateway-forwarded token; for a caller-bound
     * token the token's `act.sub` (the peer's node id when it names none).
     * `undefined` for a call made by the peer as itself.
     */
    get actor(): string | undefined;
    /**
     * Every claim of the verified forwarded token, as signed (a provider
     * token's custom claims such as `tenant` included), deeply frozen;
     * `undefined` for a call without a verified forwarded token (Rust
     * `CallContext::token_claims`). Never take identity from unverified
     * metadata.
     */
    get tokenClaims(): Readonly<Record<string, unknown>> | undefined;
    /**
     * How the user signed in (the token's `amr`, e.g. `webauthn`, `pwd`,
     * `apikey`), for a forwarded call; empty otherwise.
     */
    get authMethods(): readonly string[];
    /**
     * Throw `PERMISSION_DENIED` unless the user signed in with `method` (one
     * of {@link authMethods}, e.g. `AMR_WEBAUTHN`). A call made by the peer as
     * itself carries no sign-in method and is refused too. Use it after
     * `requires` in methods that need a stronger sign-in.
     */
    requireAuthMethod(method: string): void;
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
    get admission(): CallerAdmission | undefined;
    get nodeProperties(): NodeProperties;
    /** One of this node's NodeConfig attributes, by key (see {@link nodeProperties}). */
    nodeAttribute(key: string): NodeAttribute | undefined;
    private _loadTransport;
    /**
     * Peer's UDP `{ host, port }` when the selected QUIC path is direct.
     * `undefined` when the call is being relayed.
     */
    get peerAddr(): PeerAddr | undefined;
    set peerAddr(v: PeerAddr | undefined);
    /**
     * Relay server URL when the selected path goes through a relay.
     * `undefined` for direct paths. The peer's own IP is not visible
     * through a relay path.
     */
    get relayUrl(): string | undefined;
    set relayUrl(v: string | undefined);
    /**
     * Round-trip-time for the selected path in microseconds, or
     * `undefined` if not yet measured.
     */
    get rttMicros(): number | undefined;
    set rttMicros(v: number | undefined);
    /**
     * Aborted when the call is cancelled on the server: the peer cancelled or
     * went away, or the deadline (enforced by Rust) passed. Pass it to work
     * the handler starts (`fetch`, timers, child calls). Outside a dispatched
     * call it never aborts.
     */
    get signal(): AbortSignal;
    /**
     * How the transport learned {@link peer}: `iroh_authenticated` (the QUIC
     * handshake proved the node id) or `other` (any other transport: treat the
     * id as a hint, never as an authority).
     */
    get provenance(): PeerProvenance;
    /**
     * Whether the call is over before the handler finished: the peer
     * cancelled it, the stream failed under it, or its deadline passed.
     */
    isCancelled(): boolean;
    /**
     * Resolves once {@link isCancelled} becomes true (never for a call that
     * completes normally). Race it against long work for an early exit:
     * `await Promise.race([work(ctx.signal), ctx.cancelled()])`.
     */
    cancelled(): Promise<void>;
    /** Seconds until deadline, or undefined if no deadline set. */
    get remainingSeconds(): number | undefined;
    /** True if deadline has passed. */
    get expired(): boolean;
    /**
     * Return the CallContext for the RPC currently being dispatched, or
     * ``undefined`` when called outside a handler invocation.
     */
    static current(): CallContext | undefined;
    /**
     * Run ``fn`` with this CallContext installed as the current async-local
     * context. Used by the server dispatcher; application code normally uses
     * {@link CallContext.current} to read the context.
     */
    static runWith<R>(ctx: CallContext, fn: () => R): R;
}
/**
 * Return true if ``handler`` declares more than one positional parameter,
 * which we take as a signal that it expects a ``CallContext`` as the
 * second argument. TypeScript erases types at runtime, so we cannot
 * inspect the exact parameter type; ``Function.length`` is the only
 * signal available.
 */
export declare function handlerAcceptsCtx(handler: Function): boolean;
/**
 * Base interceptor interface.
 * @group Interceptors
 */
export interface Interceptor {
    onRequest?(ctx: CallContext, request: unknown): Promise<unknown>;
    onResponse?(ctx: CallContext, response: unknown): Promise<unknown>;
    onError?(ctx: CallContext, error: RpcError): Promise<RpcError | null>;
}
/** Convert relative deadline (seconds) to absolute Unix seconds, or undefined. */
export declare function deadlineFromRelativeSecs(secs: number): number | undefined;
/** Build a CallContext from common parameters. */
export declare function buildCallContext(opts: {
    service: string;
    method: string;
    metadata?: Record<string, string>;
    deadlineSecs?: number;
    peer?: string;
    isStreaming?: boolean;
    pattern?: RpcPattern;
    idempotent?: boolean;
    callId?: string;
    sessionId?: string;
    attributes?: Record<string, string>;
    peerAddr?: PeerAddr;
    relayUrl?: string;
    rttMicros?: number;
}): CallContext;
/** Apply request interceptors in order. */
export declare function applyRequestInterceptors(interceptors: Interceptor[], ctx: CallContext, request: unknown): Promise<unknown>;
/** Apply response interceptors in order. */
export declare function applyResponseInterceptors(interceptors: Interceptor[], ctx: CallContext, response: unknown): Promise<unknown>;
/** Apply error interceptors in reverse order (LIFO). */
export declare function applyErrorInterceptors(interceptors: Interceptor[], ctx: CallContext, error: RpcError): Promise<RpcError | null>;
/** Normalize any error into an RpcError. */
export declare function normalizeError(error: unknown): RpcError;
//# sourceMappingURL=base.d.ts.map