/**
 * Token-bucket rate limit interceptor.
 *
 * Enforces rate limits at global, per-service, per-method, and per-peer granularity.
 */
import { RpcError, StatusCode } from '../status.js';
class TokenBucket {
    rps;
    maxBurst;
    tokens;
    lastRefill;
    constructor(rps, maxBurst) {
        this.rps = rps;
        this.maxBurst = maxBurst;
        this.tokens = maxBurst;
        this.lastRefill = performance.now();
    }
    tryConsume() {
        this.refill();
        if (this.tokens >= 1) {
            this.tokens -= 1;
            return true;
        }
        return false;
    }
    refill() {
        const now = performance.now();
        const elapsed = (now - this.lastRefill) / 1000;
        this.tokens = Math.min(this.maxBurst, this.tokens + elapsed * this.rps);
        this.lastRefill = now;
    }
}
export class RateLimitInterceptor {
    global;
    perService = new Map();
    perMethod = new Map();
    perPeer = new Map();
    opts;
    constructor(opts = {}) {
        this.opts = {
            globalRps: opts.globalRps ?? 0,
            perServiceRps: opts.perServiceRps ?? 0,
            perMethodRps: opts.perMethodRps ?? 0,
            perPeerRps: opts.perPeerRps ?? 0,
        };
        if (this.opts.globalRps > 0) {
            this.global = new TokenBucket(this.opts.globalRps, this.opts.globalRps * 2);
        }
    }
    async onRequest(ctx, request) {
        if (this.global && !this.global.tryConsume()) {
            throw new RpcError(StatusCode.RESOURCE_EXHAUSTED, 'global rate limit exceeded');
        }
        if (this.opts.perServiceRps > 0) {
            const bucket = this.getOrCreate(this.perService, ctx.service, this.opts.perServiceRps);
            if (!bucket.tryConsume()) {
                throw new RpcError(StatusCode.RESOURCE_EXHAUSTED, `rate limit exceeded for service ${ctx.service}`);
            }
        }
        if (this.opts.perMethodRps > 0) {
            const key = `${ctx.service}/${ctx.method}`;
            const bucket = this.getOrCreate(this.perMethod, key, this.opts.perMethodRps);
            if (!bucket.tryConsume()) {
                throw new RpcError(StatusCode.RESOURCE_EXHAUSTED, `rate limit exceeded for ${key}`);
            }
        }
        if (this.opts.perPeerRps > 0 && ctx.peer) {
            const bucket = this.getOrCreate(this.perPeer, ctx.peer, this.opts.perPeerRps);
            if (!bucket.tryConsume()) {
                throw new RpcError(StatusCode.RESOURCE_EXHAUSTED, `rate limit exceeded for peer ${ctx.peer}`);
            }
        }
        return request;
    }
    getOrCreate(map, key, rps) {
        let bucket = map.get(key);
        if (!bucket) {
            bucket = new TokenBucket(rps, rps * 2);
            map.set(key, bucket);
        }
        return bucket;
    }
}
//# sourceMappingURL=rate-limit.js.map