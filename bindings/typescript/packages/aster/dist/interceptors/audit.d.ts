/**
 * Audit log interceptor — logs RPC calls for compliance/debugging.
 */
import type { Interceptor } from './base.js';
import { CallContext } from './base.js';
import { RpcError } from '../status.js';
export type AuditLogFn = (entry: AuditEntry) => void;
export interface AuditEntry {
    timestamp: string;
    service: string;
    method: string;
    callId: string;
    peer: string | undefined;
    status: 'started' | 'completed' | 'failed';
    errorCode?: string;
    errorMessage?: string;
}
export declare class AuditLogInterceptor implements Interceptor {
    private log;
    constructor(logFn?: AuditLogFn);
    onRequest(ctx: CallContext, request: unknown): Promise<unknown>;
    onResponse(ctx: CallContext, response: unknown): Promise<unknown>;
    onError(ctx: CallContext, error: RpcError): Promise<RpcError>;
}
//# sourceMappingURL=audit.d.ts.map