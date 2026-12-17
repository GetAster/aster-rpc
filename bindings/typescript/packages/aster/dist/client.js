/**
 * Client stub generation.
 *
 * Creates a typed client proxy from a @Service-decorated class.
 * Uses JavaScript Proxy for method interception with full TypeScript
 * type inference — calling `client.echo(req)` has the correct types.
 */
import { RpcPattern } from './types.js';
import { RpcError, StatusCode } from './status.js';
import { getServiceInfo } from './service.js';
import { LocalTransport } from './transport/local.js';
import { ClientChain } from './client-interceptors.js';
/**
 * Typed service client wrapper — provides service metadata accessors
 * alongside the proxy methods. Returned by createClient().
 */
export class ServiceClient {
    proxy;
    _name;
    _version;
    constructor(serviceClass, transport, options) {
        // eslint-disable-next-line @typescript-eslint/no-explicit-any
        this.proxy = createClient(serviceClass, transport, options);
        const info = getServiceInfo(serviceClass);
        this._name = info?.name ?? serviceClass.name;
        this._version = info?.version ?? 1;
    }
    /** The RPC service name. */
    get serviceName() { return this._name; }
    /** The RPC service version. */
    get serviceVersion() { return this._version; }
}
/**
 * Per-call options over client-wide ones: `call` fields win, metadata merges
 * key by key (`call`'s values win), `select` terms are ANDed. Used by every client kind (typed proxy,
 * generated clients, `ProxyClient`).
 */
export function mergeCallOptions(base, call) {
    if (!call)
        return { ...base, metadata: base?.metadata ? { ...base.metadata } : undefined };
    const out = { ...base };
    for (const [k, v] of Object.entries(call)) {
        if (v !== undefined)
            out[k] = v;
    }
    out.metadata = base?.metadata || call.metadata ? { ...base?.metadata, ...call.metadata } : undefined;
    // Selector terms are comma-separated and ANDed: a per-call `select`
    // narrows the client-wide one, as Rust `CallOptions::select` does.
    if (base?.select && call.select)
        out.select = `${base.select},${call.select}`;
    return out;
}
/**
 * The options argument of a typed or proxy client call, if any: `args[optsIndex]`
 * when it is a plain options object (not a request stream, not a class
 * instance such as a request message).
 */
export function callOptionsArg(args, optsIndex) {
    const v = args[optsIndex];
    if (v == null || typeof v !== 'object' || Array.isArray(v))
        return undefined;
    if (Symbol.asyncIterator in v || Symbol.iterator in v)
        return undefined;
    const proto = Object.getPrototypeOf(v);
    if (proto !== Object.prototype && proto !== null)
        return undefined;
    return v;
}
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
export function createLocalClient(serviceClass, registry, options) {
    const transport = new LocalTransport(registry);
    return createClient(serviceClass, transport, options);
}
/**
 * Sleep for a given number of seconds (convenience for timeout tests).
 */
export async function timeSleep(seconds) {
    return new Promise(resolve => setTimeout(resolve, seconds * 1000));
}
/**
 * Build a CallOptions object with explicit timeout and metadata.
 */
export function timeouts(timeoutS, metadata) {
    return {
        deadlineSecs: timeoutS,
        metadata,
    };
}
export function createClient(serviceClass, transport, options) {
    const serviceInfo = getServiceInfo(serviceClass);
    if (!serviceInfo) {
        throw new TypeError(`${serviceClass.name} is not decorated with @Service.`);
    }
    const chain = new ClientChain(options?.interceptors ?? []);
    return typedProxy(serviceInfo, transport, chain, options, undefined);
}
function typedProxy(serviceInfo, transport, chain, options, defaults) {
    return new Proxy({}, {
        get(_target, prop) {
            if (prop === 'close') {
                return () => transport.close();
            }
            // Promise resolution sniffs `.then`; this is not a thenable.
            if (prop === 'then')
                return undefined;
            if (prop === 'withOptions' && !serviceInfo.methods.has('withOptions')) {
                return (opts) => typedProxy(serviceInfo, transport, chain, options, opts);
            }
            if (typeof prop !== 'string')
                return undefined;
            const methodInfo = serviceInfo.methods.get(prop);
            if (!methodInfo)
                return undefined;
            return (...args) => {
                // A bidi call takes no request: its options come first. Every other
                // pattern takes the request (or request stream), then the options.
                const request = args[0];
                const callOpts = methodInfo.pattern === RpcPattern.BIDI_STREAM
                    ? callOptionsArg(args, 0) ?? callOptionsArg(args, 1)
                    : callOptionsArg(args, 1);
                const clientWide = {
                    version: serviceInfo.version,
                    metadata: options?.metadata,
                };
                const opts = mergeCallOptions(mergeCallOptions(clientWide, defaults), callOpts);
                opts.metadata ??= {};
                opts.hintType = methodInfo.requestType;
                opts.idempotent ??= methodInfo.idempotent;
                if (!chain.empty) {
                    const m = {
                        service: serviceInfo.name,
                        method: methodInfo.name,
                        pattern: methodInfo.pattern,
                        idempotent: methodInfo.idempotent,
                    };
                    switch (methodInfo.pattern) {
                        case RpcPattern.UNARY:
                            return chain.unary(transport, m, request, opts);
                        case RpcPattern.SERVER_STREAM:
                            return chain.serverStream(transport, m, request, opts);
                        case RpcPattern.CLIENT_STREAM:
                            return chain.clientStream(transport, m, request, opts);
                        case RpcPattern.BIDI_STREAM:
                            return chain.bidi(transport, m, opts);
                    }
                }
                switch (methodInfo.pattern) {
                    case RpcPattern.UNARY:
                        return transport.unary(serviceInfo.name, methodInfo.name, request, opts);
                    case RpcPattern.SERVER_STREAM:
                        return transport.serverStream(serviceInfo.name, methodInfo.name, request, opts);
                    case RpcPattern.CLIENT_STREAM:
                        return transport.clientStream(serviceInfo.name, methodInfo.name, request, opts);
                    case RpcPattern.BIDI_STREAM:
                        return transport.bidiStream(serviceInfo.name, methodInfo.name, opts);
                    default:
                        throw new RpcError(StatusCode.UNIMPLEMENTED, `Unknown pattern: ${methodInfo.pattern}`);
                }
            };
        },
    });
}
//# sourceMappingURL=client.js.map