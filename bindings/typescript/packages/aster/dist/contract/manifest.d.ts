/**
 * ContractManifest — persisted contract identity metadata.
 *
 * Spec reference: 260401_Aster-ContractIdentity.md S11.4
 *
 * A manifest records a service contract's identity (BLAKE3 hash),
 * method schemas, type hashes, and metadata. Used for:
 * - Startup verification (contract hasn't changed)
 * - Dynamic discovery (shell, MCP, other language clients)
 * - Contract publication (registry + blobs)
 */
/** Method descriptor within a manifest. */
export interface ManifestMethod {
    name: string;
    pattern: string;
    requestType: string;
    responseType: string;
    timeout: number;
    idempotent: boolean;
    /** Request type field descriptors for dynamic invocation. */
    fields: ManifestField[];
    /** Fory wire tags for request/response types. */
    requestWireTag?: string;
    responseWireTag?: string;
    /** Fory wire tags for response fields (for dynamic type synthesis). */
    responseFields?: ManifestField[];
}
/** Field descriptor for dynamic invocation. */
export interface ManifestField {
    name: string;
    type: string;
    required: boolean;
    default?: unknown;
}
/** Persisted contract manifest. */
export interface ContractManifest {
    service: string;
    version: number;
    contractId: string;
    canonicalEncoding: string;
    typeCount: number;
    typeHashes: string[];
    methodCount: number;
    methods: ManifestMethod[];
    serializationModes: string[];
    scoped: string;
    deprecated: boolean;
    semver?: string;
    vcsRevision?: string;
    vcsTag?: string;
    vcsUrl?: string;
    changelog?: string;
}
/** Error raised when a live contract doesn't match the manifest. */
export declare class FatalContractMismatch extends Error {
    readonly serviceName: string;
    readonly serviceVersion: number;
    readonly expectedId: string;
    readonly actualId: string;
    constructor(serviceName: string, serviceVersion: number, expectedId: string, actualId: string);
}
/** Verify that a contract ID matches the manifest. Throws on mismatch. */
export declare function verifyManifestOrFatal(manifest: ContractManifest, actualContractId: string): void;
/** Serialize a manifest to JSON. */
export declare function manifestToJson(manifest: ContractManifest): string;
/**
 * Extract method descriptors from a manifest for introspection.
 * Returns a simplified record of method name → pattern.
 */
export declare function extractMethodDescriptors(manifest: ContractManifest): Record<string, string>;
/**
 * Save a manifest to a JSON file.
 */
export declare function saveManifest(manifest: ContractManifest, filePath: string): void;
/** Parse a manifest from JSON. */
export declare function manifestFromJson(json: string): ContractManifest;
//# sourceMappingURL=manifest.d.ts.map