/**
 * Holder routing on a server (O4 D1; Rust `aster::rpc::HeldResources`):
 * what the server holds, checked before dispatch. Keys:
 * `_internal/docs/aster-rpc/specs/260401_Aster-SPEC.md` §6.4.1.
 */
/**
 * What a server holds, from `AsterServer.heldResources()`. A call carrying
 * `aster.lease.resource` for a resource not held here (at the call's
 * `aster.lease.epoch` or newer) is refused before dispatch with
 * `FAILED_PRECONDITION` and `aster.lease.not_holder`.
 * @group Server and Client
 */
export class HeldResources {
    native;
    /** @internal */
    constructor(
    /** @internal */
    native) {
        this.native = native;
    }
    /** Record `resource` at `epoch`, held (default) or not. */
    set(resource, epoch, held = true) {
        this.native.set(resource, epoch, held);
    }
    /** Forget `resource`: calls for it are refused. */
    remove(resource) {
        this.native.remove(resource);
    }
    /** `resource`'s entry, or `null` when it is not in the table. */
    get(resource) {
        return this.native.get(resource);
    }
    /**
     * Follow a grantor {@link Lease}: held at its epoch now, not held once it
     * is released, fenced, lost or dropped. Throws for a released lease.
     */
    track(lease) {
        this.native.track(lease.native);
    }
    /**
     * Follow a {@link CoordinationLease} under its key read as UTF-8 (the
     * resource a `coordination:` target routes by). Throws for a released
     * lease.
     */
    trackCoordination(lease) {
        this.native.trackCoordination(lease.native);
    }
}
//# sourceMappingURL=held.js.map