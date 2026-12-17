/**
 * @aster endpoint registration loop.
 *
 * Background task that registers producer endpoints with the @aster
 * service so consumers can discover them. Mirrors the Python
 * `_aster_registration_loop` / `_register_endpoints_with_aster` /
 * `_resolve_aster_address` / `_load_producer_tokens` from runtime.py.
 *
 * Usage:
 *   const tokens = loadProducerTokens(identityData);
 *   const abort = startRegistrationLoop({ tokens, nodeInfo, logger });
 *   // later...
 *   abort.abort();
 */
import type { AsterLogger } from './logging.js';
/** Token data for a single published service (from .aster-identity). */
export interface ProducerTokenEntry {
    producer_token: string;
    [key: string]: unknown;
}
/** Node addressing information passed to the registration RPC. */
export interface NodeInfo {
    nodeId: string;
    relay: string;
    directAddrs: string[];
}
/** Options for `startRegistrationLoop`. */
export interface RegistrationLoopOptions {
    /** Map of service name -> token data (from `loadProducerTokens`). */
    tokens: Map<string, ProducerTokenEntry>;
    /** This node's addressing info. */
    nodeInfo: NodeInfo;
    /** TTL in seconds for endpoint leases. Default: 300 (5 min). */
    ttl?: number;
    /** Logger instance. */
    logger?: AsterLogger;
    /** Optional identity peer entry for resolving @aster address. */
    identityPeer?: Record<string, unknown>;
    /**
     * Factory that opens an IrohTransport to the given address.
     * The caller provides this so the registration module stays decoupled
     * from native addon loading.
     */
    connectTransport: (address: string) => Promise<RegistrationTransport>;
}
/** Minimal transport interface -- only unary is needed for registration. */
export interface RegistrationTransport {
    unary(service: string, method: string, payload: unknown): Promise<unknown>;
    close(): Promise<void>;
}
/**
 * Extract producer service tokens from parsed identity data.
 *
 * In the .aster-identity TOML file, published services live under
 * `[published_services.<ServiceName>]` sections. The identity loader
 * returns the peer entry as a plain object; this function pulls out
 * entries that have a `producer_token` field.
 *
 * @param identityData - The peer entry object from the identity loader.
 * @returns Map of service name to token data.
 */
export declare function loadProducerTokens(identityData: Record<string, unknown> | null | undefined): Map<string, ProducerTokenEntry>;
/**
 * Resolve the @aster service address for endpoint registration.
 *
 * Checks (in order):
 * 1. `ASTER_SERVICE_ADDRESS` environment variable
 * 2. `aster_service` field in the identity peer entry
 * 3. Returns `null` if neither is set (DNS TXT lookup is future work)
 */
export declare function resolveAsterAddress(identityPeer?: Record<string, unknown> | null): string | null;
/**
 * Start the background registration loop.
 *
 * Registers endpoints with @aster immediately (after a 2 s startup
 * delay), then re-registers at 75% of TTL to keep leases alive.
 *
 * Returns an `AbortController` -- call `.abort()` to stop the loop.
 */
export declare function startRegistrationLoop(opts: RegistrationLoopOptions): AbortController;
//# sourceMappingURL=registration.d.ts.map