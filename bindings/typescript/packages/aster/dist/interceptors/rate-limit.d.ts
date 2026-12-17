/**
 * Token-bucket rate limit interceptor.
 *
 * Enforces rate limits at global, per-service, per-method, and per-peer granularity.
 */
import type { Interceptor } from './base.js';
import { CallContext } from './base.js';
export interface RateLimitOptions {
    globalRps?: number;
    perServiceRps?: number;
    perMethodRps?: number;
    perPeerRps?: number;
}
export declare class RateLimitInterceptor implements Interceptor {
    private global;
    private perService;
    private perMethod;
    private perPeer;
    private opts;
    constructor(opts?: RateLimitOptions);
    onRequest(ctx: CallContext, request: unknown): Promise<unknown>;
    private getOrCreate;
}
//# sourceMappingURL=rate-limit.d.ts.map