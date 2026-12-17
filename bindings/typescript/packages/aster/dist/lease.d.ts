/**
 * Single-owner fenced leases (Rust `aster::lease`).
 *
 * The *grant* is a cheap CAS at a serializer plus a TTL; correctness comes
 * from the *fence*: every protected action carries `(resource, epoch)` and
 * the resource rejects anything that is not the current epoch from the
 * current holder.
 *
 * ```ts
 * const serializer = new MemorySerializer();
 * const outcome = await serializer.acquire('tree/42', node.id, { ttlMs: 30_000 });
 * if (outcome.granted) {
 *   await using lease = outcome.lease;       // released on scope exit
 *   const fence = lease.fence();             // take at send time; null = stop
 *   if (fence) serializer.mutateFenced(fence, node.id, () => write());
 * } else {
 *   // back off; outcome.snapshot.remainingMs is a hint
 * }
 * ```
 *
 * Renewal runs in Rust; {@link Lease.fence} returns `null` once the holder
 * must stop (released, fenced, lost, or past its self-limit).
 *
 * Backends: {@link MemorySerializer} (in-process reference),
 * {@link GrantorSerializer} (a remote designated grantor, `node.leaseGrantor(id)`;
 * serve one with `node.serveLeaseGrantor(serializer)`) and
 * {@link ForeignLeaseSerializer} (your own JavaScript {@link LeaseBackend},
 * driven by Rust over upcalls — see `upcalls.ts`). Enforcement in
 * JavaScript: {@link ForeignFencedResource} over your
 * {@link FencedResource}, or {@link leaseTransition} / {@link checkFence}
 * applied under your own lock. Authorization: {@link MemorySerializer.setAuthorizer}
 * or the `authorizer` option of {@link ForeignLeaseSerializer}.
 */
import type { FenceRejection as NativeFenceRejection, GrantorSerializer as NativeGrantorSerializer, LeaseHandle as NativeLeaseHandle, MemorySerializer as NativeMemorySerializer } from '@aster-rpc/transport';
import type { NodeId } from './node.js';
import { type UpcallContext, type Upcalls } from './upcalls.js';
/**
 * The fencing token for a protected action. `holder` is the node id the
 * epoch was issued to — bind it to the *authenticated* writer.
 * @group Lease
 */
export interface Fence {
    resource: string;
    epoch: number;
    holder: string;
}
/** Advisory view of a serializer row (stale the moment it returns). @group Lease */
export interface LeaseSnapshot {
    resource: string;
    epoch: number;
    holder?: string;
    held: boolean;
    /** Serializer-local hint of ms until expiry; absent when free. */
    remainingMs?: number;
}
/** Holder-side timing (defaults: ttl 30 000, renew 10 000, margin 1 000 ms). @group Lease */
export interface LeaseOptions {
    ttlMs?: number;
    /** Must fit inside `ttlMs - holderMarginMs`. */
    renewIntervalMs?: number;
    /** Subtracted from `ttlMs` for the holder's self-limit. */
    holderMarginMs?: number;
}
/** Why a transition was refused. @group Lease */
export type DenyReason = 'held_by_other' | 'epoch_mismatch' | 'not_holder' | 'expired' | 'not_held' | 'unauthorized';
/** Holder-side lease status. @group Lease */
export type LeaseStatus = 'held' | 'released' | 'fenced' | 'lost';
/** The result of an acquire attempt. @group Lease */
export type AcquireOutcome = {
    granted: true;
    lease: Lease;
} | {
    granted: false;
    reason: DenyReason;
    snapshot: LeaseSnapshot;
};
/** The result of one transition at a serializer. @group Lease */
export interface TransitionOutcome {
    kind: 'granted' | 'renewed' | 'released' | 'revoked' | 'denied';
    /** `granted`: the issued fence. */
    fence?: Fence;
    /** `denied`: why. */
    denyReason?: DenyReason;
    /** `denied`: the row after the decision. */
    snapshot?: LeaseSnapshot;
}
/** The durable fence fields of a serializer row. @group Lease */
export interface LeaseRowState {
    epoch: number;
    holder?: string;
    held: boolean;
    ttlMs: number;
}
/** A requested transition; `actor` is candidate / holder / authority. @group Lease */
export type LeaseOp = {
    kind: 'acquire';
    actor: string;
    ttlMs: number;
} | {
    kind: 'renew' | 'release';
    actor: string;
    epoch: number;
} | {
    kind: 'revoke';
    actor: string;
};
/** What the pure state machine decided. @group Lease */
export type LeaseTransition = {
    kind: 'apply';
    next: LeaseRowState;
    outcome: TransitionOutcome;
    resetGrant: boolean;
} | {
    kind: 'deny';
    denyReason: DenyReason;
};
/** Why the resource rejected a fenced action. @group Lease */
export type FenceRejectionKind = 'stale_epoch' | 'not_holder' | 'not_held' | 'future_epoch';
/**
 * A protected action was rejected by the fence. Never routine — surface it
 * (metric + audit); never retry silently. `future_epoch` is a
 * serializer-integrity alarm.
 * @group Lease
 */
export declare class FenceRejectedError extends Error {
    readonly name = "FenceRejectedError";
    readonly kind: FenceRejectionKind;
    readonly carried?: number;
    readonly current?: number;
    constructor(r: NativeFenceRejection);
    /**
     * A rejection to throw from a {@link FencedResource} (epochs for
     * `stale_epoch` / `future_epoch`). Usually you throw what
     * {@link checkFence} returned instead.
     */
    static of(kind: FenceRejectionKind, carried?: number, current?: number): FenceRejectedError;
}
/**
 * A held lease: renewed in the background (in Rust), fence gated by the
 * self-limit. `await using` / {@link Lease.release} hands off cleanly;
 * dropping it without releasing lets the lease lapse by TTL.
 * @group Lease
 */
export declare class Lease implements AsyncDisposable {
    /** @internal */
    readonly native: NativeLeaseHandle;
    /** @internal */
    constructor(
    /** @internal */
    native: NativeLeaseHandle);
    get resource(): string;
    /** The epoch this lease was granted at. */
    get epoch(): number;
    /** The holder the epoch was issued to. */
    get holder(): string;
    get status(): LeaseStatus;
    /**
     * The fence for a protected action, or `null` once the holder must stop.
     * Take it at send time; never cache it across awaits.
     */
    fence(): Fence | null;
    /**
     * Status changes from now on: each new status, ending after the first
     * terminal one (`released` / `fenced` / `lost`).
     */
    statusChanges(): AsyncGenerator<LeaseStatus, void, undefined>;
    /**
     * Graceful release: stop renewing, then RELEASE at the serializer (which
     * advances the fence, so this holder's in-flight writes are rejected from
     * here on). Idempotent.
     */
    release(): Promise<void>;
    /**
     * Stop renewing and return the fence for exactly one final operation,
     * **without** releasing at the serializer; `null` when the fence is no
     * longer usable.
     */
    stopRenewing(): Fence | null;
    [Symbol.asyncDispose](): Promise<void>;
}
/** A lease backend. @group Lease */
export interface LeaseSerializer {
    /** Advisory snapshot of `resource`. */
    snapshot(resource: string): Promise<LeaseSnapshot>;
}
/**
 * The reference in-memory lease serializer (also what a designated grantor
 * serves). Expiry runs on this process's clock.
 * @group Lease
 */
export declare class MemorySerializer implements LeaseSerializer {
    /** @internal */
    readonly native: NativeMemorySerializer;
    constructor();
    /** One ACQUIRE CAS for `holder` (usually a node id). */
    acquire(resource: string, holder: NodeId | string, options?: LeaseOptions): Promise<AcquireOutcome>;
    snapshot(resource: string): Promise<LeaseSnapshot>;
    /** Apply one raw transition (tooling / tests; prefer {@link acquire}). */
    transition(resource: string, op: LeaseOp): Promise<TransitionOutcome>;
    /**
     * REVOKE: advances the fence unconditionally. Withdrawing *authority*
     * (e.g. a directory tombstone) is the caller's separate second step.
     */
    revoke(resource: string, authority: string): Promise<TransitionOutcome>;
    /**
     * Ask `authorizer` before every transition (ACQUIRE/RENEW need the lease
     * role, REVOKE the granting authority — your call); `null` removes it. A
     * refusal answers `denied: unauthorized`. The answer comes over upcall
     * kind `lease_authorize`: an error or timeout applies its failure mode
     * (fail-closed unless you set `fail_open` on `options.upcalls`). The
     * hook also guards transitions a grantor serves for this serializer.
     */
    setAuthorizer(authorizer: LeaseAuthorizer | LeaseAuthorizerFn | null, options?: {
        upcalls?: Upcalls;
    }): void;
    private authorizerHook;
    /** Simulate a restart: held rows get a fresh TTL; the fence never advances. */
    restart(): void;
    /**
     * Run `fn` under the serializer's lock iff the fence rule passes for
     * `writer` (the *authenticated* peer id — never a request field). Throws
     * {@link FenceRejectedError} without running `fn` otherwise. `fn` must be
     * synchronous and must not call back into this serializer.
     */
    mutateFenced<T>(fence: Fence, writer: NodeId | string, fn: () => T): T;
}
/**
 * A remote designated grantor (`aster.lease.Grantor`) as a lease backend —
 * from `node.leaseGrantor(grantorId)`. Every op is bound to this node's
 * authenticated identity.
 * @group Lease
 */
export declare class GrantorSerializer implements LeaseSerializer {
    /** @internal */
    readonly native: NativeGrantorSerializer;
    /** @internal */
    constructor(
    /** @internal */
    native: NativeGrantorSerializer);
    /** This node's id — the holder every grant is issued to. */
    get selfId(): NodeId;
    /** ACQUIRE `resource` at the grantor as this node. */
    acquire(resource: string, options?: LeaseOptions): Promise<AcquireOutcome>;
    snapshot(resource: string): Promise<LeaseSnapshot>;
    /** REVOKE as this node (the grantor gates it; by default `operator` role only). */
    revoke(resource: string): Promise<TransitionOutcome>;
}
/**
 * The normative lease state machine as a pure function — for a resource
 * that is its own serialization point: read the row, call this, apply
 * `next` in the same transaction.
 * @group Lease
 */
export declare function leaseTransition(row: LeaseRowState, expired: boolean, op: LeaseOp, resource: string): LeaseTransition;
/**
 * The fence rule (`epoch == row.epoch ∧ writer == row.holder ∧ row.held`),
 * evaluated against `row`. Returns the rejection, or `null` when `writer`
 * may act. Evaluate it inside the resource's own serialization point.
 * @group Lease
 */
export declare function checkFence(row: LeaseRowState, fence: Fence, writer: NodeId | string): FenceRejectedError | null;
/**
 * A lease backend implemented in JavaScript: the serialization point of the
 * lease rows (a database row, a file under a lock …). Apply the normative
 * state machine with {@link leaseTransition} inside one transaction. A
 * thrown error (or a timeout) is a backend fault, never a guessed outcome.
 * @group Lease
 */
export interface LeaseBackend {
    transition(resource: string, op: LeaseOp, ctx: UpcallContext): Promise<TransitionOutcome> | TransitionOutcome;
    snapshot(resource: string, ctx: UpcallContext): Promise<LeaseSnapshot> | LeaseSnapshot;
}
/** A lease authorization hook: may `op` be attempted? @group Lease */
export interface LeaseAuthorizer {
    authorize(op: LeaseOp, ctx: UpcallContext): Promise<boolean> | boolean;
}
/** {@link LeaseAuthorizer} as a bare function. @group Lease */
export type LeaseAuthorizerFn = (op: LeaseOp, ctx: UpcallContext) => Promise<boolean> | boolean;
/**
 * A resource that enforces the fence inside its own serialization point
 * (same transaction / lock / conditional write as the mutation). Throw a
 * {@link FenceRejectedError} (e.g. the one {@link checkFence} returned) to
 * refuse; any other error, or a timeout, leaves the outcome unknown.
 * @group Lease
 */
export interface FencedResource {
    mutate(fence: Fence, writer: string, op: Uint8Array, ctx: UpcallContext): Promise<Uint8Array | void> | Uint8Array | void;
}
/** Options for {@link ForeignLeaseSerializer}. @group Lease */
export interface ForeignLeaseSerializerOptions {
    /** The table to answer on (default: a private one, closed by `close()`). */
    upcalls?: Upcalls;
    /**
     * Ask this authorizer (asynchronously) before every transition; a
     * refusal answers `denied: unauthorized` with the backend's snapshot.
     */
    authorizer?: LeaseAuthorizer | LeaseAuthorizerFn;
}
/**
 * A lease serializer whose rows live in your JavaScript {@link LeaseBackend}.
 * Rust runs the holder side (acquire, background renewals, self-limit) and
 * asks the backend over upcalls; serve it to remote holders with
 * `node.serveLeaseGrantor(serializer)`. `close()` (or `using`) releases the
 * upcall handlers.
 * @group Lease
 */
export declare class ForeignLeaseSerializer implements LeaseSerializer, Disposable {
    /** @internal */
    readonly native: import('@aster-rpc/transport').ForeignLeaseSerializer;
    private readonly hook;
    constructor(backend: LeaseBackend, options?: ForeignLeaseSerializerOptions);
    /** The upcall table this serializer answers on. */
    get upcalls(): Upcalls;
    /** One ACQUIRE CAS for `holder`; renewals then run through the backend. */
    acquire(resource: string, holder: NodeId | string, options?: LeaseOptions): Promise<AcquireOutcome>;
    snapshot(resource: string): Promise<LeaseSnapshot>;
    /** Apply one raw transition through the backend (tooling / tests). */
    transition(resource: string, op: LeaseOp): Promise<TransitionOutcome>;
    /** REVOKE as `authority`. */
    revoke(resource: string, authority: string): Promise<TransitionOutcome>;
    /** Remove the handlers (and close a private table). Handles still renewing fail their renewals. */
    close(): void;
    [Symbol.dispose](): void;
}
/**
 * The outcome of a fenced write is unknown: the resource gave no answer
 * (error, timeout, shutdown). The write may or may not have happened —
 * a failure mode cannot apply to a write, so you decide (re-read, retry
 * idempotently, alert).
 * @group Lease
 */
export declare class FencedOutcomeUnknownError extends Error {
    readonly name = "FencedOutcomeUnknownError";
}
/**
 * A {@link FencedResource} implemented in JavaScript, driven through the
 * Rust `FencedResource` contract (upcall kind `fenced_mutate`).
 * @group Lease
 */
export declare class ForeignFencedResource implements Disposable {
    /** @internal */
    readonly native: import('@aster-rpc/transport').ForeignFencedResource;
    private readonly hook;
    constructor(resource: FencedResource, options?: {
        upcalls?: Upcalls;
    });
    get upcalls(): Upcalls;
    /**
     * Perform `op` under `fence` for `writer` (the *authenticated* peer).
     * Resolves to the resource's output; throws {@link FenceRejectedError}
     * when the fence was refused, {@link FencedOutcomeUnknownError} when
     * there was no answer.
     */
    mutate(fence: Fence, writer: NodeId | string, op: Uint8Array): Promise<Uint8Array>;
    close(): void;
    [Symbol.dispose](): void;
}
//# sourceMappingURL=lease.d.ts.map