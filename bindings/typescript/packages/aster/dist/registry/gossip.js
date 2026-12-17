/**
 * Registry gossip — broadcasts and listens for registry events.
 *
 * Mirrors bindings/python/aster/registry/gossip.py.
 */
import { GossipEventType as ET } from './models.js';
/**
 * Registry gossip — broadcasts events and listens for updates.
 */
export class RegistryGossip {
    topic;
    encoder = new TextEncoder();
    decoder = new TextDecoder();
    constructor(topic) {
        this.topic = topic;
    }
    /** Broadcast a contract publication event. */
    async broadcastContractPublished(contractId, service, version) {
        await this.broadcast({
            type: ET.CONTRACT_PUBLISHED,
            contractId,
            service,
            version,
            timestampMs: Date.now(),
        });
    }
    /** Broadcast a channel update event. */
    async broadcastChannelUpdated(service, channel, contractId) {
        await this.broadcast({
            type: ET.CHANNEL_UPDATED,
            service,
            channel,
            contractId,
            timestampMs: Date.now(),
        });
    }
    /** Broadcast an endpoint lease upsert event. */
    async broadcastEndpointLeaseUpserted(endpointId, service, leaseSeq, contractId) {
        await this.broadcast({
            type: ET.ENDPOINT_LEASE_UPSERTED,
            endpointId,
            service,
            version: leaseSeq,
            contractId,
            timestampMs: Date.now(),
        });
    }
    /** Broadcast an endpoint down event. */
    async broadcastEndpointDown(endpointId, service) {
        await this.broadcast({
            type: ET.ENDPOINT_DOWN,
            endpointId,
            service,
            timestampMs: Date.now(),
        });
    }
    /** Broadcast an ACL change event. */
    async broadcastAclChanged(keyPrefix) {
        await this.broadcast({
            type: ET.ACL_CHANGED,
            keyPrefix,
            timestampMs: Date.now(),
        });
    }
    /**
     * Broadcast a backwards-compatibility publication event.
     * Used when a new service version is compatible with an older contract.
     */
    async broadcastCompatibilityPublished(contractId, service, compatibleWithVersion) {
        await this.broadcast({
            type: ET.CONTRACT_PUBLISHED,
            contractId,
            service,
            version: compatibleWithVersion,
            timestampMs: Date.now(),
        });
    }
    /**
     * Listen for gossip events. Yields events as they arrive.
     * Silently skips malformed messages.
     */
    async *listen() {
        while (true) {
            try {
                const ev = await this.topic.recv();
                if (ev.kind !== 'received' || !ev.data)
                    continue; // neighbour / lag events
                const text = this.decoder.decode(ev.data);
                const event = JSON.parse(text);
                yield event;
            }
            catch {
                // Skip undecipherable messages
                continue;
            }
        }
    }
    // -- Helper --
    async broadcast(event) {
        const data = this.encoder.encode(JSON.stringify(event));
        await this.topic.broadcast(data);
    }
}
//# sourceMappingURL=gossip.js.map