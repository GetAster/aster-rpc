/**
 * Custom metrics over the Rust OpenTelemetry pipeline.
 *
 * The built-in RPC, admission, connection and transport metrics are recorded
 * in Rust (`aster.rpc.server.*`, `aster.admission.*`, ...); this module is for
 * the application's own instruments. They live on the same `MeterProvider`
 * (scope `aster.app`), so they reach the OTLP exporter and `/metrics` with the
 * built-ins.
 *
 * ```ts
 * const created = metrics.counter('portal.workspace.created', {
 *   description: 'Workspaces created', unit: '1',
 * });
 * created.add(1, { recipe: 'node' });
 * ```
 *
 * Instruments may be declared before observability starts: a handle that a
 * pipeline shutdown freed is declared again on the next record. Recording
 * with no pipeline is a no-op in Rust.
 */
import { loadNative } from './native.js';
const KIND_COUNTER = 1;
const KIND_UP_DOWN = 2;
const KIND_HISTOGRAM = 3;
const KIND_GAUGE = 4;
function strings(attrs) {
    if (!attrs)
        return undefined;
    const out = {};
    for (const [k, v] of Object.entries(attrs))
        out[k] = String(v);
    return out;
}
function isGone(e) {
    return e instanceof Error && /no such (instrument|attribute set) handle/.test(e.message);
}
/**
 * An interned attribute set: build it once, pass it to every record on a hot
 * path to skip rebuilding the attribute list. @group Metrics
 */
export class AttributeSet {
    attributes;
    #handle = 0;
    constructor(attributes) {
        this.attributes = Object.freeze(strings(attributes) ?? {});
    }
    /** @internal The native handle, declared on first use and after a shutdown. */
    handle(fresh = false) {
        if (this.#handle === 0 || fresh) {
            this.#handle = loadNative().attrsetNew({ ...this.attributes });
        }
        return this.#handle;
    }
}
class Instrument {
    kind;
    name;
    options;
    #handle = 0;
    constructor(kind, name, options) {
        this.kind = kind;
        this.name = name;
        this.options = options;
        // Declared eagerly so a bad name or a kind clash fails at the call site.
        this.declare();
    }
    declare() {
        this.#handle = loadNative().instrumentNew(this.kind, this.name, this.options.description, this.options.unit, this.options.autoAttrs, this.options.cardinalityLimit, this.options.boundaries);
        return this.#handle;
    }
    /** Run one native record, redeclaring once if a shutdown freed the handles. */
    send(call, attributes) {
        const pick = (fresh) => attributes instanceof AttributeSet
            ? [attributes.handle(fresh), undefined]
            : [undefined, strings(attributes)];
        try {
            const [set, attrs] = pick(false);
            call(this.#handle, set, attrs);
        }
        catch (e) {
            if (!isGone(e))
                throw e;
            const [set, attrs] = pick(true);
            call(this.declare(), set, attrs);
        }
    }
}
/** Monotonic sum. @group Metrics */
export class Counter extends Instrument {
    /** @internal */
    constructor(name, options) {
        super(KIND_COUNTER, name, options);
    }
    /** Add a non-negative integer (default 1). */
    add(value = 1, attributes) {
        this.send((h, set, attrs) => loadNative().metricAddU64(h, value, set, attrs), attributes);
    }
}
/** Sum that may go down. @group Metrics */
export class UpDownCounter extends Instrument {
    /** @internal */
    constructor(name, options) {
        super(KIND_UP_DOWN, name, options);
    }
    /** Add an integer (negative to decrease). */
    add(value, attributes) {
        this.send((h, set, attrs) => loadNative().metricAddI64(h, value, set, attrs), attributes);
    }
}
/** Distribution of values. @group Metrics */
export class Histogram extends Instrument {
    /** @internal */
    constructor(name, options) {
        super(KIND_HISTOGRAM, name, options);
    }
    record(value, attributes) {
        this.send((h, set, attrs) => loadNative().metricRecordF64(h, value, set, attrs), attributes);
    }
}
/** Last value. @group Metrics */
export class Gauge extends Instrument {
    /** @internal */
    constructor(name, options) {
        super(KIND_GAUGE, name, options);
    }
    record(value, attributes) {
        this.send((h, set, attrs) => loadNative().metricRecordF64(h, value, set, attrs), attributes);
    }
}
/** The metrics namespace of the design: `metrics.counter(...)`. @group Metrics */
export const metrics = {
    counter: (name, options = {}) => new Counter(name, options),
    upDownCounter: (name, options = {}) => new UpDownCounter(name, options),
    histogram: (name, options = {}) => new Histogram(name, options),
    gauge: (name, options = {}) => new Gauge(name, options),
    /** Intern an attribute set for a hot path. */
    attributes: (attributes) => new AttributeSet(attributes),
};
//# sourceMappingURL=metrics.js.map