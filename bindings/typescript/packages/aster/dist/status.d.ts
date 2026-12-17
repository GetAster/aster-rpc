/**
 * Aster RPC status codes and error hierarchy.
 *
 * Spec reference: S6.5 (status codes).
 *
 * Codes 0-16 mirror gRPC's google.rpc.Code semantically. Codes 100+
 * are Aster-native and have no gRPC equivalent. The 17-99 range is
 * reserved as a buffer in case gRPC ever extends its enum.
 *
 * A common gripe with gRPC's status codes is that there are too few
 * to express the variety of failures real services actually hit.
 * The 100+ space gives Aster room to mint more precise codes over
 * time, signalling clearly that they are intentionally separate
 * from the gRPC vocabulary.
 *
 * @group Errors
 */
export declare const StatusCode: {
    readonly OK: 0;
    readonly CANCELLED: 1;
    readonly UNKNOWN: 2;
    readonly INVALID_ARGUMENT: 3;
    readonly DEADLINE_EXCEEDED: 4;
    readonly NOT_FOUND: 5;
    readonly ALREADY_EXISTS: 6;
    readonly PERMISSION_DENIED: 7;
    readonly RESOURCE_EXHAUSTED: 8;
    readonly FAILED_PRECONDITION: 9;
    readonly ABORTED: 10;
    readonly OUT_OF_RANGE: 11;
    readonly UNIMPLEMENTED: 12;
    readonly INTERNAL: 13;
    readonly UNAVAILABLE: 14;
    readonly DATA_LOSS: 15;
    readonly UNAUTHENTICATED: 16;
    /**
     * The wire payload doesn't match the published contract: e.g. the
     * JSON dict has fields the receiver's `@WireType` class doesn't
     * declare, or vice versa. Distinct from INVALID_ARGUMENT because
     * the violation is about data SHAPE, not value, and shape
     * violations can occur at any nesting depth (a top-level
     * INVALID_ARGUMENT label doesn't apply when the bad field is two
     * objects deep). The producer owns the contract; consumers must
     * use the field names defined by the producer's manifest.
     */
    readonly CONTRACT_VIOLATION: 101;
};
export type StatusCode = (typeof StatusCode)[keyof typeof StatusCode];
export declare function statusName(code: StatusCode): string;
/**
 * Base error class for Aster RPC errors.
 * @group Errors
 */
/** The `RpcStatus` detail key a draining server sets (value `"true"`). */
export declare const DRAINING_DETAIL_KEY = "aster.draining";
/** The QUIC application close code a draining server closes connections with. */
export declare const DRAIN_CLOSE_CODE = 503;
/** Call metadata: the resource a holder-routed call is for (`_internal/docs/aster-rpc/specs/260401_Aster-SPEC.md` §6.4.1). */
export declare const LEASE_RESOURCE_METADATA = "aster.lease.resource";
/** Call metadata: the epoch the client's authority gave for it (decimal). */
export declare const LEASE_EPOCH_METADATA = "aster.lease.epoch";
/** Status detail: the node does not hold the resource (`"true"`). */
export declare const NOT_HOLDER_DETAIL_KEY = "aster.lease.not_holder";
/** Status detail: the epoch the node holds (`"0"` when none); informational. */
export declare const LEASE_EPOCH_DETAIL_KEY = "aster.lease.epoch";
export declare class RpcError extends Error {
    readonly code: StatusCode;
    readonly details: Record<string, string>;
    constructor(code: StatusCode, message?: string, details?: Record<string, string>);
    /**
     * Whether this is a draining server's answer: `UNAVAILABLE` with the
     * `aster.draining` detail, for a call it refused or a connection it closed
     * with the drain close code. Retrying on the same connection cannot
     * succeed; reconnect to another replica.
     */
    get isDraining(): boolean;
    /** Create the most specific RpcError subclass for a status code. */
    static fromStatus(code: StatusCode, message?: string, details?: Record<string, string>): RpcError;
}
export declare class CancelledError extends RpcError {
    constructor(message?: string, details?: Record<string, string>);
}
export declare class UnknownRpcError extends RpcError {
    constructor(message?: string, details?: Record<string, string>);
}
export declare class InvalidArgumentError extends RpcError {
    constructor(message?: string, details?: Record<string, string>);
}
export declare class DeadlineExceededError extends RpcError {
    constructor(message?: string, details?: Record<string, string>);
}
export declare class NotFoundError extends RpcError {
    constructor(message?: string, details?: Record<string, string>);
}
export declare class AlreadyExistsError extends RpcError {
    constructor(message?: string, details?: Record<string, string>);
}
export declare class PermissionDeniedError extends RpcError {
    constructor(message?: string, details?: Record<string, string>);
}
export declare class ResourceExhaustedError extends RpcError {
    constructor(message?: string, details?: Record<string, string>);
}
export declare class FailedPreconditionError extends RpcError {
    constructor(message?: string, details?: Record<string, string>);
}
export declare class AbortedError extends RpcError {
    constructor(message?: string, details?: Record<string, string>);
}
export declare class OutOfRangeError extends RpcError {
    constructor(message?: string, details?: Record<string, string>);
}
export declare class UnimplementedError extends RpcError {
    constructor(message?: string, details?: Record<string, string>);
}
export declare class InternalError extends RpcError {
    constructor(message?: string, details?: Record<string, string>);
}
export declare class UnavailableError extends RpcError {
    constructor(message?: string, details?: Record<string, string>);
}
export declare class DataLossError extends RpcError {
    constructor(message?: string, details?: Record<string, string>);
}
export declare class UnauthenticatedError extends RpcError {
    constructor(message?: string, details?: Record<string, string>);
}
/**
 * Raised when the wire payload doesn't match the published contract.
 *
 * Carries the offending field names in `details.unexpected_fields`
 * (comma-separated, repr-sanitized).
 *
 * @group Errors
 */
export declare class ContractViolationError extends RpcError {
    constructor(message?: string, details?: Record<string, string>);
}
/**
 * A handler's answer when it finds it does not hold `resource` (Rust
 * `aster::rpc::not_holder`): throw it. `FAILED_PRECONDITION` with
 * `aster.lease.not_holder = "true"` and `aster.lease.epoch = heldEpoch` (0
 * when none), after delivery, so the client re-asks its authority and
 * retries only an idempotent method.
 * @group Errors
 */
export declare function notHolder(resource: string, heldEpoch?: number): FailedPreconditionError;
//# sourceMappingURL=status.d.ts.map