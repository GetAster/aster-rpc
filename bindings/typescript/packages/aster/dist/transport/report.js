/**
 * Call reports: which node served a call through peer selection and what each
 * attempt did. Wraps the native `aster::connect::CallReport`.
 */
import { loadNative } from '../native.js';
/**
 * What a call through peer selection did. Pass one as a call's `report`
 * option and read it after the call returns. Each call clears it first, so a
 * reused report holds the latest call; a call on a single connection leaves
 * it empty.
 *
 * ```ts
 * const report = new CallReport();
 * await orders.place(order, { report });
 * console.log(report.servedBy, report.attempts.length);
 * ```
 */
export class CallReport {
    /** @internal */
    native;
    constructor() {
        this.native = new (loadNative().CallReport)();
    }
    /** The node (hex id) that answered the call, if one did. */
    get servedBy() {
        return this.native.servedBy ?? undefined;
    }
    /** Every attempt, in order. */
    get attempts() {
        return this.native.attempts;
    }
    toString() {
        return this.native.describe();
    }
}
//# sourceMappingURL=report.js.map