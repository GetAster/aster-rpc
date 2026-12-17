/**
 * Structured logging for Aster services.
 *
 * Provides JSON and text format logging with request correlation,
 * sensitive field masking, and standard log fields.
 */
/** Request context stored via AsyncLocalStorage for correlation. */
export interface RequestContext {
    service: string;
    method: string;
    requestId: string;
    peer?: string;
}
/** Run a callback with request context attached to all logs within. */
export declare function withRequestContext<T>(ctx: RequestContext, fn: () => T): T;
/** Get the current request context (if any). */
export declare function getRequestContext(): RequestContext | undefined;
type LogLevel = 'debug' | 'info' | 'warning' | 'error';
export interface LoggerOptions {
    format?: 'json' | 'text';
    level?: LogLevel;
    mask?: boolean;
    /**
     * Also export every record this logger prints through the Rust OTel logs
     * SDK (path B, see {@link emitLog}), with the current trace ids. Off by
     * default; needs `initObservability({ otlpLogs: true })` to export.
     */
    otlp?: boolean;
    /** Logger name on exported records. Default `app`. */
    name?: string;
}
/** Severity names {@link emitLog} accepts, mapped to `aster_log_level_t`. */
export type EmitLevel = 'error' | 'warning' | 'warn' | 'info' | 'debug' | 'trace';
/**
 * Path B of the observability design (3.4): write an application log record
 * into the Rust OpenTelemetry logs SDK, so it is exported over OTLP next to
 * the Rust records. A quiet no-op unless the pipeline exports logs
 * (`initObservability({ otlpLogs: true })` or `OTEL_LOGS_EXPORTER`). It never
 * blocks, and cannot loop back into the Rust log bridge (it emits no Rust
 * event). The record carries the current trace context unless `traceparent`
 * is given. Field values are rendered with `String()`. @group Logging
 */
export declare function emitLog(level: EmitLevel, message: string, fields?: Record<string, unknown>, options?: {
    logger?: string;
    timestampMs?: number;
    traceparent?: string;
}): void;
/** Simple structured logger. For production, swap with pino. */
export declare class AsterLogger {
    private format;
    private minLevel;
    private mask;
    private otlp;
    private name;
    constructor(opts?: LoggerOptions);
    debug(msg: string, fields?: Record<string, unknown>): void;
    info(msg: string, fields?: Record<string, unknown>): void;
    warning(msg: string, fields?: Record<string, unknown>): void;
    warn(msg: string, fields?: Record<string, unknown>): void;
    error(msg: string, fields?: Record<string, unknown>): void;
    private log;
}
/** Create a logger from AsterConfig values. */
export declare function createLogger(opts?: LoggerOptions): AsterLogger;
export {};
//# sourceMappingURL=logging.d.ts.map