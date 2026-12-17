/** Explicit durable audit submission; storage and delivery run in shared Rust. */
import type { NativeAuditOutbox } from '@aster-rpc/transport';
export type AuditOutboxErrorKind = 'invalid_config' | 'invalid_event' | 'event_too_large' | 'storage_full' | 'storage' | 'commit_uncertain' | 'queue_overloaded' | 'maintenance' | 'closed' | 'worker_failed' | 'timeout' | 'delivery_stalled' | 'disposition' | 'not_found' | 'destination_mismatch' | 'integrity_conflict' | 'stale_delivery';
export declare class AuditOutboxError extends Error {
    readonly kind: AuditOutboxErrorKind;
    constructor(kind: AuditOutboxErrorKind, message: string);
}
export interface AuditDestination {
    endpoint: string;
    receiverIdentity?: string;
    authorization?: string;
}
export interface AuditOutboxConfig {
    directory: string;
    destination: AuditDestination;
    /** Default 256 MiB. Exact unsigned 64-bit integer. */
    maxRetainedBytes?: bigint;
    /** Default 64 KiB. */
    maxEventBytes?: number;
}
export type AuditJson = null | boolean | number | string | AuditJson[] | {
    [key: string]: AuditJson;
};
export interface AuditEvent {
    timestampMs: bigint;
    kind: string;
    payload: {
        [key: string]: AuditJson;
    };
}
export interface AuditDeliveryError {
    kind: 'transport' | 'protocol' | 'credentials' | 'rejected' | 'integrity' | 'configuration';
    httpStatus: bigint | null;
    sequence: bigint;
    immediateFlushFailure: boolean;
    message: string;
}
export interface AuditOutboxStatus {
    outboxId: string;
    storageRecovered: boolean;
    committedSequence: bigint;
    pendingRecords: bigint;
    pendingBytes: bigint;
    deadLetterRecords: bigint;
    deadLetterBytes: bigint;
    dispositionReceipts: bigint;
    dispositionBytes: bigint;
    retainedBytes: bigint;
    maxRetainedBytes: bigint;
    queuedRecords: bigint;
    queuedBytes: bigint;
    oldestAgeMs: bigint | null;
    accepting: boolean;
    ready: boolean;
    deliveryState: string;
    lastDeliveryError: AuditDeliveryError | null;
    storageWorkerAlive: boolean;
    deliveryWorkerAlive: boolean;
    maintenance: boolean;
    maintenanceDurationMs: bigint | null;
    closed: boolean;
    durableCommits: bigint;
    lastGroupSize: bigint;
}
export interface AuditDispositionReceipt {
    eventId: string;
    action: string;
    timestampMs: bigint;
    reason: string;
    operatorReference: string;
    destinationFingerprint: string;
    rejection: AuditDeliveryError | null;
}
export interface AuditQuarantineExport {
    eventId: string;
    envelopeBase64: string;
    pending: boolean;
    receipts: AuditDispositionReceipt[];
}
/**
 * One event the receiver acknowledged as durably stored. The outbox writes it
 * in the same local transaction that deletes the event, so an event is either
 * still pending or in this log (until pruned by its count / age bounds).
 * `cursor` increases with each acknowledgement and is never reused: pass the
 * last one seen to continue reading.
 */
export interface AuditAcknowledgement {
    cursor: bigint;
    eventId: string;
    sequence: bigint;
    /** The batch digest the receiver echoed in its durable acknowledgement. */
    batchId: string;
    /** Local Unix milliseconds when the acknowledgement committed. */
    acknowledgedAtMs: bigint;
}
/** The largest page one acknowledgement read returns. */
export declare const AUDIT_ACKNOWLEDGEMENT_PAGE_MAX = 1000;
/**
 * Submission success means durable local acceptance. Delivery is at least once.
 * Discarding a submission promise does not retract accepted work. Close keeps
 * pending records and does not require the receiver to be available.
 */
export declare class AuditOutbox implements AsyncDisposable {
    private readonly native;
    private constructor();
    static open(config: AuditOutboxConfig): Promise<AuditOutbox>;
    /** Share workers, directory lock and capacity with this handle. */
    clone(): AuditOutbox;
    submit(event: AuditEvent): Promise<string>;
    status(): Promise<AuditOutboxStatus>;
    /** Wait for the committed prefix; timeoutMs must be finite and nonnegative. */
    flush(timeoutMs: number): Promise<void>;
    close(): Promise<void>;
    reconfigure(value: AuditDestination): Promise<void>;
    quarantine(eventId: string, reason: string, operatorReference: string): Promise<void>;
    export(eventId: string): Promise<AuditQuarantineExport>;
    replay(eventId: string): Promise<void>;
    /**
     * Up to `limit` (1..1000) logged acknowledgements with a cursor greater
     * than `after`, oldest first. Pass `0n` to start at the oldest retained
     * entry. Pruning by the configured bounds shows as a gap in cursors, never
     * a reordering.
     */
    acknowledgements(after?: bigint, limit?: number): Promise<AuditAcknowledgement[]>;
    /**
     * {@link acknowledgements}, but when nothing follows `after` yet it waits
     * up to `waitMs` (at most one hour) for the next acknowledgement. Resolves
     * with an empty page when the wait ends first.
     */
    waitAcknowledgements(after: bigint, limit: number, waitMs: number): Promise<AuditAcknowledgement[]>;
    /**
     * Every acknowledgement with a cursor greater than `after`, as they commit,
     * until `signal` aborts (the iteration then ends), the loop breaks, or the
     * outbox fails (the iteration throws). Lossless while entries are
     * retained: record the last `cursor` to resume after a restart.
     *
     * ```ts
     * for await (const ack of outbox.watchAcknowledgements(lastCursor, { signal })) {
     *   markDelivered(ack.eventId);
     *   lastCursor = ack.cursor;
     * }
     * ```
     */
    watchAcknowledgements(after?: bigint, options?: {
        signal?: AbortSignal;
    }): AsyncGenerator<AuditAcknowledgement, void, undefined>;
    [Symbol.asyncDispose](): Promise<void>;
}
/** The native handle behind `outbox`, for a server that records into it. @internal */
export declare function nativeOutbox(outbox: AuditOutbox | undefined): NativeAuditOutbox | undefined;
//# sourceMappingURL=audit-outbox.d.ts.map