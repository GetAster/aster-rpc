/**
 * Holder routing on a server (O4 D1; Rust `aster::rpc::HeldResources`):
 * what the server holds, checked before dispatch. Keys:
 * `_internal/docs/aster-rpc/specs/260401_Aster-SPEC.md` §6.4.1.
 */
import type { HeldEntry, HeldResources as NativeHeldResources } from '@aster-rpc/transport';
import type { Lease } from './lease.js';
import type { CoordinationLease } from './coordination.js';
/**
 * What a server holds, from `AsterServer.heldResources()`. A call carrying
 * `aster.lease.resource` for a resource not held here (at the call's
 * `aster.lease.epoch` or newer) is refused before dispatch with
 * `FAILED_PRECONDITION` and `aster.lease.not_holder`.
 * @group Server and Client
 */
export declare class HeldResources {
    /** @internal */
    readonly native: NativeHeldResources;
    /** @internal */
    constructor(
    /** @internal */
    native: NativeHeldResources);
    /** Record `resource` at `epoch`, held (default) or not. */
    set(resource: string, epoch: number, held?: boolean): void;
    /** Forget `resource`: calls for it are refused. */
    remove(resource: string): void;
    /** `resource`'s entry, or `null` when it is not in the table. */
    get(resource: string): HeldEntry | null;
    /**
     * Follow a grantor {@link Lease}: held at its epoch now, not held once it
     * is released, fenced, lost or dropped. Throws for a released lease.
     */
    track(lease: Lease): void;
    /**
     * Follow a {@link CoordinationLease} under its key read as UTF-8 (the
     * resource a `coordination:` target routes by). Throws for a released
     * lease.
     */
    trackCoordination(lease: CoordinationLease): void;
}
//# sourceMappingURL=held.d.ts.map