/**
 * Registry data models.
 *
 * Mirrors bindings/python/aster/registry/models.py.
 */
/** Endpoint health status. */
export declare const HealthStatus: {
    readonly STARTING: "starting";
    readonly READY: "ready";
    readonly DEGRADED: "degraded";
    readonly DRAINING: "draining";
};
export type HealthStatus = (typeof HealthStatus)[keyof typeof HealthStatus];
/** Validate that a string is a valid HealthStatus value. */
export declare function validate(value: string): value is HealthStatus;
/** Gossip event types. */
export declare const GossipEventType: {
    readonly CONTRACT_PUBLISHED: 0;
    readonly CHANNEL_UPDATED: 1;
    readonly ENDPOINT_LEASE_UPSERTED: 2;
    readonly ENDPOINT_DOWN: 3;
    readonly ACL_CHANGED: 4;
    readonly COMPATIBILITY_PUBLISHED: 5;
};
export type GossipEventType = (typeof GossipEventType)[keyof typeof GossipEventType];
/** Service summary returned in admission and registry. */
export interface ServiceSummary {
    name: string;
    version: number;
    contractId: string;
    channels: Record<string, string>;
}
/** Artifact reference stored in the registry doc. */
export interface ArtifactRef {
    contractId: string;
    collectionHash: string;
    providerEndpointId?: string;
    relayUrl?: string;
    ticket?: string;
    publishedBy: string;
    publishedAtEpochMs: number;
    collectionFormat: 'raw' | 'index';
}
/** Endpoint lease for a service provider. */
export interface EndpointLease {
    endpointId: string;
    contractId: string;
    service: string;
    version: number;
    leaseExpiresEpochMs: number;
    leaseSeq: number;
    alpn: string;
    serializationModes: string[];
    featureFlags: string[];
    relayUrl?: string;
    directAddrs: string[];
    load?: number;
    languageRuntime?: string;
    asterVersion?: string;
    policyRealm?: string;
    healthStatus: HealthStatus;
    tags: string[];
    updatedAtEpochMs: number;
}
/** Longest a lease stays fresh after its last update, whatever expiry it carries (one hour). */
export declare const MAX_LEASE_TTL_MS: number;
/**
 * The instant a lease stops being fresh: the writer's own `leaseExpiresEpochMs`,
 * capped at one hour after `updatedAtEpochMs`. A lease with no expiry (0)
 * expires `leaseDurationS` after it was updated. Matches the core rule.
 */
export declare function leaseExpiresEpochMs(lease: EndpointLease, leaseDurationS?: number): number;
/**
 * Check if a lease is fresh: now is at or before its expiry. Each writer
 * chooses its own TTL; `leaseDurationS` only covers leases that record none.
 */
export declare function isLeaseFresh(lease: EndpointLease, leaseDurationS?: number, now?: number): boolean;
/** Check if a lease is routable (ready + fresh). */
export declare function isLeaseRoutable(lease: EndpointLease): boolean;
/** Gossip event. */
export interface GossipEvent {
    type: GossipEventType;
    service?: string;
    version?: number;
    channel?: string;
    contractId?: string;
    endpointId?: string;
    keyPrefix?: string;
    timestampMs: number;
}
//# sourceMappingURL=models.d.ts.map