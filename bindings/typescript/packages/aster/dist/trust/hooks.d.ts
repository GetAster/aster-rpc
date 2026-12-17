/**
 * The delegated-admission ALPN and the admit hook its handler calls.
 *
 * Gate 0 itself (which peer may use which ALPN) is decided in Rust — see
 * `GatePolicy` in `../gate.ts`. This module only names the delegated
 * admission ALPN and the narrow interface `handleDelegatedAdmissionConnection`
 * uses to admit a peer after a successful check. (The consumer and producer
 * admission ALPNs are retired: `AsterServer` admits peers with Enrollment.)
 */
import type { GatePolicy } from '../gate.js';
/** Admission ALPN for delegated enrollment. */
export declare const DELEGATED_ADMISSION_ALPN: Uint8Array;
/**
 * What a credential handler calls after admitting a peer. Implemented over a
 * Rust `GatePolicy` by {@link gateAdmitter}.
 */
export interface PeerAdmitter {
    /** Admit `endpointId` through Gate 0 (no-op if already admitted). */
    addPeer(endpointId: string): void;
    /** Revoke `endpointId`. */
    removePeer(endpointId: string): void;
}
/**
 * A {@link PeerAdmitter} over `gate`. `addPeer` never replaces an existing
 * record, so attributes / expiry a handler stored first are kept.
 */
export declare function gateAdmitter(gate: GatePolicy): PeerAdmitter;
//# sourceMappingURL=hooks.d.ts.map