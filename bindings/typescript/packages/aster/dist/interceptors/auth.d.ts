/**
 * Auth interceptor — injects or validates auth tokens in metadata.
 */
import type { Interceptor } from './base.js';
import { CallContext } from './base.js';
export declare class AuthInterceptor implements Interceptor {
    private readonly tokenProvider?;
    private readonly tokenValidator?;
    private readonly headerKey;
    constructor(tokenProvider?: (() => string | Promise<string>) | undefined, tokenValidator?: ((token: string) => boolean | Promise<boolean>) | undefined, headerKey?: string);
    onRequest(ctx: CallContext, request: unknown): Promise<unknown>;
}
//# sourceMappingURL=auth.d.ts.map