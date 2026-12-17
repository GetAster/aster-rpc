/**
 * Gate 0 — connection-level peer admission, decided in Rust.
 *
 * {@link GatePolicy} wraps the Rust `GatePolicy`: the admission ALPNs
 * (by default `aster.admission` and the names core still reserves)
 * are open to every peer so it can present a credential; any other ALPN
 * needs a peer admitted into the gate's {@link PeerAdmissionStore} (or
 * `'open_dev'` mode). Rejected peers are closed with the gate's reject code
 * and reason. Attach a gate with `Node.start(config, { gate })` or
 * `node.setGate(gate)`; no JavaScript runs per connection.
 *
 * To decide in JavaScript instead, start a node with `enableHooks: true` and
 * no gate, and answer `node.admission()`:
 *
 * ```ts
 * for await (const req of node.admission()) {
 *   if (allowed(req.peer, req.alpn)) req.accept();
 *   else req.reject(403, 'not on the list');
 * }
 * ```
 *
 * `AsterServer` / `AsterClient` do not use a gate: with `[enrollment]`
 * configured, Enrollment owns Gate 0 (only enrolled peers connect);
 * without it the node is open. A gate is the low-level escape hatch for a
 * node you start and serve yourself (`Node.start` + `RpcServer.start`).
 */
import { loadNative } from './native.js';
function nativeAdmitOptions(o) {
    if (!o)
        return undefined;
    const attributes = o.attributes instanceof Map ? Object.fromEntries(o.attributes) : o.attributes;
    const expiresAtMs = o.expiresAt instanceof Date ? o.expiresAt.getTime() : o.expiresAt;
    return {
        attributes,
        expiresAtMs,
        ttlMs: o.ttlMs,
        ownerId: o.ownerId,
        source: o.source,
    };
}
function fromNativeAdmission(a) {
    return {
        peer: a.peer,
        ...(a.ownerId != null ? { ownerId: a.ownerId } : {}),
        attributes: { ...a.attributes },
        admittedAt: new Date(a.admittedAtMs),
        ...(a.expiresAtMs != null ? { expiresAt: new Date(a.expiresAtMs) } : {}),
        source: a.source,
    };
}
/**
 * Admitted peers (the Rust `PeerAdmissionStore`), with attributes and
 * expiry. A gate's store (`gate.store`) is the one Gate 0 consults:
 * admitting a peer there lets it past the gate.
 *
 * Peer ids are 64-hex node ids.
 * @group Trust
 */
export class PeerAdmissionStore {
    /** @internal */
    native;
    constructor(native) {
        this.native = native ?? new (loadNative().PeerAdmissionStore)();
    }
    /** Admit `peer`, replacing any previous record; `true` if one was replaced. */
    admit(peer, options) {
        return this.native.admit(peer, nativeAdmitOptions(options));
    }
    /** Revoke `peer`; `true` if a record was removed. New connections are gated. */
    revoke(peer) {
        return this.native.revoke(peer);
    }
    /** Whether `peer` holds an unexpired admission. */
    isAdmitted(peer) {
        return this.native.isAdmitted(peer);
    }
    /** The unexpired admission of `peer`, if any. */
    get(peer) {
        const a = this.native.get(peer);
        return a ? fromNativeAdmission(a) : undefined;
    }
    /** Attributes of an unexpired admission (empty when not admitted). */
    attributes(peer) {
        return { ...this.native.attributes(peer) };
    }
    /** Raw record count, including expired records not yet pruned. */
    get size() {
        return this.native.size;
    }
    /** Remove expired records; returns how many were removed. */
    pruneExpired() {
        return this.native.pruneExpired();
    }
}
/**
 * Gate-0 policy (the Rust `GatePolicy`). Changes apply to the next
 * admission decision of every node it is attached to.
 * @group Trust
 */
export class GatePolicy {
    /** @internal */
    native;
    constructor(options = {}) {
        const { store, ...rest } = options;
        this.native = new (loadNative().GatePolicy)(rest, store?.native);
    }
    /** A protected gate (the default). */
    static protected(options = {}) {
        return new GatePolicy({ ...options, mode: 'protected' });
    }
    /** An open (dev) gate: every peer passes. */
    static openDev(options = {}) {
        return new GatePolicy({ ...options, mode: 'open_dev' });
    }
    get mode() {
        return this.native.mode;
    }
    set mode(mode) {
        this.native.mode = mode;
    }
    /** The admitted-peer store this gate consults (shared, not a copy). */
    get store() {
        return new PeerAdmissionStore(this.native.store);
    }
    /** ALPNs open to un-admitted peers. */
    get admissionAlpns() {
        return this.native.admissionAlpns;
    }
    set admissionAlpns(alpns) {
        this.native.admissionAlpns = alpns;
    }
    /** Set the close code and reason sent to rejected peers. */
    setReject(code, reason) {
        this.native.setReject(code, reason);
    }
    /** Admit `peer` into this gate's store. */
    admit(peer, options) {
        return this.native.admit(peer, nativeAdmitOptions(options));
    }
    /** Revoke `peer`; new connections from it are gated. */
    revoke(peer) {
        return this.native.revoke(peer);
    }
    /** Whether `peer` holds an unexpired admission. */
    isAdmitted(peer) {
        return this.native.isAdmitted(peer);
    }
    /** Evaluate the gate for `(peer, alpn)` without connecting. */
    shouldAllow(peer, alpn) {
        const d = this.native.shouldAllow(peer, alpn);
        return {
            allow: d.allow,
            ...(d.errorCode != null ? { errorCode: d.errorCode } : {}),
            ...(d.reason != null ? { reason: d.reason } : {}),
        };
    }
}
//# sourceMappingURL=gate.js.map