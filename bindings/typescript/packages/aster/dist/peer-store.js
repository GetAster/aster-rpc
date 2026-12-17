/**
 * aster/peer-store -- the admission-record view the delegated admission
 * handler (`trust/delegated.ts`) uses, backed by the Rust Gate-0
 * {@link PeerAdmissionStore}.
 *
 * There is one store: admitting a peer here admits it into the gate's store,
 * so it passes Gate 0 on the RPC ALPN; its attributes feed RPC
 * authorization; expiry is enforced by Rust.
 *
 * Config: ASTER_PEER_TTL_S env var (default 86400 = 24h) caps how long a
 * peer stays admitted.
 */
import { PeerAdmissionStore } from './gate.js';
/** Server-side upper bound on peer admission lifetime (seconds). */
export const PEER_TTL_S = (() => {
    if (typeof process !== 'undefined' && process.env?.ASTER_PEER_TTL_S) {
        return parseFloat(process.env.ASTER_PEER_TTL_S);
    }
    return 86400;
})();
const _REAPER_INTERVAL_MS = 300_000;
/** Create a PeerAdmission with defaults for optional fields. */
export function createPeerAdmission(opts) {
    return {
        endpointId: opts.endpointId,
        handle: opts.handle ?? '',
        attributes: opts.attributes ?? new Map(),
        admittedAt: opts.admittedAt ?? Date.now() / 1000,
        expiresAt: opts.expiresAt ?? 0,
        admissionPath: opts.admissionPath ?? '',
    };
}
/**
 * Admission records over the Rust {@link PeerAdmissionStore}.
 */
export class PeerAttributeStore {
    store;
    reaperTimer = null;
    constructor(store = new PeerAdmissionStore()) {
        this.store = store;
    }
    /** Record a successful admission (admits the peer through Gate 0). */
    admit(admission) {
        const ttlEnd = (admission.admittedAt + PEER_TTL_S) * 1000;
        const credEnd = admission.expiresAt > 0 ? admission.expiresAt * 1000 : Infinity;
        this.store.admit(admission.endpointId, {
            attributes: admission.attributes,
            expiresAt: Math.max(0, Math.floor(Math.min(ttlEnd, credEnd))),
            source: admission.admissionPath === 'aster.admission' ? 'attestation' : 'manual',
        });
    }
    /** The unexpired admission of a peer, if any. */
    get(endpointId) {
        const a = this.store.get(endpointId);
        if (!a)
            return undefined;
        return {
            endpointId: a.peer,
            handle: '',
            attributes: new Map(Object.entries(a.attributes)),
            admittedAt: a.admittedAt.getTime() / 1000,
            expiresAt: a.expiresAt ? a.expiresAt.getTime() / 1000 : 0,
            admissionPath: a.source === 'attestation' ? 'aster.admission' : 'manual',
        };
    }
    /** Remove a peer (revocation). */
    remove(endpointId) {
        this.store.revoke(endpointId);
    }
    /** Attributes of an unexpired admission, or an empty map. */
    getAttributes(endpointId) {
        try {
            return new Map(Object.entries(this.store.attributes(endpointId)));
        }
        catch {
            return new Map(); // not a node id: never admitted
        }
    }
    /** Remove all expired entries. Returns count removed. */
    sweepExpired() {
        return this.store.pruneExpired();
    }
    get peerCount() {
        return this.store.size;
    }
    /** Start background pruning (call once at server start). */
    startReaper() {
        if (this.reaperTimer != null)
            return;
        this.reaperTimer = setInterval(() => this.sweepExpired(), _REAPER_INTERVAL_MS);
        this.reaperTimer.unref?.();
    }
    /** Stop background pruning. */
    stopReaper() {
        if (this.reaperTimer != null) {
            clearInterval(this.reaperTimer);
            this.reaperTimer = null;
        }
    }
}
//# sourceMappingURL=peer-store.js.map