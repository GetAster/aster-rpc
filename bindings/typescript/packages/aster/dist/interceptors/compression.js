/**
 * Compression interceptor — manages payload compression negotiation.
 */
export class CompressionInterceptor {
    threshold;
    constructor(threshold = 4096) { this.threshold = threshold; }
    async onRequest(ctx, request) {
        ctx.metadata['accept-encoding'] = 'zstd';
        return request;
    }
}
//# sourceMappingURL=compression.js.map