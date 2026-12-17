/**
 * Capability interceptor — validates method-level access control.
 *
 * Checks that the caller's role (from admission attributes) satisfies
 * the method's capability requirement.
 */
import type { Interceptor } from './base.js';
import { CallContext } from './base.js';
import type { CapabilityRequirement } from '../service.js';
export declare class CapabilityInterceptor implements Interceptor {
    private requirements;
    /** Register a capability requirement for a method. */
    setRequirement(service: string, method: string, req: CapabilityRequirement | string): void;
    onRequest(ctx: CallContext, request: unknown): Promise<unknown>;
}
//# sourceMappingURL=capability.d.ts.map