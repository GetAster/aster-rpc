/**
 * LocalTransport — in-process transport for testing.
 *
 * Executes RPC calls directly against a ServiceRegistry without
 * network I/O or serialization. Useful for unit testing service logic.
 */
import { StatusCode, RpcError } from '../status.js';
import { RpcPattern } from '../types.js';
import { CallContext, buildCallContext } from '../interceptors/base.js';
function invokeHandler(svcInfo, methodInfo, request) {
    const handler = methodInfo.handler;
    const ctx = buildCallContext({
        service: svcInfo.name,
        method: methodInfo.name,
        pattern: methodInfo.pattern,
        idempotent: methodInfo.idempotent,
    });
    const acceptsCtx = methodInfo.acceptsCtx === true;
    return CallContext.runWith(ctx, () => acceptsCtx
        ? handler.call(svcInfo.instance, request, ctx)
        : handler.call(svcInfo.instance, request));
}
/**
 * In-memory receive stream for testing.
 * Wraps a pre-filled buffer and exposes a read() interface.
 */
export class MemRecvStream {
    data;
    pos = 0;
    constructor(data) {
        this.data = data;
    }
    /**
     * Read up to n bytes. Returns null at EOF.
     */
    read(n) {
        if (this.pos >= this.data.byteLength)
            return null;
        const slice = this.data.subarray(this.pos, this.pos + n);
        this.pos += slice.byteLength;
        return slice;
    }
    async readExact(n) {
        if (this.pos + n > this.data.byteLength)
            throw new Error('EOF');
        const slice = this.data.subarray(this.pos, this.pos + n);
        this.pos += n;
        return slice;
    }
}
/**
 * In-process transport that dispatches directly to registered services.
 *
 * @example
 * ```ts
 * const registry = new ServiceRegistry();
 * registry.register(new EchoService());
 * const transport = new LocalTransport(registry);
 *
 * const result = await transport.unary("Echo", "echo", { message: "hi" });
 * ```
 */
export class LocalTransport {
    registry;
    constructor(registry) {
        this.registry = registry;
    }
    async unary(service, method, request, _opts) {
        const [svcInfo, methodInfo] = this.resolve(service, method);
        this.assertPattern(methodInfo, RpcPattern.UNARY);
        return invokeHandler(svcInfo, methodInfo, request);
    }
    async *serverStream(service, method, request, _opts) {
        const [svcInfo, methodInfo] = this.resolve(service, method);
        this.assertPattern(methodInfo, RpcPattern.SERVER_STREAM);
        const gen = invokeHandler(svcInfo, methodInfo, request);
        yield* gen;
    }
    async clientStream(service, method, requests, _opts) {
        const [svcInfo, methodInfo] = this.resolve(service, method);
        this.assertPattern(methodInfo, RpcPattern.CLIENT_STREAM);
        return invokeHandler(svcInfo, methodInfo, requests);
    }
    bidiStream(service, method, _opts) {
        const [svcInfo, methodInfo] = this.resolve(service, method);
        this.assertPattern(methodInfo, RpcPattern.BIDI_STREAM);
        // Create a simple in-process bidi channel
        const requestQueue = [];
        let requestResolve = null;
        let sendClosed = false;
        // Request iterable that the handler reads from
        const requestIterable = {
            [Symbol.asyncIterator]() {
                return {
                    async next() {
                        while (requestQueue.length === 0 && !sendClosed) {
                            await new Promise((r) => { requestResolve = r; });
                        }
                        if (requestQueue.length > 0) {
                            return { value: requestQueue.shift(), done: false };
                        }
                        return { value: undefined, done: true };
                    },
                };
            },
        };
        // Start the handler (with CallContext injection)
        const responseGen = invokeHandler(svcInfo, methodInfo, requestIterable);
        const channel = {
            async send(msg) {
                requestQueue.push(msg);
                requestResolve?.();
                requestResolve = null;
            },
            async *[Symbol.asyncIterator]() {
                yield* responseGen;
            },
            async close() {
                sendClosed = true;
                requestResolve?.();
                requestResolve = null;
            },
            async waitForTrailer() {
                return [StatusCode.OK, ''];
            },
        };
        return channel;
    }
    async close() {
        // Nothing to close for in-process transport
    }
    /** The remote endpoint ID (always 'local' for in-process transport). */
    get remoteId() {
        return 'local';
    }
    resolve(service, method) {
        const result = this.registry.lookupMethod(service, method);
        if (!result) {
            throw new RpcError(StatusCode.NOT_FOUND, `${service}/${method} not found`);
        }
        return result;
    }
    assertPattern(methodInfo, expected) {
        if (methodInfo.pattern !== expected) {
            throw new RpcError(StatusCode.UNIMPLEMENTED, `${methodInfo.name} is ${methodInfo.pattern}, not ${expected}`);
        }
    }
}
//# sourceMappingURL=local.js.map