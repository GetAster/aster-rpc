/**
 * Compression interceptor — manages payload compression negotiation.
 */
import type { Interceptor } from './base.js';
import { CallContext } from './base.js';
export declare class CompressionInterceptor implements Interceptor {
    readonly threshold: number;
    constructor(threshold?: number);
    onRequest(ctx: CallContext, request: unknown): Promise<unknown>;
}
//# sourceMappingURL=compression.d.ts.map