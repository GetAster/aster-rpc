/**
 * aster/trust/delegated -- Delegated admission via @aster-issued enrollment tokens.
 *
 * Implements the `aster.admission` ALPN handler (Aster-trust-spec S3a).
 *
 * Protocol:
 *   1. Consumer sends: EnrollmentToken (JSON) + SigningKeyAttestation (JSON)
 *   2. Service verifies: attestation -> token -> service binding
 *   3. Service sends: AdmissionChallenge (32-byte nonce + service identity)
 *   4. Consumer sends: AdmissionProof (signature over challenge with root key)
 *   5. Service verifies: proof of possession
 *   6. Service admits with: {handle, roles}
 *
 * All crypto is ed25519. No network calls -- verification uses cached
 * attestations and the @aster root pubkey received at publish time.
 */
import type { PeerAdmitter } from './hooks.js';
import type { PeerAttributeStore } from '../peer-store.js';
/** Attestation binding a signing key to the @aster root key. */
export interface SigningKeyAttestation {
    signingPubkey: string;
    keyId: string;
    validFrom: number;
    validUntil: number;
    rootSignature: string;
}
/** @aster-issued token granting a consumer access to a service. */
export interface EnrollmentToken {
    consumerHandle: string;
    consumerPubkey: string;
    targetHandle: string;
    targetService: string;
    targetContractId: string;
    roles: string[];
    issuedAt: number;
    expiresAt: number;
    signingKeyId: string;
    signature: string;
}
/** Service-side policy for verifying delegated tokens. */
export interface DelegatedAdmissionPolicy {
    targetHandle: string;
    targetService: string;
    targetContractId: string;
    /** Hex-encoded @aster root public key -- the trust anchor. */
    asterRootPubkey: string;
}
/** Result of a successful delegated admission. */
export interface DelegatedAdmissionResult {
    admitted: boolean;
    handle: string;
    roles: string[];
    consumerPubkey: string;
}
/**
 * Verify a signing-key attestation against the @aster root pubkey.
 * Throws RpcError on failure.
 */
export declare function verifyAttestation(attestation: SigningKeyAttestation, opts: {
    asterRootPubkeyHex: string;
    now?: number;
}): Promise<void>;
/**
 * Verify an enrollment token against the attestation and service policy.
 * Throws RpcError on failure.
 */
export declare function verifyToken(token: EnrollmentToken, attestation: SigningKeyAttestation, opts: {
    policy: DelegatedAdmissionPolicy;
    now?: number;
}): Promise<void>;
/**
 * Verify the consumer's proof of possession of their root key.
 * Throws RpcError on failure.
 */
export declare function verifyProofOfPossession(opts: {
    consumerPubkeyHex: string;
    challengeBytes: Uint8Array;
    signatureHex: string;
}): Promise<void>;
/** Build the challenge payload that the consumer must sign. */
export declare function buildChallengeBytes(nonce: Uint8Array, targetHandle: string, targetService: string, alpn?: string): Uint8Array;
/**
 * Bidirectional stream abstraction expected by the handler.
 * Matches the shape provided by Iroh QUIC connections.
 */
export interface BiStream {
    send: {
        writeAll(data: Uint8Array): Promise<void>;
        finish(): Promise<void>;
    };
    recv: {
        readToEnd(maxBytes: number): Promise<Uint8Array | null>;
    };
}
/**
 * Connection abstraction expected by the handler.
 */
export interface AdmissionConnection {
    remoteId(): string;
    acceptBi(): Promise<BiStream>;
}
/**
 * Handle one connection on the aster.admission ALPN.
 *
 * Runs the 6-step verification protocol:
 * 1. Read token + attestation from consumer
 * 2. Verify attestation against @aster root key
 * 3. Verify token against attestation + service binding
 * 4. Send challenge nonce
 * 5. Read proof of possession
 * 6. Verify proof, admit consumer
 */
export declare function handleDelegatedAdmissionConnection(conn: AdmissionConnection, opts: {
    policy: DelegatedAdmissionPolicy;
    hook?: PeerAdmitter;
    peerStore?: PeerAttributeStore;
}): Promise<void>;
//# sourceMappingURL=delegated.d.ts.map