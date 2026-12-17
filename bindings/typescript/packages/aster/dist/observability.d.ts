/**
 * Observability: the OpenTelemetry pipeline, Rust log records, and `/metrics`.
 *
 * Everything is configured and run in Rust (`aster-otel`); this module starts
 * it and delivers Rust's `tracing` events to a JavaScript log sink.
 *
 * ```ts
 * await initObservability({ serviceName: 'portal', logFilter: 'warn,aster=debug' });
 * setLogSink(pinoSink(logger));             // or winstonSink(...), or your own
 * // ...
 * await shutdownObservability();            // flushes; also done on 'beforeExit'
 * ```
 *
 * **Starting.** `AsterServer.start()` and `AsterClient.connect()` start the
 * pipeline from the environment (`OTEL_*`, `ASTER_*`) when you have not.
 * Call {@link initObservability} before them to configure it in code; a
 * different configuration afterwards is an error (the SDK globals are
 * process-wide).
 *
 * **Log delivery.** The bridge hands batches of records to your sink over a
 * non-blocking, weak native callback (a bounded queue: a stalled event loop
 * drops batches and counts them, see {@link logStats}). Under Bun, where that
 * callback can stall, records are drained by a short unref'd timer instead
 * ({@link LogDeliveryOptions.poll}); the same fallback engages in Node if the
 * native watchdog fires without any callback running.
 *
 * **Exit.** `process.on('beforeExit')` drains pending records and flushes the
 * exporters. `beforeExit` does not fire on an explicit `process.exit()`:
 * `await shutdownObservability()` (or `runtime.close()`) first.
 */
import type { RustLogRecord, LogStats, ObservabilityOptions } from '@aster-rpc/transport';
export type { RustLogRecord, LogStats, ObservabilityOptions };
/** Receives each Rust log record. Runs on the JavaScript thread. @group Logging */
export type LogSink = (record: RustLogRecord) => void;
/** Level names by `RustLogRecord.level` (1 error .. 5 trace). @group Logging */
export declare const LOG_LEVELS: readonly ["", "error", "warn", "info", "debug", "trace"];
/** `HAS_TRACE`, `IN_CALL`, `SYNTHETIC` (drop report) and `AUDIT` bits of `RustLogRecord.flags`. @group Logging */
export declare const LogFlag: {
    readonly HasTrace: 1;
    readonly InCall: 2;
    readonly Synthetic: 4;
    readonly Audit: 8;
};
/**
 * The default sink: warn and error go to `console.warn` / `console.error`;
 * everything else is dropped. @group Logging
 */
export declare const consoleSink: LogSink;
/** The slice of a pino logger {@link pinoSink} needs. @group Logging */
export interface PinoLike {
    [level: string]: unknown;
}
/** The slice of a winston logger {@link winstonSink} needs. @group Logging */
export interface WinstonLike {
    log(entry: Record<string, unknown>): unknown;
}
/**
 * Deliver Rust records to a pino logger at the matching level, with the
 * record's fields, `logger`, `aster_origin: "rust"` and, inside a traced call,
 * `trace_id` / `span_id`. Pino filters by its own level. @group Logging
 */
export declare function pinoSink(logger: PinoLike): LogSink;
/**
 * Deliver Rust records to a winston logger (`trace` maps to `silly`), with the
 * same fields as {@link pinoSink}. @group Logging
 */
export declare function winstonSink(logger: WinstonLike): LogSink;
/** Options for {@link setLogDelivery}. @group Logging */
export interface LogDeliveryOptions {
    /**
     * Drain with a timer instead of the native callback. Default: `true` under
     * Bun, `false` elsewhere.
     */
    poll?: boolean;
    /** Poll interval in ms (default 250). */
    pollIntervalMs?: number;
    /** Most records per native batch (default 256). */
    maxBatch?: number;
    /**
     * Queued native calls (of 64) above which small batches are coalesced into
     * full ones instead of sent (default 32). `64` never coalesces: a batch the
     * bounded queue refuses is dropped and counted in `logStats().sinkDropped`.
     */
    holdAbove?: number;
}
/** Drain whatever is queued in Rust into the sink now. Returns the count. @group Logging */
export declare function pollLogs(max?: number): number;
/**
 * Start the pipeline, or join the running one. Idempotent calls with the same
 * configuration are fine; a different one fails. Opens the Rust log bridge
 * (unless `logBridge: false`) and starts delivering records to the current
 * sink (the {@link consoleSink} until {@link setLogSink}). Pair every call with
 * {@link shutdownObservability}. @group Observability
 */
export declare function initObservability(options?: ObservabilityOptions): Promise<void>;
/**
 * Start the pipeline from the environment unless something started it
 * (the implicit init of `AsterServer.start()` / `AsterClient.connect()`).
 * @group Observability
 */
export declare function ensureObservability(): Promise<void>;
/**
 * Release one {@link initObservability} reference. The last reference flushes
 * and stops the exporters and closes the log bridge. Resolves `false` when
 * there was nothing to release. @group Observability
 */
export declare function shutdownObservability(timeoutMs?: number): Promise<boolean>;
/** Flush spans, metrics and OTLP logs now (bounded by `timeoutMs`). @group Observability */
export declare function flushObservability(timeoutMs?: number): Promise<void>;
/**
 * Set where Rust's log records go; `null` restores the {@link consoleSink}.
 * Takes effect for records not yet delivered. @group Logging
 */
export declare function setLogSink(next: LogSink | null): void;
/**
 * Tune delivery before {@link initObservability} (or restart it: if a sink
 * is running it is restarted with the new options). @group Logging
 */
export declare function setLogDelivery(options: LogDeliveryOptions): void;
/**
 * Change which Rust events reach the sink: `EnvFilter` directives such as
 * `warn,aster::rpc=debug`. `aster::audit=info` is always kept. The cost of a
 * disabled event in Rust is one atomic load. @group Logging
 */
export declare function setLogFilter(directives: string): void;
/** Delivery counters: records forwarded, dropped by the bounded queue, polled. @group Logging */
export declare function logStats(): LogStats;
/**
 * The OTel Prometheus scrape (what `/metrics` serves), or `null` when no
 * pull reader exists (no `HealthServer` has started, or `OTEL_SDK_DISABLED`).
 * @group Observability
 */
export declare function prometheusText(): string | null;
//# sourceMappingURL=observability.d.ts.map