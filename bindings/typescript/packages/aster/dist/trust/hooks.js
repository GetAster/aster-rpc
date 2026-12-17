/**
 * The delegated-admission ALPN and the admit hook its handler calls.
 *
 * Gate 0 itself (which peer may use which ALPN) is decided in Rust — see
 * `GatePolicy` in `../gate.ts`. This module only names the delegated
 * admission ALPN and the narrow interface `handleDelegatedAdmissionConnection`
 * uses to admit a peer after a successful check. (The consumer and producer
 * admission ALPNs are retired: `AsterServer` admits peers with Enrollment.)
 */
const _encoder = new TextEncoder();
/** Admission ALPN for delegated enrollment. */
export const DELEGATED_ADMISSION_ALPN = _encoder.encode('aster.admission');
/**
 * A {@link PeerAdmitter} over `gate`. `addPeer` never replaces an existing
 * record, so attributes / expiry a handler stored first are kept.
 */
export function gateAdmitter(gate) {
    return {
        addPeer(endpointId) {
            if (!gate.isAdmitted(endpointId))
                gate.admit(endpointId, { source: 'credential' });
        },
        removePeer(endpointId) {
            gate.revoke(endpointId);
        },
    };
}
//# sourceMappingURL=hooks.js.map