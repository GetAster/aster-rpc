/** A 32-byte id/hash/nonce, supplied as raw bytes or hexadecimal text. */
export type ProvisioningBytes = string | Uint8Array;
export interface ProvisioningVoterSeed {
    readonly nodeId: ProvisioningBytes;
    readonly ticket: string;
}
/** Version is fixed to 1; Rust validates widths and does not sort or choose policy. */
export interface GenesisInput {
    readonly groupId: ProvisioningBytes;
    readonly authorityDomain: string;
    readonly genesisNonce: ProvisioningBytes;
    readonly deploymentProfileCode: number;
    readonly initialVoters: readonly ProvisioningVoterSeed[];
    readonly initialAdmins: readonly ProvisioningBytes[];
    readonly recoveryExportHash?: ProvisioningBytes;
}
/** The canonical candidate ticket is derived in Rust, never accepted from the caller. */
export interface JoinPermitInput {
    readonly groupId: ProvisioningBytes;
    readonly authorityDomain: string;
    readonly genesisHash: ProvisioningBytes;
    readonly candidateNodeId: ProvisioningBytes;
    readonly bootstrapSenders: readonly ProvisioningBytes[];
    readonly joinNonce: ProvisioningBytes;
}
/** Verified local metadata, not a transferable authorization capability or Rust sealed value. */
export interface VerifiedGenesis {
    readonly documentBytes: Uint8Array;
    readonly genesisHash: string;
    readonly groupId: string;
    readonly authorityPublicKey: string;
    readonly authorityDomain: string;
    readonly deploymentProfileCode: number;
    readonly initialVoters: readonly {
        readonly nodeId: string;
        readonly ticket: string;
    }[];
    readonly initialAdmins: readonly string[];
    readonly recoveryExportHash?: string;
}
/** The group/genesis are extracted, not compared to independently expected values. */
export interface VerifiedJoinPermit {
    readonly documentBytes: Uint8Array;
    readonly groupId: string;
    readonly genesisHash: string;
    readonly candidateNodeId: string;
    readonly bootstrapSenders: readonly string[];
}
export type ProvisioningErrorCode = 'invalid_input' | 'encoding' | 'malformed' | 'unknown_format' | 'non_canonical' | 'wrong_authority_key' | 'bad_signature' | 'wrong_domain' | 'field_width' | 'unknown_profile' | 'voter_count' | 'initial_voters' | 'initial_admins' | 'root_is_not_delegable' | 'root_is_not_a_member' | 'voter_seed_ticket' | 'wrong_group' | 'wrong_genesis' | 'wrong_node' | 'ticket_mismatch' | 'bootstrap_senders';
export declare class ProvisioningError extends Error {
    readonly code: ProvisioningErrorCode;
    readonly detail: string;
    constructor(code: ProvisioningErrorCode, detail: string, cause?: unknown);
}
/** Offline provisioning; canonical bytes, domains, hashes, envelopes and verification all run in Rust.
 * Sign the returned preimage externally. No authority secret is accepted by these helpers. */
export declare const CoordinationProvisioning: Readonly<{
    canonicalGenesis(input: GenesisInput): Uint8Array;
    canonicalJoinPermit(input: JoinPermitInput): Uint8Array;
    genesisSigningBytes(document: Uint8Array): Uint8Array;
    joinSigningBytes(document: Uint8Array): Uint8Array;
    /** Hashes supplied bytes without verification. Only verifyGenesis establishes authority. */
    genesisHash(document: Uint8Array): Uint8Array;
    signedDocumentFromParts(document: Uint8Array, authorityKey: Uint8Array, externalSignature: Uint8Array): Uint8Array;
    canonicalCandidateTicket(candidate: Uint8Array): string;
    /** Verify with independently trusted key/domain pins, never just the envelope's own key. */
    verifyGenesis(authorityKey: Uint8Array, domain: string, envelope: Uint8Array): VerifiedGenesis;
    /** Checks key/domain/candidate; group and genesis are learned from the permit. */
    verifyJoinPermitForStart(authorityKey: Uint8Array, domain: string, candidate: Uint8Array, envelope: Uint8Array): VerifiedJoinPermit;
}>;
//# sourceMappingURL=coordination-provisioning.d.ts.map