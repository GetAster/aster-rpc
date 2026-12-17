// STATUS: TBD - possibly retired.
// Aster authentication/authorization will be designed once in Rust and
// exposed to every binding (_internal/docs/aster-rpc/bindings/261003_BINDINGS_CATCHUP_PLAN.md,
// D3). Until then this module is frozen: fix bugs, but do not extend it
// or port it to other languages.
/**
 * Capability interceptor — validates method-level access control.
 *
 * Checks that the caller's role (from admission attributes) satisfies
 * the method's capability requirement.
 */
import { RpcError, StatusCode } from '../status.js';
/**
 * Normalise a `requires` value to a `CapabilityRequirement` object.
 *
 * `@Rpc({ requires: Role.ADMIN })` passes a bare string for the common
 * single-role case; `anyOf()`/`allOf()` produce a structured object. Both
 * forms are accepted here so the interceptor logic stays uniform.
 */
function normaliseRequirement(req) {
    if (req == null)
        return null;
    if (typeof req === 'string') {
        return { kind: 'role', roles: [req] };
    }
    if (typeof req === 'object' && req !== null && 'kind' in req && 'roles' in req) {
        return req;
    }
    return null;
}
export class CapabilityInterceptor {
    requirements = new Map();
    /** Register a capability requirement for a method. */
    setRequirement(service, method, req) {
        const normalised = normaliseRequirement(req);
        if (normalised) {
            this.requirements.set(`${service}/${method}`, normalised);
        }
    }
    async onRequest(ctx, request) {
        const key = `${ctx.service}/${ctx.method}`;
        const req = this.requirements.get(key);
        if (!req)
            return request;
        // aster.role is a comma-separated list: "ops.status,ops.logs,ops.admin"
        const roleStr = ctx.attributes['aster.role'] ?? '';
        const callerRoles = new Set(roleStr.split(',').map(r => r.trim()).filter(Boolean));
        switch (req.kind) {
            case 'role':
                if (!callerRoles.has(req.roles[0])) {
                    throw new RpcError(StatusCode.PERMISSION_DENIED, `requires role: ${req.roles.join(', ')}`);
                }
                break;
            case 'any_of':
                if (!req.roles.some(r => callerRoles.has(r))) {
                    throw new RpcError(StatusCode.PERMISSION_DENIED, `requires any of: ${req.roles.join(', ')}`);
                }
                break;
            case 'all_of':
                if (!req.roles.every(r => callerRoles.has(r))) {
                    throw new RpcError(StatusCode.PERMISSION_DENIED, `requires all of: ${req.roles.join(', ')}`);
                }
                break;
        }
        return request;
    }
}
//# sourceMappingURL=capability.js.map