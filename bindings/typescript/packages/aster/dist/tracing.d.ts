/**
 * Tracing: binding spans and the trace-context carrier.
 *
 * Spans live in the Rust SDK (`aster-otel`), so they are exported with the
 * core `rpc` spans, share the resource and follow the same sampling decision.
 * This module is a thin layer over the native `span*` calls plus an
 * `AsyncLocalStorage` carrier that holds the current span context:
 *
 * - an inbound call runs with the carrier set to the call's server span
 *   (`DispatchEvent.traceparent`), so binding spans and logs parent on it;
 * - {@link tracing.withSpan} makes its span the current one for the callback;
 * - an outbound call made inside the carrier sends it as `traceparent` (and
 *   `baggage`) metadata, which Rust parents the client span on.
 *
 * The four primitives of the design are {@link currentTraceId},
 * {@link currentSpanId}, {@link currentBaggage} and {@link withTraceContext};
 * {@link tracingMixin} (pino) and {@link winstonTracingFormat} wrap them.
 *
 * Without an initialised pipeline (or with `OTEL_SDK_DISABLED`) spans are
 * no-ops: callbacks still run and the carrier is left as it was.
 */
/** The current span context. @group Tracing */
export interface TraceContext {
    /** 32 lowercase hex characters. */
    traceId: string;
    /** 16 lowercase hex characters. */
    spanId: string;
    /** W3C trace flags; bit 0 = sampled. */
    traceFlags: number;
    /** W3C baggage members visible to this context (never put secrets here). */
    baggage?: Readonly<Record<string, string>>;
}
/** Parse a W3C `baggage` header (properties after `;` are dropped). @internal */
export declare function parseBaggage(value: string | null | undefined): Record<string, string>;
/**
 * Run `fn` as an inbound call: the server span's `traceparent` (when it is
 * exported) and the caller's `baggage` header (off the dispatch event; Rust
 * hides the reserved keys from metadata) become the current context. Baggage
 * is visible whether or not the span is exported. @internal
 */
export declare function withInboundTrace<T>(traceparent: string | null | undefined, baggage: string | null | undefined, fn: () => T): T;
/** Parse a W3C `traceparent` (version 00). `undefined` when malformed. @group Tracing */
export declare function parseTraceparent(value: string | null | undefined, baggage?: Readonly<Record<string, string>>): TraceContext | undefined;
/** Format a context as a W3C `traceparent`. @group Tracing */
export declare function formatTraceparent(ctx: Pick<TraceContext, 'traceId' | 'spanId' | 'traceFlags'>): string;
/** The context of the running call or span, if any. @group Tracing */
export declare function currentTraceContext(): TraceContext | undefined;
/** Trace id of the current context (32 hex characters), if any. @group Tracing */
export declare function currentTraceId(): string | undefined;
/** Span id of the current context (16 hex characters), if any. @group Tracing */
export declare function currentSpanId(): string | undefined;
/** Baggage of the current context (empty when none). @group Tracing */
export declare function currentBaggage(): Readonly<Record<string, string>>;
/** The current context as a `traceparent`, if any. @group Tracing */
export declare function currentTraceparent(): string | undefined;
/**
 * Run `fn` with `ctx` as the current trace context: binding spans started
 * inside parent on it, logs carry its ids, outbound calls propagate it.
 * `ctx` is a {@link TraceContext} or a `traceparent` string (with optional
 * `baggage`). A malformed string runs `fn` unchanged. @group Tracing
 */
export declare function withTraceContext<T>(ctx: TraceContext | string, fn: () => T, baggage?: Readonly<Record<string, string>>): T;
/**
 * Metadata keys that carry the current context to a callee (W3C
 * `traceparent` and `baggage`), or `{}` when there is none. Spread into an
 * outbound call's metadata; the client does it for Aster calls.
 * @group Tracing
 */
export declare function traceMetadata(): Record<string, string>;
/** Span kinds. @group Tracing */
export type SpanKind = 'internal' | 'server' | 'client' | 'producer' | 'consumer';
/** Span attribute values are stringified. @group Tracing */
export type SpanAttributes = Record<string, string | number | boolean>;
/** Options for {@link tracing.span}. @group Tracing */
export interface SpanOptions {
    attributes?: SpanAttributes;
    kind?: SpanKind;
}
/** A live binding span. End it exactly once (more calls are ignored). @group Tracing */
export declare class Span {
    #private;
    /** This span's context; `undefined` for a no-op span (no pipeline). */
    readonly context: TraceContext | undefined;
    /** @internal */
    constructor(handle: number, context: TraceContext | undefined);
    setAttribute(key: string, value: string | number | boolean): this;
    setAttributes(attrs: SpanAttributes): this;
    addEvent(name: string, attrs?: SpanAttributes): this;
    /** `ok`, or `error` with a message. */
    setStatus(code: 'unset' | 'ok' | 'error', message?: string): this;
    /** An `exception` event plus status error. */
    recordError(error: unknown): this;
    /** End the span and free its native handle. Idempotent. */
    end(): void;
    [Symbol.dispose](): void;
}
/**
 * Start a span under the current context (a root when there is none). It does
 * **not** become the current context: use {@link tracing.withSpan} for that,
 * or run code in `withTraceContext(span.context, …)`. The caller ends it.
 * @group Tracing
 */
export declare function span(name: string, options?: SpanOptions): Span;
type SpanFn<T> = (span: Span) => T;
/**
 * Run `fn` inside a span that is the current context for the callback; the
 * span ends when `fn` returns (or, for a promise, settles) and records a
 * thrown / rejected error. @group Tracing
 */
declare function withSpan<T>(name: string, fn: SpanFn<T>): T;
declare function withSpan<T>(name: string, attributes: SpanAttributes | SpanOptions | undefined, fn: SpanFn<T>): T;
/** {@link tracing.withSpan} for an async callback. @group Tracing */
declare function withSpanAsync<T>(name: string, fn: SpanFn<Promise<T>>): Promise<T>;
declare function withSpanAsync<T>(name: string, attributes: SpanAttributes | SpanOptions | undefined, fn: SpanFn<Promise<T>>): Promise<T>;
/** The tracing namespace of the design: `tracing.withSpan(...)`. @group Tracing */
export declare const tracing: {
    span: typeof span;
    withSpan: typeof withSpan;
    withSpanAsync: typeof withSpanAsync;
    withTraceContext: typeof withTraceContext;
    currentTraceId: typeof currentTraceId;
    currentSpanId: typeof currentSpanId;
    currentBaggage: typeof currentBaggage;
    currentTraceContext: typeof currentTraceContext;
    traceMetadata: typeof traceMetadata;
};
/**
 * pino `mixin`: adds `trace_id` and `span_id` of the current context to every
 * line. `const log = pino({ mixin: tracingMixin })`. @group Logging
 */
export declare function tracingMixin(): Record<string, string>;
/** The slice of winston's `format` factory this helper needs. @group Logging */
export interface WinstonFormatFactory {
    (transform: (info: Record<string, unknown>) => Record<string, unknown> | false): unknown;
}
/**
 * winston format adding `trace_id` and `span_id`:
 * `winston.format.combine(winstonTracingFormat(), winston.format.json())`.
 * winston is an optional peer: it is resolved when this is called, or pass
 * its `format` factory explicitly. @group Logging
 */
export declare function winstonTracingFormat(format?: WinstonFormatFactory): unknown;
export {};
//# sourceMappingURL=tracing.d.ts.map