// STATUS: TBD - possibly retired.
// Aster authentication/authorization will be designed once in Rust and
// exposed to every binding (_internal/docs/aster-rpc/bindings/261003_BINDINGS_CATCHUP_PLAN.md,
// D3). Until then this module is frozen: fix bugs, but do not extend it
// or port it to other languages.
/**
 * Auth interceptor — injects or validates auth tokens in metadata.
 */
import { RpcError, StatusCode } from '../status.js';
export class AuthInterceptor {
    tokenProvider;
    tokenValidator;
    headerKey;
    constructor(tokenProvider, tokenValidator, headerKey = 'authorization') {
        this.tokenProvider = tokenProvider;
        this.tokenValidator = tokenValidator;
        this.headerKey = headerKey;
    }
    async onRequest(ctx, request) {
        // Client-side: inject token
        if (this.tokenProvider) {
            const token = await this.tokenProvider();
            ctx.metadata[this.headerKey] = token;
        }
        // Server-side: validate token
        if (this.tokenValidator) {
            const token = ctx.metadata[this.headerKey];
            if (!token) {
                throw new RpcError(StatusCode.UNAUTHENTICATED, 'missing auth token');
            }
            const valid = await this.tokenValidator(token);
            if (!valid) {
                throw new RpcError(StatusCode.UNAUTHENTICATED, 'invalid auth token');
            }
        }
        return request;
    }
}
//# sourceMappingURL=auth.js.map