/**
 * Audit log interceptor — logs RPC calls for compliance/debugging.
 */
import { statusName } from '../status.js';
export class AuditLogInterceptor {
    log;
    constructor(logFn) {
        this.log = logFn ?? ((entry) => console.log(JSON.stringify(entry)));
    }
    async onRequest(ctx, request) {
        this.log({
            timestamp: new Date().toISOString(),
            service: ctx.service,
            method: ctx.method,
            callId: ctx.callId,
            peer: ctx.peer,
            status: 'started',
        });
        return request;
    }
    async onResponse(ctx, response) {
        this.log({
            timestamp: new Date().toISOString(),
            service: ctx.service,
            method: ctx.method,
            callId: ctx.callId,
            peer: ctx.peer,
            status: 'completed',
        });
        return response;
    }
    async onError(ctx, error) {
        this.log({
            timestamp: new Date().toISOString(),
            service: ctx.service,
            method: ctx.method,
            callId: ctx.callId,
            peer: ctx.peer,
            status: 'failed',
            errorCode: statusName(error.code),
            errorMessage: error.message,
        });
        return error;
    }
}
//# sourceMappingURL=audit.js.map