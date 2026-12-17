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
/** Instrument declaration options. @group Metrics */
export interface InstrumentOptions {
    description?: string;
    /** UCUM unit (`'1'`, `'ms'`, `'By'`). */
    unit?: string;
    /**
     * Attribute keys merged in from the current call's extractors. Accepted
     * and stored; merging is not active yet (Rust per-call cache, later step).
     */
    autoAttrs?: string[];
    /** Series limit override; `0`/unset = the SDK default (2000). Not active yet. */
    cardinalityLimit?: number;
    /**
     * Histograms only: explicit bucket upper bounds, finite and strictly
     * increasing. Unset: a histogram with unit `'s'` gets the RPC duration
     * buckets (0.005 .. 10 s, like `aster.rpc.server.duration`); any other
     * unit gets the SDK default, which is millisecond-scaled.
     */
    boundaries?: number[];
}
/** Attribute values are stringified. @group Metrics */
export type Attributes = Record<string, string | number | boolean>;
/**
 * An interned attribute set: build it once, pass it to every record on a hot
 * path to skip rebuilding the attribute list. @group Metrics
 */
export declare class AttributeSet {
    #private;
    readonly attributes: Readonly<Record<string, string>>;
    constructor(attributes: Attributes);
    /** @internal The native handle, declared on first use and after a shutdown. */
    handle(fresh?: boolean): number;
}
declare abstract class Instrument {
    #private;
    private readonly kind;
    readonly name: string;
    readonly options: InstrumentOptions;
    protected constructor(kind: number, name: string, options: InstrumentOptions);
    private declare;
    /** Run one native record, redeclaring once if a shutdown freed the handles. */
    protected send(call: (handle: number, set: number | undefined, attrs: Record<string, string> | undefined) => void, attributes: Attributes | AttributeSet | undefined): void;
}
/** Monotonic sum. @group Metrics */
export declare class Counter extends Instrument {
    /** @internal */
    constructor(name: string, options: InstrumentOptions);
    /** Add a non-negative integer (default 1). */
    add(value?: number, attributes?: Attributes | AttributeSet): void;
}
/** Sum that may go down. @group Metrics */
export declare class UpDownCounter extends Instrument {
    /** @internal */
    constructor(name: string, options: InstrumentOptions);
    /** Add an integer (negative to decrease). */
    add(value: number, attributes?: Attributes | AttributeSet): void;
}
/** Distribution of values. @group Metrics */
export declare class Histogram extends Instrument {
    /** @internal */
    constructor(name: string, options: InstrumentOptions);
    record(value: number, attributes?: Attributes | AttributeSet): void;
}
/** Last value. @group Metrics */
export declare class Gauge extends Instrument {
    /** @internal */
    constructor(name: string, options: InstrumentOptions);
    record(value: number, attributes?: Attributes | AttributeSet): void;
}
/** The metrics namespace of the design: `metrics.counter(...)`. @group Metrics */
export declare const metrics: {
    counter: (name: string, options?: InstrumentOptions) => Counter;
    upDownCounter: (name: string, options?: InstrumentOptions) => UpDownCounter;
    histogram: (name: string, options?: InstrumentOptions) => Histogram;
    gauge: (name: string, options?: InstrumentOptions) => Gauge;
    /** Intern an attribute set for a hot path. */
    attributes: (attributes: Attributes) => AttributeSet;
};
export {};
//# sourceMappingURL=metrics.d.ts.map