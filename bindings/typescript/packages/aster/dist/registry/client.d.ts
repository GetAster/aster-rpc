/**
 * Registry client — service discovery via Iroh docs + blobs.
 *
 * Reads contract manifests from the registry document (joined via
 * the registry namespace from admission), discovers available services,
 * and downloads contract collections from the blob store.
 */
import type { ContractManifest } from '../contract/manifest.js';
/** Artifact reference stored in the registry doc. */
export interface RegistryArtifactRef {
    contractId: string;
    collectionHash: string;
    collectionTicket: string;
}
/** Endpoint lease for a service provider. */
export interface EndpointLease {
    endpointId: string;
    serviceName: string;
    serviceVersion: number;
    contractId: string;
    lastSeen: number;
    status: 'ready' | 'degraded' | 'draining';
}
/**
 * Registry client — discovers services from the registry document.
 *
 * Usage:
 * 1. Join the registry doc using the namespace ID from admission
 * 2. Read contract entries
 * 3. Download manifests from blob collections
 */
export declare class RegistryClient {
    private manifests;
    private leases;
    /** Register a discovered manifest. */
    addManifest(manifest: ContractManifest): void;
    /** Get a manifest by service name and version. */
    getManifest(serviceName: string, version?: number): ContractManifest | undefined;
    /** All known manifests. */
    allManifests(): ContractManifest[];
    /** Register an endpoint lease. */
    addLease(lease: EndpointLease): void;
    /** Find ready endpoints for a service. */
    findEndpoints(serviceName: string, version?: number): EndpointLease[];
    /** Number of known services. */
    get size(): number;
    /**
     * Resolve all endpoints for a service, returning leases from all known versions.
     */
    resolveAll(serviceName: string): EndpointLease[];
    /**
     * Fetch a contract manifest by service name and version.
     * Returns undefined if not locally known.
     */
    fetchContract(serviceName: string, version?: number): ContractManifest | undefined;
    /**
     * Register a change callback invoked whenever new manifests are added.
     * Returns an unsubscribe function.
     */
    onChange(callback: (manifest: ContractManifest) => void): () => void;
    private _changeCallbacks;
    /**
     * Parse a manifest from a blob collection download.
     * The collection contains "manifest.json" as its first entry.
     */
    static parseManifestFromCollection(entries: [string, Uint8Array][]): ContractManifest;
}
//# sourceMappingURL=client.d.ts.map