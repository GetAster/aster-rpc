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
import { loadNative } from './native.js';
/** Every upcall kind (the Rust `UpcallKind` codes). @group Upcalls */
export const UPCALL_KINDS = Object.freeze({
    cancel: 0,
    lease_transition: 1,
    lease_snapshot: 2,
    lease_authorize: 3,
    fenced_mutate: 4,
    topology_admitted: 16,
    topology_snapshot: 17,
    placement_policy: 32,
    placement_provision: 33,
    expose_authorize: 48,
    expose_http: 49,
    expose_route_policy: 50,
    admission_connect: 64,
    admission_handshake: 65,
    rpc_authenticate: 80,
});
/** Answer statuses of `respond`. @group Upcalls */
export const UPCALL_STATUS = Object.freeze({ ok: 0, error: 1, unimplemented: 2 });
const CANCEL_REASONS = { 1: 'timeout', 2: 'abandoned', 3: 'shutdown' };
/** The abort reason of {@link UpcallContext.signal}. @group Upcalls */
export class UpcallCancelledError extends Error {
    reason;
    name = 'UpcallCancelledError';
    constructor(reason) {
        super(`upcall cancelled: ${reason}`);
        this.reason = reason;
    }
}
/**
 * A raw handler's answer may carry a hook run once its answer was
 * delivered (`true`) or dropped (`false`: Rust stopped waiting first), e.g.
 * an HTTP handler's streamed body, which may only be written after the
 * response head went out.
 * @internal
 */
export const AFTER_RESPOND = Symbol('aster.upcall.afterRespond');
let kindTable = null;
function kinds() {
    if (!kindTable)
        kindTable = new Map(loadNative().upcallKinds().map((k) => [k.code, k]));
    return kindTable;
}
const NAMES = Object.fromEntries(Object.entries(UPCALL_KINDS).map(([name, code]) => [code, name]));
function errorMessage(e) {
    if (e instanceof Error)
        return e.message || e.name;
    return String(e);
}
/**
 * One upcall table: the events Rust's adapters issue, the handlers that
 * answer them, and the per-kind policies.
 * @group Upcalls
 */
export class Upcalls {
    /** @internal */
    native;
    handlers = new Map();
    running = new Map();
    constructor(options = {}) {
        const native = loadNative();
        this.native = new native.Upcalls((events) => this.onEvents(events), options.capacity != null ? { capacity: options.capacity } : undefined);
        if (options.defaultPolicy)
            this.setDefaultPolicy(options.defaultPolicy);
        for (const [kind, policy] of Object.entries(options.policies ?? {})) {
            if (policy)
                this.setPolicy(kind, policy);
        }
    }
    /** Install fail-closed authentication for every HTTP/WT RPC. */
    serveRpcAuthenticator(authenticate) {
        if (this.closed)
            throw new Error('upcalls table is closed');
        return this.handle('rpc_authenticate', async (request, context) => {
            const identity = await authenticate(request, context);
            if (identity === null)
                return { accepted: false };
            if (!identity || typeof identity.principal !== 'string' || !identity.principal.length) {
                throw new TypeError('authentication requires a nonempty principal or null');
            }
            return { accepted: true, principal: identity.principal, attributes: identity.attributes ?? {} };
        });
    }
    /** Set `kind`'s policy (unset fields keep their current value). */
    setPolicy(kind, policy) {
        const code = UPCALL_KINDS[kind];
        if (code == null)
            throw new TypeError(`unknown upcall kind ${String(kind)}`);
        const current = this.native.policy(code);
        this.native.setPolicy(code, {
            timeoutMs: policy.timeoutMs ?? current.timeoutMs,
            failureMode: policy.failureMode ?? current.failureMode,
        });
    }
    /** Set the policy for kinds without their own. */
    setDefaultPolicy(policy) {
        // The default is what a kind without its own policy reports; code 0
        // (cancel) never gets one.
        const current = this.native.policy(0);
        this.native.setDefaultPolicy({
            timeoutMs: policy.timeoutMs ?? current.timeoutMs,
            failureMode: policy.failureMode ?? current.failureMode,
        });
    }
    /** The policy `kind` runs under. */
    policy(kind) {
        return this.native.policy(UPCALL_KINDS[kind]);
    }
    /** Upcalls waiting for an answer. */
    get pendingCount() {
        return this.native.pendingCount;
    }
    get closed() {
        return this.native.closed;
    }
    stats() {
        return { ...this.native.stats(), running: this.running.size };
    }
    /**
     * Fail every pending upcall (decisions fall back to their failure mode),
     * refuse later ones, abort running handlers and release the callback.
     * Idempotent.
     */
    close() {
        this.native.close();
        for (const [id, ctrl] of this.running) {
            this.running.delete(id);
            ctrl.abort(new UpcallCancelledError('shutdown'));
        }
    }
    [Symbol.dispose]() {
        this.close();
    }
    /**
     * Install the handler for `kind`; returns its uninstaller. Throws when the
     * kind already has one (use another table).
     * @internal
     */
    handle(kind, handler) {
        const code = UPCALL_KINDS[kind];
        if (this.handlers.has(code)) {
            throw new Error(`upcall kind ${kind} already has a handler on this table (use another Upcalls)`);
        }
        this.handlers.set(code, handler);
        return () => {
            if (this.handlers.get(code) === handler)
                this.handlers.delete(code);
        };
    }
    /** `false` = nobody waits any more (cancelled / timed out): ignore. */
    respond(id, status, payload) {
        return this.native.respond(id, status, payload);
    }
    onEvents(events) {
        for (const ev of events) {
            if (ev.kind === UPCALL_KINDS.cancel) {
                const ctrl = this.running.get(ev.invocationId);
                if (ctrl) {
                    this.running.delete(ev.invocationId);
                    ctrl.abort(new UpcallCancelledError(CANCEL_REASONS[ev.cancelReason ?? 0] ?? 'abandoned'));
                }
                continue;
            }
            this.run(ev);
        }
    }
    run(ev) {
        const id = ev.invocationId;
        if (ev.error != null) {
            this.respond(id, UPCALL_STATUS.error, Buffer.from(ev.error));
            return;
        }
        const handler = this.handlers.get(ev.kind);
        const responseType = kinds().get(ev.kind)?.responseType;
        if (!handler || !responseType) {
            this.respond(id, UPCALL_STATUS.unimplemented);
            return;
        }
        const ctrl = new AbortController();
        this.running.set(id, ctrl);
        const ctx = {
            invocationId: id,
            kind: NAMES[ev.kind],
            signal: ctrl.signal,
            deadline: new Date(ev.deadlineUnixMs),
        };
        const done = (status, payload) => {
            if (this.running.get(id) === ctrl)
                this.running.delete(id);
            if (ctrl.signal.aborted)
                return false;
            return this.respond(id, status, payload);
        };
        let result;
        try {
            result = handler(ev.request, ctx);
        }
        catch (e) {
            done(UPCALL_STATUS.error, Buffer.from(errorMessage(e)));
            return;
        }
        Promise.resolve(result).then((value) => {
            let bytes;
            try {
                bytes = loadNative().upcallCodecEncode(responseType, value);
            }
            catch (e) {
                done(UPCALL_STATUS.error, Buffer.from(`invalid ${NAMES[ev.kind]} answer: ${errorMessage(e)}`));
                return;
            }
            const delivered = done(UPCALL_STATUS.ok, bytes);
            const after = value?.[AFTER_RESPOND];
            if (typeof after === 'function') {
                // Never let the hook's failure escape: its owner reports it.
                Promise.resolve()
                    .then(() => after(delivered))
                    .catch(() => { });
            }
        }, (e) => done(UPCALL_STATUS.error, Buffer.from(errorMessage(e))));
    }
}
/**
 * Resolve the table an adapter runs on: the caller's, or a private one the
 * adapter owns (and closes).
 * @internal
 */
export function adapterTable(upcalls) {
    return upcalls ? { upcalls, owned: false } : { upcalls: new Upcalls(), owned: true };
}
/**
 * Decode one UCv1 upcall message (a `conformance/vectors/upcalls.json` type
 * name) into its native object form. Throws on non-canonical input.
 * @group Upcalls
 */
export function upcallCodecDecode(typeName, bytes) {
    return loadNative().upcallCodecDecode(typeName, Buffer.from(bytes.buffer, bytes.byteOffset, bytes.byteLength));
}
/**
 * Encode a native-form object as the UCv1 message `typeName` (inverse of
 * {@link upcallCodecDecode}).
 * @group Upcalls
 */
export function upcallCodecEncode(typeName, value) {
    return new Uint8Array(loadNative().upcallCodecEncode(typeName, value));
}
//# sourceMappingURL=upcalls.js.map