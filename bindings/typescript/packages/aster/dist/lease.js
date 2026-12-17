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
import { loadNative } from './native.js';
import { adapterTable } from './upcalls.js';
/**
 * A protected action was rejected by the fence. Never routine — surface it
 * (metric + audit); never retry silently. `future_epoch` is a
 * serializer-integrity alarm.
 * @group Lease
 */
export class FenceRejectedError extends Error {
    name = 'FenceRejectedError';
    kind;
    carried;
    current;
    constructor(r) {
        super(r.message);
        this.kind = r.kind;
        if (r.carried != null)
            this.carried = r.carried;
        if (r.current != null)
            this.current = r.current;
    }
    /**
     * A rejection to throw from a {@link FencedResource} (epochs for
     * `stale_epoch` / `future_epoch`). Usually you throw what
     * {@link checkFence} returned instead.
     */
    static of(kind, carried, current) {
        return new FenceRejectedError({
            kind,
            ...(carried != null ? { carried } : {}),
            ...(current != null ? { current } : {}),
            message: `fence rejected: ${kind}${carried != null ? ` (carried ${carried}, current ${current})` : ''}`,
        });
    }
}
function snapshotOut(s) {
    return {
        resource: s.resource,
        epoch: s.epoch,
        ...(s.holder != null ? { holder: s.holder } : {}),
        held: s.held,
        ...(s.remainingMs != null ? { remainingMs: s.remainingMs } : {}),
    };
}
function transitionOut(o) {
    return {
        kind: o.kind,
        ...(o.fence ? { fence: { ...o.fence } } : {}),
        ...(o.denyReason ? { denyReason: o.denyReason } : {}),
        ...(o.snapshot ? { snapshot: snapshotOut(o.snapshot) } : {}),
    };
}
function acquireOut(r) {
    if (r instanceof loadNative().LeaseHandle) {
        return { granted: true, lease: new Lease(r) };
    }
    const denied = r;
    return { granted: false, reason: denied.reason, snapshot: snapshotOut(denied.snapshot) };
}
/**
 * A held lease: renewed in the background (in Rust), fence gated by the
 * self-limit. `await using` / {@link Lease.release} hands off cleanly;
 * dropping it without releasing lets the lease lapse by TTL.
 * @group Lease
 */
export class Lease {
    native;
    /** @internal */
    constructor(
    /** @internal */
    native) {
        this.native = native;
    }
    get resource() {
        return this.native.resource;
    }
    /** The epoch this lease was granted at. */
    get epoch() {
        return this.native.epoch;
    }
    /** The holder the epoch was issued to. */
    get holder() {
        return this.native.holder;
    }
    get status() {
        return this.native.status;
    }
    /**
     * The fence for a protected action, or `null` once the holder must stop.
     * Take it at send time; never cache it across awaits.
     */
    fence() {
        return this.native.fence();
    }
    /**
     * Status changes from now on: each new status, ending after the first
     * terminal one (`released` / `fenced` / `lost`).
     */
    async *statusChanges() {
        for await (const s of this.native.statusChanges())
            yield s;
    }
    /**
     * Graceful release: stop renewing, then RELEASE at the serializer (which
     * advances the fence, so this holder's in-flight writes are rejected from
     * here on). Idempotent.
     */
    release() {
        return this.native.release();
    }
    /**
     * Stop renewing and return the fence for exactly one final operation,
     * **without** releasing at the serializer; `null` when the fence is no
     * longer usable.
     */
    stopRenewing() {
        return this.native.stopRenewing();
    }
    async [Symbol.asyncDispose]() {
        await this.release();
    }
}
/**
 * The reference in-memory lease serializer (also what a designated grantor
 * serves). Expiry runs on this process's clock.
 * @group Lease
 */
export class MemorySerializer {
    /** @internal */
    native;
    constructor() {
        this.native = new (loadNative().MemorySerializer)();
    }
    /** One ACQUIRE CAS for `holder` (usually a node id). */
    async acquire(resource, holder, options) {
        return acquireOut(await this.native.acquire(resource, holder, options));
    }
    async snapshot(resource) {
        return snapshotOut(await this.native.snapshot(resource));
    }
    /** Apply one raw transition (tooling / tests; prefer {@link acquire}). */
    async transition(resource, op) {
        return transitionOut(await this.native.transition(resource, op));
    }
    /**
     * REVOKE: advances the fence unconditionally. Withdrawing *authority*
     * (e.g. a directory tombstone) is the caller's separate second step.
     */
    async revoke(resource, authority) {
        return transitionOut(await this.native.revoke(resource, authority));
    }
    /**
     * Ask `authorizer` before every transition (ACQUIRE/RENEW need the lease
     * role, REVOKE the granting authority — your call); `null` removes it. A
     * refusal answers `denied: unauthorized`. The answer comes over upcall
     * kind `lease_authorize`: an error or timeout applies its failure mode
     * (fail-closed unless you set `fail_open` on `options.upcalls`). The
     * hook also guards transitions a grantor serves for this serializer.
     */
    setAuthorizer(authorizer, options = {}) {
        this.authorizerHook?.close();
        this.authorizerHook = undefined;
        if (!authorizer) {
            this.native.setAuthorizer(null);
            return;
        }
        const hook = authorizerHook(authorizer, options.upcalls);
        this.native.setAuthorizer(hook.upcalls.native);
        this.authorizerHook = hook;
    }
    authorizerHook;
    /** Simulate a restart: held rows get a fresh TTL; the fence never advances. */
    restart() {
        this.native.restart();
    }
    /**
     * Run `fn` under the serializer's lock iff the fence rule passes for
     * `writer` (the *authenticated* peer id — never a request field). Throws
     * {@link FenceRejectedError} without running `fn` otherwise. `fn` must be
     * synchronous and must not call back into this serializer.
     */
    mutateFenced(fence, writer, fn) {
        let result;
        const rejection = this.native.mutateFenced(fence, writer, () => {
            result = fn();
        });
        if (rejection)
            throw new FenceRejectedError(rejection);
        return result;
    }
}
/**
 * A remote designated grantor (`aster.lease.Grantor`) as a lease backend —
 * from `node.leaseGrantor(grantorId)`. Every op is bound to this node's
 * authenticated identity.
 * @group Lease
 */
export class GrantorSerializer {
    native;
    /** @internal */
    constructor(
    /** @internal */
    native) {
        this.native = native;
    }
    /** This node's id — the holder every grant is issued to. */
    get selfId() {
        return this.native.selfId;
    }
    /** ACQUIRE `resource` at the grantor as this node. */
    async acquire(resource, options) {
        return acquireOut(await this.native.acquire(resource, options));
    }
    async snapshot(resource) {
        return snapshotOut(await this.native.snapshot(resource));
    }
    /** REVOKE as this node (the grantor gates it; by default `operator` role only). */
    async revoke(resource) {
        return transitionOut(await this.native.revoke(resource));
    }
}
/**
 * The normative lease state machine as a pure function — for a resource
 * that is its own serialization point: read the row, call this, apply
 * `next` in the same transaction.
 * @group Lease
 */
export function leaseTransition(row, expired, op, resource) {
    const t = loadNative().leaseTransition(row, expired, op, resource);
    if (t.kind === 'deny')
        return { kind: 'deny', denyReason: t.denyReason };
    return { kind: 'apply', next: t.next, outcome: transitionOut(t.outcome), resetGrant: t.resetGrant };
}
/**
 * The fence rule (`epoch == row.epoch ∧ writer == row.holder ∧ row.held`),
 * evaluated against `row`. Returns the rejection, or `null` when `writer`
 * may act. Evaluate it inside the resource's own serialization point.
 * @group Lease
 */
export function checkFence(row, fence, writer) {
    const r = loadNative().leaseCheckFence(row, fence, writer);
    return r ? new FenceRejectedError(r) : null;
}
function opOut(o) {
    switch (o.kind) {
        case 'acquire':
            return { kind: 'acquire', actor: o.actor, ttlMs: o.ttlMs ?? 0 };
        case 'renew':
        case 'release':
            return { kind: o.kind, actor: o.actor, epoch: o.epoch ?? 0 };
        default:
            return { kind: 'revoke', actor: o.actor };
    }
}
function hookOf(upcalls, install) {
    const { upcalls: u, owned } = adapterTable(upcalls);
    let removers;
    try {
        removers = install(u);
    }
    catch (e) {
        if (owned)
            u.close();
        throw e;
    }
    return {
        upcalls: u,
        close() {
            for (const r of removers)
                r();
            if (owned)
                u.close();
        },
    };
}
function authorizerHook(authorizer, upcalls) {
    const fn = typeof authorizer === 'function' ? authorizer : (op, ctx) => authorizer.authorize(op, ctx);
    return hookOf(upcalls, (u) => [
        u.handle('lease_authorize', (async (req, ctx) => ({
            allowed: (await fn(opOut(req.op), ctx)) === true,
        }))),
    ]);
}
/**
 * A lease serializer whose rows live in your JavaScript {@link LeaseBackend}.
 * Rust runs the holder side (acquire, background renewals, self-limit) and
 * asks the backend over upcalls; serve it to remote holders with
 * `node.serveLeaseGrantor(serializer)`. `close()` (or `using`) releases the
 * upcall handlers.
 * @group Lease
 */
export class ForeignLeaseSerializer {
    /** @internal */
    native;
    hook;
    constructor(backend, options = {}) {
        const authorizer = options.authorizer;
        const fn = authorizer == null
            ? undefined
            : typeof authorizer === 'function'
                ? authorizer
                : (op, ctx) => authorizer.authorize(op, ctx);
        this.hook = hookOf(options.upcalls, (u) => {
            const removers = [
                u.handle('lease_transition', (async (req, ctx) => backend.transition(req.resource, opOut(req.op), ctx))),
                u.handle('lease_snapshot', (async (req, ctx) => backend.snapshot(req.resource, ctx))),
            ];
            if (fn) {
                try {
                    removers.push(u.handle('lease_authorize', (async (req, ctx) => ({
                        allowed: (await fn(opOut(req.op), ctx)) === true,
                    }))));
                }
                catch (e) {
                    for (const r of removers)
                        r();
                    throw e;
                }
            }
            return removers;
        });
        this.native = new (loadNative().ForeignLeaseSerializer)(this.hook.upcalls.native, fn != null);
    }
    /** The upcall table this serializer answers on. */
    get upcalls() {
        return this.hook.upcalls;
    }
    /** One ACQUIRE CAS for `holder`; renewals then run through the backend. */
    async acquire(resource, holder, options) {
        return acquireOut(await this.native.acquire(resource, holder, options));
    }
    async snapshot(resource) {
        return snapshotOut(await this.native.snapshot(resource));
    }
    /** Apply one raw transition through the backend (tooling / tests). */
    async transition(resource, op) {
        return transitionOut(await this.native.transition(resource, op));
    }
    /** REVOKE as `authority`. */
    async revoke(resource, authority) {
        return transitionOut(await this.native.revoke(resource, authority));
    }
    /** Remove the handlers (and close a private table). Handles still renewing fail their renewals. */
    close() {
        this.hook.close();
    }
    [Symbol.dispose]() {
        this.close();
    }
}
/**
 * The outcome of a fenced write is unknown: the resource gave no answer
 * (error, timeout, shutdown). The write may or may not have happened —
 * a failure mode cannot apply to a write, so you decide (re-read, retry
 * idempotently, alert).
 * @group Lease
 */
export class FencedOutcomeUnknownError extends Error {
    name = 'FencedOutcomeUnknownError';
}
/**
 * A {@link FencedResource} implemented in JavaScript, driven through the
 * Rust `FencedResource` contract (upcall kind `fenced_mutate`).
 * @group Lease
 */
export class ForeignFencedResource {
    /** @internal */
    native;
    hook;
    constructor(resource, options = {}) {
        this.hook = hookOf(options.upcalls, (u) => [
            u.handle('fenced_mutate', (async (req, ctx) => {
                try {
                    const out = await resource.mutate({ ...req.fence }, req.writer, new Uint8Array(req.op), ctx);
                    return { kind: 'applied', output: Buffer.from(out ?? new Uint8Array()) };
                }
                catch (e) {
                    if (e instanceof FenceRejectedError) {
                        return { kind: e.kind, carried: e.carried ?? 0, current: e.current ?? 0 };
                    }
                    throw e;
                }
            })),
        ]);
        this.native = new (loadNative().ForeignFencedResource)(this.hook.upcalls.native);
    }
    get upcalls() {
        return this.hook.upcalls;
    }
    /**
     * Perform `op` under `fence` for `writer` (the *authenticated* peer).
     * Resolves to the resource's output; throws {@link FenceRejectedError}
     * when the fence was refused, {@link FencedOutcomeUnknownError} when
     * there was no answer.
     */
    async mutate(fence, writer, op) {
        const r = await this.native.mutate(fence, writer, Buffer.from(op.buffer, op.byteOffset, op.byteLength));
        if (r.kind === 'applied')
            return new Uint8Array(r.output ?? Buffer.alloc(0));
        if (r.kind === 'rejected')
            throw new FenceRejectedError(r.rejection);
        throw new FencedOutcomeUnknownError(r.error ?? 'no answer');
    }
    close() {
        this.hook.close();
    }
    [Symbol.dispose]() {
        this.close();
    }
}
//# sourceMappingURL=lease.js.map