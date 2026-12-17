/**
 * Registry data models.
 *
 * Mirrors bindings/python/aster/registry/models.py.
 */
/** Endpoint health status. */
export const HealthStatus = {
    STARTING: 'starting',
    READY: 'ready',
    DEGRADED: 'degraded',
    DRAINING: 'draining',
};
/** Validate that a string is a valid HealthStatus value. */
export function validate(value) {
    return Object.values(HealthStatus).includes(value);
}
/** Gossip event types. */
export const GossipEventType = {
    CONTRACT_PUBLISHED: 0,
    CHANNEL_UPDATED: 1,
    ENDPOINT_LEASE_UPSERTED: 2,
    ENDPOINT_DOWN: 3,
    ACL_CHANGED: 4,
    COMPATIBILITY_PUBLISHED: 5,
};
/** Longest a lease stays fresh after its last update, whatever expiry it carries (one hour). */
export const MAX_LEASE_TTL_MS = 60 * 60 * 1000;
/**
 * The instant a lease stops being fresh: the writer's own `leaseExpiresEpochMs`,
 * capped at one hour after `updatedAtEpochMs`. A lease with no expiry (0)
 * expires `leaseDurationS` after it was updated. Matches the core rule.
 */
export function leaseExpiresEpochMs(lease, leaseDurationS = 45) {
    if (lease.leaseExpiresEpochMs > 0) {
        return Math.min(lease.leaseExpiresEpochMs, lease.updatedAtEpochMs + MAX_LEASE_TTL_MS);
    }
    return lease.updatedAtEpochMs + leaseDurationS * 1000;
}
/**
 * Check if a lease is fresh: now is at or before its expiry. Each writer
 * chooses its own TTL; `leaseDurationS` only covers leases that record none.
 */
export function isLeaseFresh(lease, leaseDurationS = 45, now = Date.now()) {
    return now <= leaseExpiresEpochMs(lease, leaseDurationS);
}
/** Check if a lease is routable (ready + fresh). */
export function isLeaseRoutable(lease) {
    return lease.healthStatus === HealthStatus.READY && isLeaseFresh(lease);
}
//# sourceMappingURL=models.js.map