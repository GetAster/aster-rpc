/**
 * Client stub generation.
 *
 * Creates a typed client proxy from a @Service-decorated class.
 * Uses JavaScript Proxy for method interception with full TypeScript
 * type inference — calling `client.echo(req)` has the correct types.
 */
import type { AsterTransport, CallOptions } from './transport/base.js';
import { ServiceRegistry } from './service.js';
import type { Interceptor } from './interceptors/base.js';
/**
 * Typed service client wrapper — provides service metadata accessors
 * alongside the proxy methods. Returned by createClient().
 */
export declare class ServiceClient<T extends object> {
    readonly proxy: AsterClient<T>;
    private readonly _name;
    private readonly _version;
    constructor(serviceClass: new (...args: any[]) => T, transport: AsterTransport, options?: ClientOptions);
    /** The RPC service name. */
    get serviceName(): string;
    /** The RPC service version. */
    get serviceVersion(): number;
}
/** Options for creating a client. */
export interface ClientOptions {
    /** Default metadata for all calls. */
    metadata?: Record<string, string>;
    /**
     * Client interceptors: hooks on every call pattern, run once per call.
     * Retry, breaker and the default deadline are `[connect]` policy in Rust
     * (see `client-interceptors.ts`).
     */
    interceptors?: Interceptor[];
}
/**
 * Type helper: extracts the client interface from a service class.
 *
 * For each @Rpc method `foo(req: A): Promise<B>`, the client has
 * `foo(req: A, opts?: CallOptions): Promise<B>`. A bidi method takes only
 * the options: `chat(opts?)`.
 */
export type AsterClient<T> = {
    [K in keyof T as T[K] extends (...args: any[]) => any ? K : never]: T[K] extends (...args: infer A) => infer R ? (...args: [...A, opts?: CallOptions]) => R : never;
} & {
    /** Close the underlying transport. */
    close(): Promise<void>;
    /**
     * A copy of this client whose calls (every method, every pattern) carry
     * `options`: deadline, metadata, session id, serialization mode, signal.
     * Replaces options set by an earlier `withOptions`; a call's own options
     * merge over these (metadata key by key). Cheap, so build one per request.
     */
    withOptions(options: CallOptions): AsterClient<T>;
};
/**
 * Per-call options over client-wide ones: `call` fields win, metadata merges
 * key by key (`call`'s values win), `select` terms are ANDed. Used by every client kind (typed proxy,
 * generated clients, `ProxyClient`).
 */
export declare function mergeCallOptions(base?: CallOptions, call?: CallOptions): CallOptions;
/**
 * The options argument of a typed or proxy client call, if any: `args[optsIndex]`
 * when it is a plain options object (not a request stream, not a class
 * instance such as a request message).
 */
export declare function callOptionsArg(args: readonly unknown[], optsIndex: number): CallOptions | undefined;
/**
 * Create a typed client from a @Service-decorated class.
 *
 * @example
 * ```ts
 * const client = createClient(EchoService, transport);
 * const result = await client.echo(new EchoRequest({ message: "hi" }));
 * ```
 */
/**
 * Create a typed client backed by an in-process LocalTransport (for testing).
 */
export declare function createLocalClient<T extends new (...args: any[]) => any>(serviceClass: T, registry: ServiceRegistry, options?: ClientOptions): AsterClient<InstanceType<T>>;
/**
 * Sleep for a given number of seconds (convenience for timeout tests).
 */
export declare function timeSleep(seconds: number): Promise<void>;
/**
 * Build a CallOptions object with explicit timeout and metadata.
 */
export declare function timeouts(timeoutS: number, metadata?: Record<string, string>): CallOptions;
export declare function createClient<T extends new (...args: any[]) => any>(serviceClass: T, transport: AsterTransport, options?: ClientOptions): AsterClient<InstanceType<T>>;
//# sourceMappingURL=client.d.ts.map