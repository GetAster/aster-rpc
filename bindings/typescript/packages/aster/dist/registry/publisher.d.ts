/**
 * Registry publisher — publishes contracts and manages endpoint leases.
 *
 * Mirrors bindings/python/aster/registry/publisher.py.
 */
import type { ArtifactRef, EndpointLease, HealthStatus } from './models.js';
/** Doc handle interface (matches NAPI DocHandle). */
interface PublisherDoc {
    setBytes(authorHex: string, key: string, value: Uint8Array): Promise<string>;
}
/** Gossip broadcaster interface. */
interface GossipBroadcaster {
    broadcast(data: Uint8Array): Promise<void>;
}
/** Options for the registry publisher. */
export interface RegistryPublisherOptions {
    doc: PublisherDoc;
    /**
     * Must equal `endpointId`: a node's default docs author is its node id, and
     * readers ignore a lease written by any other author.
     */
    authorId: string;
    endpointId: string;
    gossip?: GossipBroadcaster;
    logger?: {
        info(...args: any[]): void;
        error(...args: any[]): void;
    };
}
/** How long each lease renewal keeps an endpoint fresh (matches the Rust default, 180 s). */
export declare const DEFAULT_LEASE_DURATION_MS = 180000;
/** How often endpoint leases are renewed (matches the Rust default, 60 s). */
export declare const DEFAULT_LEASE_REFRESH_INTERVAL_MS = 60000;
/**
 * Registry publisher — publishes contracts and manages endpoint leases.
 */
export declare class RegistryPublisher {
    private doc;
    private authorId;
    private endpointId;
    private gossip?;
    private logger;
    private leases;
    private refreshTimer?;
    private leaseDurationMs;
    constructor(opts: RegistryPublisherOptions);
    /**
     * Publish a contract artifact to the registry.
     */
    publishContract(artifact: ArtifactRef, serviceName: string, version: number): Promise<void>;
    /**
     * Register an endpoint lease for a service.
     */
    registerEndpoint(serviceName: string, version: number, contractId: string, opts?: {
        alpn?: string;
        serializationModes?: string[];
        /** How long each renewal keeps the lease fresh. Default 180 000 (180 s). */
        leaseDurationMs?: number;
        /** How often the lease is renewed. Default 60 000 (60 s). */
        refreshIntervalMs?: number;
    }): Promise<EndpointLease>;
    /**
     * Set health status for a registered endpoint.
     */
    setHealth(serviceName: string, contractId: string, status: HealthStatus): Promise<void>;
    /**
     * Withdraw an endpoint (graceful shutdown).
     */
    withdraw(serviceName: string, contractId: string, graceMs?: number): Promise<void>;
    /** Stop all refresh timers. */
    close(): void;
    private writeLease;
    private refreshLeases;
}
export {};
//# sourceMappingURL=publisher.d.ts.map