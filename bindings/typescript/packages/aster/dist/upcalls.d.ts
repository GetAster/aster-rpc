/**
 * Upcalls — Rust asking JavaScript a question (plan D6 / R6).
 *
 * Several Rust extension points are implemented in JavaScript: a lease
 * backend ({@link ForeignLeaseSerializer}), a fenced resource
 * ({@link ForeignFencedResource}), the lease authorizer
 * (`MemorySerializer.setAuthorizer`), the topology `admitted` filter
 * ({@link AdmittedFilter}), the placement manager's providers
 * ({@link PlacementManager}), expose authorization (`Expose.exposeSocket`),
 * expose HTTP handlers (`Expose.exposeHttp`), edge route policies
 * (`Expose.serveRoutes`) and Gate 0 (`node.serveAdmissionUpcalls`). Rust cannot call a JavaScript
 * function directly, so each of them is an *upcall*: Rust emits a typed
 * event into an {@link Upcalls} table, the table runs your (async) handler
 * and answers by id.
 *
 * ```ts
 * const upcalls = new Upcalls({ policies: { lease_authorize: { timeoutMs: 500, failureMode: 'fail_open' } } });
 * const serializer = new ForeignLeaseSerializer(myBackend, { upcalls });
 * // … use it …
 * upcalls.close();
 * ```
 *
 * - **Timeouts and failure modes.** Every kind has a policy (default 5 s,
 *   fail-closed). A *decision* kind (lease authorize, topology admitted,
 *   expose authorize, Gate 0) never fails: without a usable answer (handler
 *   error, timeout, overload, close) Rust applies the failure mode —
 *   `fail_open` allows, `fail_closed` denies. Every other kind surfaces the
 *   failure as an error to its Rust caller.
 * - **Cancellation.** When Rust stops waiting (timeout, its caller gave up,
 *   {@link Upcalls.close}) the handler's {@link UpcallContext.signal} is
 *   aborted with an {@link UpcallCancelledError}; a late answer is ignored.
 * - **Ordering.** None: answers are matched by id, so a slow handler holds
 *   nothing else up.
 * - **Lifetime.** A table holds its callback until {@link Upcalls.close}
 *   (it never keeps the process alive on its own). Adapters created without
 *   an explicit `upcalls` own a private table that their `close()` closes.
 *
 * One handler per kind per table: two JavaScript lease backends need two
 * tables (or let each adapter create its own).
 * @module
 */
import type { RpcAuthenticator } from './http-listener.js';
import type { Upcalls as NativeUpcalls } from '@aster-rpc/transport';
/** Every upcall kind (the Rust `UpcallKind` codes). @group Upcalls */
export declare const UPCALL_KINDS: Readonly<{
    readonly cancel: 0;
    readonly lease_transition: 1;
    readonly lease_snapshot: 2;
    readonly lease_authorize: 3;
    readonly fenced_mutate: 4;
    readonly topology_admitted: 16;
    readonly topology_snapshot: 17;
    readonly placement_policy: 32;
    readonly placement_provision: 33;
    readonly expose_authorize: 48;
    readonly expose_http: 49;
    readonly expose_route_policy: 50;
    readonly admission_connect: 64;
    readonly admission_handshake: 65;
    readonly rpc_authenticate: 80;
}>;
/** An upcall kind other than `cancel`. @group Upcalls */
export type UpcallKindName = Exclude<keyof typeof UPCALL_KINDS, 'cancel'>;
/** Answer statuses of `respond`. @group Upcalls */
export declare const UPCALL_STATUS: Readonly<{
    readonly ok: 0;
    readonly error: 1;
    readonly unimplemented: 2;
}>;
/** Why Rust stopped waiting for an upcall. @group Upcalls */
export type UpcallCancelReason = 'timeout' | 'abandoned' | 'shutdown';
/** The answer Rust uses for a decision kind without a usable answer. @group Upcalls */
export type UpcallFailureMode = 'fail_open' | 'fail_closed';
/** Timeout and failure mode for one kind (failure mode: decision kinds only). @group Upcalls */
export interface UpcallPolicy {
    timeoutMs?: number;
    failureMode?: UpcallFailureMode;
}
/** Options for {@link Upcalls}. @group Upcalls */
export interface UpcallsOptions {
    /**
     * Most upcalls queued for JavaScript and not yet taken (default 1024).
     * Beyond it upcalls are refused at once (decisions fall back to their
     * failure mode, other kinds fail).
     */
    capacity?: number;
    /** Policy for kinds without their own (default 5 000 ms, fail-closed). */
    defaultPolicy?: UpcallPolicy;
    /** Per-kind policies. */
    policies?: Partial<Record<UpcallKindName, UpcallPolicy>>;
}
/** What a handler gets besides the request. @group Upcalls */
export interface UpcallContext {
    readonly invocationId: number;
    readonly kind: UpcallKindName;
    /**
     * Aborted (reason: an {@link UpcallCancelledError}) when Rust stops
     * waiting — its timeout passed, its caller gave up, or the table closed.
     */
    readonly signal: AbortSignal;
    /** When Rust stops waiting. */
    readonly deadline: Date;
}
/** The abort reason of {@link UpcallContext.signal}. @group Upcalls */
export declare class UpcallCancelledError extends Error {
    readonly reason: UpcallCancelReason;
    readonly name = "UpcallCancelledError";
    constructor(reason: UpcallCancelReason);
}
/** Delivery counters of an {@link Upcalls} table. @group Upcalls */
export interface UpcallStats {
    delivered: number;
    refused: number;
    tsfnCalls: number;
    tsfnCallbacks: number;
    tsfnFailures: number;
    watchdogRescues: number;
    queued: number;
    pending: number;
    /** Handlers currently running. */
    running: number;
}
/**
 * A raw handler's answer may carry a hook run once its answer was
 * delivered (`true`) or dropped (`false`: Rust stopped waiting first), e.g.
 * an HTTP handler's streamed body, which may only be written after the
 * response head went out.
 * @internal
 */
export declare const AFTER_RESPOND: unique symbol;
/** @internal */
export type AfterRespond = (delivered: boolean) => void | Promise<void>;
/**
 * A raw handler: gets the decoded native request object, returns the
 * native response object (encoded by the kind's UCv1 response codec).
 * @internal
 */
export type RawUpcallHandler = (request: never, ctx: UpcallContext) => unknown;
/**
 * One upcall table: the events Rust's adapters issue, the handlers that
 * answer them, and the per-kind policies.
 * @group Upcalls
 */
export declare class Upcalls implements Disposable {
    /** @internal */
    readonly native: NativeUpcalls;
    private readonly handlers;
    private readonly running;
    constructor(options?: UpcallsOptions);
    /** Install fail-closed authentication for every HTTP/WT RPC. */
    serveRpcAuthenticator(authenticate: RpcAuthenticator): () => void;
    /** Set `kind`'s policy (unset fields keep their current value). */
    setPolicy(kind: UpcallKindName, policy: UpcallPolicy): void;
    /** Set the policy for kinds without their own. */
    setDefaultPolicy(policy: UpcallPolicy): void;
    /** The policy `kind` runs under. */
    policy(kind: UpcallKindName): Required<UpcallPolicy>;
    /** Upcalls waiting for an answer. */
    get pendingCount(): number;
    get closed(): boolean;
    stats(): UpcallStats;
    /**
     * Fail every pending upcall (decisions fall back to their failure mode),
     * refuse later ones, abort running handlers and release the callback.
     * Idempotent.
     */
    close(): void;
    [Symbol.dispose](): void;
    /**
     * Install the handler for `kind`; returns its uninstaller. Throws when the
     * kind already has one (use another table).
     * @internal
     */
    handle(kind: UpcallKindName, handler: RawUpcallHandler): () => void;
    /** `false` = nobody waits any more (cancelled / timed out): ignore. */
    private respond;
    private onEvents;
    private run;
}
/**
 * Resolve the table an adapter runs on: the caller's, or a private one the
 * adapter owns (and closes).
 * @internal
 */
export declare function adapterTable(upcalls: Upcalls | undefined): {
    upcalls: Upcalls;
    owned: boolean;
};
/**
 * Decode one UCv1 upcall message (a `conformance/vectors/upcalls.json` type
 * name) into its native object form. Throws on non-canonical input.
 * @group Upcalls
 */
export declare function upcallCodecDecode(typeName: string, bytes: Uint8Array): unknown;
/**
 * Encode a native-form object as the UCv1 message `typeName` (inverse of
 * {@link upcallCodecDecode}).
 * @group Upcalls
 */
export declare function upcallCodecEncode(typeName: string, value: unknown): Uint8Array;
//# sourceMappingURL=upcalls.d.ts.map