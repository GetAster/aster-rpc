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
import { AsyncLocalStorage } from 'node:async_hooks';
import { loadNative, requireCjs } from './native.js';
const carrier = new AsyncLocalStorage();
/**
 * Inbound baggage of a call whose server span is not exported (no trace
 * context to hang it on): `currentBaggage()` still sees it.
 */
const baggageOnly = new AsyncLocalStorage();
/** The baggage of the running context, with or without a trace id. */
function activeBaggage() {
    return carrier.getStore()?.baggage ?? baggageOnly.getStore();
}
/** Parse a W3C `baggage` header (properties after `;` are dropped). @internal */
export function parseBaggage(value) {
    const out = {};
    if (!value)
        return out;
    for (const member of value.split(',')) {
        const pair = member.split(';', 1)[0];
        const i = pair.indexOf('=');
        if (i <= 0)
            continue;
        const k = pair.slice(0, i).trim();
        if (!k)
            continue;
        try {
            out[decodeURIComponent(k)] = decodeURIComponent(pair.slice(i + 1).trim());
        }
        catch {
            // A member with a bad escape is skipped.
        }
    }
    return out;
}
/**
 * Run `fn` as an inbound call: the server span's `traceparent` (when it is
 * exported) and the caller's `baggage` header (off the dispatch event; Rust
 * hides the reserved keys from metadata) become the current context. Baggage
 * is visible whether or not the span is exported. @internal
 */
export function withInboundTrace(traceparent, baggage, fn) {
    const members = baggage ? parseBaggage(baggage) : undefined;
    const hasMembers = members !== undefined && Object.keys(members).length > 0;
    const ctx = parseTraceparent(traceparent, hasMembers ? members : undefined);
    if (ctx)
        return carrier.run(ctx, fn);
    return hasMembers ? baggageOnly.run(members, fn) : fn();
}
const TRACEPARENT_RE = /^00-([0-9a-f]{32})-([0-9a-f]{16})-([0-9a-f]{2})$/;
/** Parse a W3C `traceparent` (version 00). `undefined` when malformed. @group Tracing */
export function parseTraceparent(value, baggage) {
    if (!value)
        return undefined;
    const m = TRACEPARENT_RE.exec(value);
    if (!m)
        return undefined;
    if (/^0+$/.test(m[1]) || /^0+$/.test(m[2]))
        return undefined;
    const ctx = { traceId: m[1], spanId: m[2], traceFlags: parseInt(m[3], 16) };
    if (baggage)
        ctx.baggage = baggage;
    return ctx;
}
/** Format a context as a W3C `traceparent`. @group Tracing */
export function formatTraceparent(ctx) {
    return `00-${ctx.traceId}-${ctx.spanId}-${(ctx.traceFlags & 0xff).toString(16).padStart(2, '0')}`;
}
/** The context of the running call or span, if any. @group Tracing */
export function currentTraceContext() {
    return carrier.getStore();
}
/** Trace id of the current context (32 hex characters), if any. @group Tracing */
export function currentTraceId() {
    return carrier.getStore()?.traceId;
}
/** Span id of the current context (16 hex characters), if any. @group Tracing */
export function currentSpanId() {
    return carrier.getStore()?.spanId;
}
/** Baggage of the current context (empty when none). @group Tracing */
export function currentBaggage() {
    return activeBaggage() ?? {};
}
/** The current context as a `traceparent`, if any. @group Tracing */
export function currentTraceparent() {
    const c = carrier.getStore();
    return c ? formatTraceparent(c) : undefined;
}
/**
 * Run `fn` with `ctx` as the current trace context: binding spans started
 * inside parent on it, logs carry its ids, outbound calls propagate it.
 * `ctx` is a {@link TraceContext} or a `traceparent` string (with optional
 * `baggage`). A malformed string runs `fn` unchanged. @group Tracing
 */
export function withTraceContext(ctx, fn, baggage) {
    const resolved = typeof ctx === 'string' ? parseTraceparent(ctx, baggage) : baggage ? { ...ctx, baggage } : ctx;
    return resolved ? carrier.run(resolved, fn) : fn();
}
/**
 * Metadata keys that carry the current context to a callee (W3C
 * `traceparent` and `baggage`), or `{}` when there is none. Spread into an
 * outbound call's metadata; the client does it for Aster calls.
 * @group Tracing
 */
export function traceMetadata() {
    const c = carrier.getStore();
    const out = {};
    if (c)
        out.traceparent = formatTraceparent(c);
    const baggage = c?.baggage ?? baggageOnly.getStore();
    if (baggage) {
        const members = Object.entries(baggage).map(([k, v]) => `${encodeURIComponent(k)}=${encodeURIComponent(v)}`);
        if (members.length)
            out.baggage = members.join(',');
    }
    return out;
}
const KIND_CODE = { internal: 0, server: 1, client: 2, producer: 3, consumer: 4 };
function stringify(attrs) {
    if (!attrs)
        return undefined;
    const out = {};
    for (const [k, v] of Object.entries(attrs))
        out[k] = String(v);
    return out;
}
/** A live binding span. End it exactly once (more calls are ignored). @group Tracing */
export class Span {
    #handle;
    #ended = false;
    /** This span's context; `undefined` for a no-op span (no pipeline). */
    context;
    /** @internal */
    constructor(handle, context) {
        this.#handle = handle;
        this.context = context;
    }
    setAttribute(key, value) {
        return this.setAttributes({ [key]: value });
    }
    setAttributes(attrs) {
        if (!this.#ended)
            loadNative().spanSetAttributes(this.#handle, stringify(attrs));
        return this;
    }
    addEvent(name, attrs) {
        if (!this.#ended)
            loadNative().spanAddEvent(this.#handle, name, stringify(attrs));
        return this;
    }
    /** `ok`, or `error` with a message. */
    setStatus(code, message) {
        if (!this.#ended) {
            loadNative().spanSetStatus(this.#handle, code === 'unset' ? 0 : code === 'ok' ? 1 : 2, message);
        }
        return this;
    }
    /** An `exception` event plus status error. */
    recordError(error) {
        if (this.#ended)
            return this;
        const e = error instanceof Error ? error : new Error(String(error));
        loadNative().spanRecordError(this.#handle, e.name, e.message);
        return this;
    }
    /** End the span and free its native handle. Idempotent. */
    end() {
        if (this.#ended)
            return;
        this.#ended = true;
        try {
            loadNative().spanEnd(this.#handle);
        }
        catch {
            // The pipeline shut down first: its teardown already ended the span.
        }
    }
    [Symbol.dispose]() {
        this.end();
    }
}
/**
 * Start a span under the current context (a root when there is none). It does
 * **not** become the current context: use {@link tracing.withSpan} for that,
 * or run code in `withTraceContext(span.context, …)`. The caller ends it.
 * @group Tracing
 */
export function span(name, options = {}) {
    const native = loadNative();
    const handle = native.spanStart(name, KIND_CODE[options.kind ?? 'internal'], currentTraceparent() ?? null, stringify(options.attributes));
    const tp = native.spanContext(handle);
    const parsed = tp ? parseTraceparent(tp, activeBaggage()) : undefined;
    return new Span(handle, parsed);
}
function runInSpan(s, fn) {
    const call = () => fn(s);
    let result;
    try {
        result = s.context ? carrier.run(s.context, call) : call();
    }
    catch (e) {
        s.recordError(e);
        s.end();
        throw e;
    }
    if (result && typeof result.then === 'function') {
        return result.then((v) => {
            s.end();
            return v;
        }, (e) => {
            s.recordError(e);
            s.end();
            throw e;
        });
    }
    s.end();
    return result;
}
function withSpan(name, a, b) {
    const fn = (typeof a === 'function' ? a : b);
    const opts = typeof a === 'function' ? undefined : a;
    return runInSpan(span(name, toOptions(opts)), fn);
}
async function withSpanAsync(name, a, b) {
    const fn = (typeof a === 'function' ? a : b);
    const opts = typeof a === 'function' ? undefined : a;
    return runInSpan(span(name, toOptions(opts)), fn);
}
/** `{ kind?, attributes? }` is options; anything else is an attribute map. */
function toOptions(v) {
    if (!v)
        return {};
    const keys = Object.keys(v);
    const looksLikeOptions = keys.length > 0 &&
        keys.every((k) => k === 'kind' || k === 'attributes') &&
        (typeof v.attributes === 'object' || typeof v.kind === 'string');
    return looksLikeOptions ? v : { attributes: v };
}
/** The tracing namespace of the design: `tracing.withSpan(...)`. @group Tracing */
export const tracing = {
    span,
    withSpan,
    withSpanAsync,
    withTraceContext,
    currentTraceId,
    currentSpanId,
    currentBaggage,
    currentTraceContext,
    traceMetadata,
};
// ── logging-framework helpers ───────────────────────────────────────────────
/**
 * pino `mixin`: adds `trace_id` and `span_id` of the current context to every
 * line. `const log = pino({ mixin: tracingMixin })`. @group Logging
 */
export function tracingMixin() {
    const c = carrier.getStore();
    return c ? { trace_id: c.traceId, span_id: c.spanId } : {};
}
/**
 * winston format adding `trace_id` and `span_id`:
 * `winston.format.combine(winstonTracingFormat(), winston.format.json())`.
 * winston is an optional peer: it is resolved when this is called, or pass
 * its `format` factory explicitly. @group Logging
 */
export function winstonTracingFormat(format) {
    const factory = format ?? requireCjs('winston').format;
    return factory((info) => {
        const c = carrier.getStore();
        if (c) {
            info.trace_id = c.traceId;
            info.span_id = c.spanId;
        }
        return info;
    });
}
//# sourceMappingURL=tracing.js.map