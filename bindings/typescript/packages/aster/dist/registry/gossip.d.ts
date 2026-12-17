/**
 * Registry gossip — broadcasts and listens for registry events.
 *
 * Mirrors bindings/python/aster/registry/gossip.py.
 */
import type { GossipEvent } from './models.js';
/** Gossip topic handle interface (matches NAPI GossipTopicHandle). */
interface GossipTopic {
    broadcast(data: Uint8Array): Promise<void>;
    recv(): Promise<{
        kind: string;
        data?: Uint8Array | null;
    }>;
}
/**
 * Registry gossip — broadcasts events and listens for updates.
 */
export declare class RegistryGossip {
    private topic;
    private encoder;
    private decoder;
    constructor(topic: GossipTopic);
    /** Broadcast a contract publication event. */
    broadcastContractPublished(contractId: string, service: string, version: number): Promise<void>;
    /** Broadcast a channel update event. */
    broadcastChannelUpdated(service: string, channel: string, contractId: string): Promise<void>;
    /** Broadcast an endpoint lease upsert event. */
    broadcastEndpointLeaseUpserted(endpointId: string, service: string, leaseSeq: number, contractId: string): Promise<void>;
    /** Broadcast an endpoint down event. */
    broadcastEndpointDown(endpointId: string, service: string): Promise<void>;
    /** Broadcast an ACL change event. */
    broadcastAclChanged(keyPrefix: string): Promise<void>;
    /**
     * Broadcast a backwards-compatibility publication event.
     * Used when a new service version is compatible with an older contract.
     */
    broadcastCompatibilityPublished(contractId: string, service: string, compatibleWithVersion: number): Promise<void>;
    /**
     * Listen for gossip events. Yields events as they arrive.
     * Silently skips malformed messages.
     */
    listen(): AsyncGenerator<GossipEvent>;
    private broadcast;
}
export {};
//# sourceMappingURL=gossip.d.ts.map