/**
 * Call reports: which node served a call through peer selection and what each
 * attempt did. Wraps the native `aster::connect::CallReport`.
 */
import type { CallReport as NativeCallReport } from '@aster-rpc/transport';
/** One attempt of a call. */
export interface CallAttempt {
    /** The node tried (lowercase hex id). */
    node: string;
    /** `ok`, `failed`, `dial_failed`, `refused`, `draining` or `ambiguous`. */
    outcome: string;
    /** How long the attempt took, dial included, in milliseconds. */
    elapsedMs: number;
}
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
export declare class CallReport {
    /** @internal */
    readonly native: NativeCallReport;
    constructor();
    /** The node (hex id) that answered the call, if one did. */
    get servedBy(): string | undefined;
    /** Every attempt, in order. */
    get attempts(): CallAttempt[];
    toString(): string;
}
//# sourceMappingURL=report.d.ts.map