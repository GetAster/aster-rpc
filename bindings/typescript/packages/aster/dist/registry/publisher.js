/**
 * Registry publisher — publishes contracts and manages endpoint leases.
 *
 * Mirrors bindings/python/aster/registry/publisher.py.
 */
import { HealthStatus as HS } from './models.js';
import { contractKey, versionKey, leaseKey } from './keys.js';
/** How long each lease renewal keeps an endpoint fresh (matches the Rust default, 180 s). */
export const DEFAULT_LEASE_DURATION_MS = 180_000;
/** How often endpoint leases are renewed (matches the Rust default, 60 s). */
export const DEFAULT_LEASE_REFRESH_INTERVAL_MS = 60_000;
/**
 * Registry publisher — publishes contracts and manages endpoint leases.
 */
export class RegistryPublisher {
    doc;
    authorId;
    endpointId;
    gossip;
    logger;
    leases = new Map();
    refreshTimer;
    leaseDurationMs = DEFAULT_LEASE_DURATION_MS;
    constructor(opts) {
        this.doc = opts.doc;
        this.authorId = opts.authorId;
        this.endpointId = opts.endpointId;
        this.gossip = opts.gossip;
        this.logger = opts.logger ?? console;
    }
    /**
     * Publish a contract artifact to the registry.
     */
    async publishContract(artifact, serviceName, version) {
        const encoder = new TextEncoder();
        // Write artifact to contracts/{contract_id}/
        const artifactJson = JSON.stringify(artifact);
        await this.doc.setBytes(this.authorId, contractKey(artifact.contractId), encoder.encode(artifactJson));
        // Write version pointer
        await this.doc.setBytes(this.authorId, versionKey(serviceName, version), encoder.encode(artifact.contractId));
        this.logger.info('published contract', {
            service: serviceName,
            version,
            contractId: artifact.contractId.slice(0, 16),
        });
        // Broadcast gossip event
        if (this.gossip) {
            const event = {
                type: 0, // CONTRACT_PUBLISHED
                service: serviceName,
                version,
                contractId: artifact.contractId,
                timestampMs: Date.now(),
            };
            await this.gossip.broadcast(encoder.encode(JSON.stringify(event)));
        }
    }
    /**
     * Register an endpoint lease for a service.
     */
    async registerEndpoint(serviceName, version, contractId, opts) {
        const now = Date.now();
        const leaseDurationMs = opts?.leaseDurationMs ?? DEFAULT_LEASE_DURATION_MS;
        this.leaseDurationMs = leaseDurationMs;
        const lease = {
            endpointId: this.endpointId,
            contractId,
            service: serviceName,
            version,
            leaseExpiresEpochMs: now + leaseDurationMs,
            leaseSeq: 0,
            alpn: opts?.alpn ?? 'aster/1',
            serializationModes: opts?.serializationModes ?? ['xlang'],
            featureFlags: [],
            directAddrs: [],
            healthStatus: HS.STARTING,
            tags: [],
            updatedAtEpochMs: now,
        };
        await this.writeLease(lease);
        this.leases.set(`${serviceName}/${contractId}`, lease);
        // Start refresh timer
        const refreshMs = opts?.refreshIntervalMs ?? DEFAULT_LEASE_REFRESH_INTERVAL_MS;
        this.refreshTimer = setInterval(() => {
            this.refreshLeases().catch(e => {
                this.logger.error('lease refresh error', { error: String(e) });
            });
        }, refreshMs);
        return lease;
    }
    /**
     * Set health status for a registered endpoint.
     */
    async setHealth(serviceName, contractId, status) {
        const key = `${serviceName}/${contractId}`;
        const lease = this.leases.get(key);
        if (!lease)
            throw new Error(`no lease for ${key}`);
        lease.healthStatus = status;
        lease.leaseSeq++;
        lease.updatedAtEpochMs = Date.now();
        lease.leaseExpiresEpochMs = Date.now() + this.leaseDurationMs;
        await this.writeLease(lease);
    }
    /**
     * Withdraw an endpoint (graceful shutdown).
     */
    async withdraw(serviceName, contractId, graceMs = 5000) {
        const key = `${serviceName}/${contractId}`;
        const lease = this.leases.get(key);
        if (!lease)
            return;
        // Set draining
        await this.setHealth(serviceName, contractId, HS.DRAINING);
        // Grace period
        await new Promise(r => setTimeout(r, graceMs));
        // Write tombstone
        const encoder = new TextEncoder();
        const docKey = leaseKey(serviceName, contractId, this.endpointId);
        await this.doc.setBytes(this.authorId, docKey, encoder.encode('null'));
        // Broadcast endpoint down
        if (this.gossip) {
            const event = {
                type: 3, // ENDPOINT_DOWN
                service: serviceName,
                endpointId: this.endpointId,
                timestampMs: Date.now(),
            };
            await this.gossip.broadcast(encoder.encode(JSON.stringify(event)));
        }
        this.leases.delete(key);
        this.logger.info('withdrew endpoint', { service: serviceName });
    }
    /** Stop all refresh timers. */
    close() {
        if (this.refreshTimer) {
            clearInterval(this.refreshTimer);
            this.refreshTimer = undefined;
        }
    }
    // -- Helpers --
    async writeLease(lease) {
        const encoder = new TextEncoder();
        const key = leaseKey(lease.service, lease.contractId, lease.endpointId);
        await this.doc.setBytes(this.authorId, key, encoder.encode(JSON.stringify(lease)));
        // Broadcast gossip event
        if (this.gossip) {
            const event = {
                type: 2, // ENDPOINT_LEASE_UPSERTED
                service: lease.service,
                version: lease.leaseSeq,
                contractId: lease.contractId,
                endpointId: lease.endpointId,
                timestampMs: Date.now(),
            };
            await this.gossip.broadcast(encoder.encode(JSON.stringify(event)));
        }
    }
    async refreshLeases() {
        for (const lease of this.leases.values()) {
            if (lease.healthStatus === HS.DRAINING)
                continue;
            lease.leaseSeq++;
            lease.leaseExpiresEpochMs = Date.now() + this.leaseDurationMs;
            lease.updatedAtEpochMs = Date.now();
            await this.writeLease(lease);
        }
    }
}
//# sourceMappingURL=publisher.js.map