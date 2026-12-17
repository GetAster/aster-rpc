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
export declare const PEER_TTL_S: number;
/** Record of a successful peer admission (credential-handler shape). */
export interface PeerAdmission {
    endpointId: string;
    handle: string;
    attributes: Map<string, string>;
    /** Epoch seconds. */
    admittedAt: number;
    /** Epoch seconds; 0 = no credential expiry (PEER_TTL_S still applies). */
    expiresAt: number;
    /** `"aster.admission"`, or `"manual"` for a peer admitted another way. */
    admissionPath: string;
}
/** Create a PeerAdmission with defaults for optional fields. */
export declare function createPeerAdmission(opts: Pick<PeerAdmission, 'endpointId'> & Partial<Omit<PeerAdmission, 'endpointId'>>): PeerAdmission;
/**
 * Admission records over the Rust {@link PeerAdmissionStore}.
 */
export declare class PeerAttributeStore {
    readonly store: PeerAdmissionStore;
    private reaperTimer;
    constructor(store?: PeerAdmissionStore);
    /** Record a successful admission (admits the peer through Gate 0). */
    admit(admission: PeerAdmission): void;
    /** The unexpired admission of a peer, if any. */
    get(endpointId: string): PeerAdmission | undefined;
    /** Remove a peer (revocation). */
    remove(endpointId: string): void;
    /** Attributes of an unexpired admission, or an empty map. */
    getAttributes(endpointId: string): Map<string, string>;
    /** Remove all expired entries. Returns count removed. */
    sweepExpired(): number;
    get peerCount(): number;
    /** Start background pruning (call once at server start). */
    startReaper(): void;
    /** Stop background pruning. */
    stopReaper(): void;
}
//# sourceMappingURL=peer-store.d.ts.map