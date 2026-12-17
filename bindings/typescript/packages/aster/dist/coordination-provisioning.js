import { loadNative } from './native.js';
export class ProvisioningError extends Error {
    code;
    detail;
    constructor(code, detail, cause) {
        super(`${code}: ${detail}`, { cause });
        this.code = code;
        this.detail = detail;
        this.name = 'ProvisioningError';
    }
}
function call(work) {
    try {
        return work();
    }
    catch (error) {
        const message = error instanceof Error ? error.message : String(error);
        if (message.startsWith('ASTER_PROVISIONING:')) {
            const value = JSON.parse(message.slice('ASTER_PROVISIONING:'.length));
            throw new ProvisioningError(value.code, value.detail, error);
        }
        throw error;
    }
}
const hex = (value) => typeof value === 'string' ? value : Buffer.from(value).toString('hex');
const bytes = (value) => Buffer.from(value);
function genesisJSON(value) {
    return JSON.stringify({ group_id: hex(value.groupId), authority_domain: value.authorityDomain,
        genesis_nonce: hex(value.genesisNonce), deployment_profile_code: value.deploymentProfileCode,
        initial_voters: value.initialVoters.map(seed => ({ node_id: hex(seed.nodeId), ticket: seed.ticket })),
        initial_admins: value.initialAdmins.map(hex), recovery_export_hash: value.recoveryExportHash == null ? null : hex(value.recoveryExportHash) });
}
function joinJSON(value) {
    return JSON.stringify({ group_id: hex(value.groupId), authority_domain: value.authorityDomain,
        genesis_hash: hex(value.genesisHash), candidate_node_id: hex(value.candidateNodeId),
        bootstrap_senders: value.bootstrapSenders.map(hex), join_nonce: hex(value.joinNonce) });
}
/** Offline provisioning; canonical bytes, domains, hashes, envelopes and verification all run in Rust.
 * Sign the returned preimage externally. No authority secret is accepted by these helpers. */
export const CoordinationProvisioning = Object.freeze({
    canonicalGenesis(input) {
        return call(() => Uint8Array.from(loadNative().coordinationCanonicalGenesis(genesisJSON(input))));
    },
    canonicalJoinPermit(input) {
        return call(() => Uint8Array.from(loadNative().coordinationCanonicalJoinPermit(joinJSON(input))));
    },
    genesisSigningBytes(document) {
        return call(() => Uint8Array.from(loadNative().coordinationGenesisSigningBytes(bytes(document))));
    },
    joinSigningBytes(document) {
        return call(() => Uint8Array.from(loadNative().coordinationJoinSigningBytes(bytes(document))));
    },
    /** Hashes supplied bytes without verification. Only verifyGenesis establishes authority. */
    genesisHash(document) {
        return call(() => Uint8Array.from(loadNative().coordinationGenesisHash(bytes(document))));
    },
    signedDocumentFromParts(document, authorityKey, externalSignature) {
        return call(() => Uint8Array.from(loadNative().coordinationSignedDocumentFromParts(bytes(document), bytes(authorityKey), bytes(externalSignature))));
    },
    canonicalCandidateTicket(candidate) {
        return call(() => loadNative().coordinationCanonicalCandidateTicket(bytes(candidate)));
    },
    /** Verify with independently trusted key/domain pins, never just the envelope's own key. */
    verifyGenesis(authorityKey, domain, envelope) {
        return call(() => {
            const value = JSON.parse(loadNative().coordinationVerifyGenesis(bytes(authorityKey), domain, bytes(envelope)));
            return Object.freeze({ documentBytes: Uint8Array.from(Buffer.from(value.document_bytes, 'hex')),
                genesisHash: value.genesis_hash, groupId: value.group_id, authorityPublicKey: value.authority_public_key,
                authorityDomain: value.authority_domain, deploymentProfileCode: value.deployment_profile_code,
                initialVoters: Object.freeze(value.initial_voters.map((seed) => Object.freeze({ nodeId: seed.node_id, ticket: seed.ticket }))),
                initialAdmins: Object.freeze(value.initial_admins),
                ...(value.recovery_export_hash == null ? {} : { recoveryExportHash: value.recovery_export_hash }) });
        });
    },
    /** Checks key/domain/candidate; group and genesis are learned from the permit. */
    verifyJoinPermitForStart(authorityKey, domain, candidate, envelope) {
        return call(() => {
            const value = JSON.parse(loadNative().coordinationVerifyJoinPermitForStart(bytes(authorityKey), domain, bytes(candidate), bytes(envelope)));
            return Object.freeze({ documentBytes: Uint8Array.from(Buffer.from(value.document_bytes, 'hex')),
                groupId: value.group_id, genesisHash: value.genesis_hash, candidateNodeId: value.candidate_node_id,
                bootstrapSenders: Object.freeze(value.bootstrap_senders) });
        });
    },
});
//# sourceMappingURL=coordination-provisioning.js.map