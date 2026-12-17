/**
 * lowering.ts -- decorators → `DynamicService` (plan T4, design
 * `261003_dynamic-dispatch-design.md` §1.5 / §4.3).
 *
 * Turns a `@Service` class's {@link ServiceInfo} (from the TC39 decorators
 * or `registerGenerated`) into the JSON registration form of
 * `aster::rpc::DynamicService`, which the native `DispatchServer` serves.
 * Rust derives the contract from it, runs Gate 3 on the declared `requires`
 * and enforces the method timeouts, so what is enforced is exactly what the
 * `contract_id` commits to.
 *
 * Type hashes come from `aster-gen` (`requestTypeHash` / `responseTypeHash`,
 * stamped by `registerGenerated`); without codegen a method falls back to
 * the zero hash, as {@link fromServiceInfo} always has.
 *
 * `method_idx` is the position in `ServiceInfo.methods` (insertion order),
 * which is also the index the dispatcher's handler table uses.
 */
import type { CapabilityRequirement, ServiceInfo } from './service.js';
/** One method in a `DynamicService` registration (design §1.5). */
export interface DynamicMethodSpec {
    name: string;
    pattern: 'unary' | 'server_stream' | 'client_stream' | 'bidi_stream';
    request: {
        hash: string;
        display?: string;
    };
    response: {
        hash: string;
        display?: string;
    };
    idempotent?: boolean;
    default_timeout?: number | null;
    requires?: {
        kind: 'role' | 'any_of' | 'all_of';
        roles: string[];
    } | null;
    limits?: {
        max_frame_size?: number;
        response_buffer_bytes?: number;
    };
}
/** The JSON registration form of a `DynamicService` (design §1.5). */
export interface DynamicServiceSpec {
    name: string;
    version: number;
    scope?: 'shared' | 'session';
    requires?: {
        kind: 'role' | 'any_of' | 'all_of';
        roles: string[];
    } | null;
    serialization_modes?: string[];
    producer_language?: string;
    iroh_only?: boolean;
    methods: DynamicMethodSpec[];
    type_defs?: unknown[];
    manifest_json?: string | null;
}
/**
 * A `requires=` value as `{kind, roles}` (or `undefined`). Accepts a
 * {@link CapabilityRequirement} or a role string (one role, `role` kind).
 */
export declare function normalizeRequirement(req: CapabilityRequirement | string | undefined | null): {
    kind: 'role' | 'any_of' | 'all_of';
    roles: string[];
} | undefined;
/** A `@Service` class, an instance of one, or its {@link ServiceInfo}. */
export type ServiceLike = ServiceInfo | object | (new (...args: any[]) => any);
/**
 * Lower a service to its `DynamicService` JSON object (design §1.5).
 * `manifestJson` passes a binding manifest through verbatim (§1.3).
 */
export declare function lowerService(service: ServiceLike, opts?: {
    manifestJson?: string;
}): DynamicServiceSpec;
/** {@link lowerService}, serialized. */
export declare function lowerServiceJson(service: ServiceLike, opts?: {
    manifestJson?: string;
}): string;
/**
 * The contract id Rust derives from the lowered service (it validates the
 * registration too). Equals `contractIdFromContract(fromServiceInfo(info))`.
 */
export declare function dynamicContractId(service: ServiceLike | DynamicServiceSpec): string;
//# sourceMappingURL=lowering.d.ts.map