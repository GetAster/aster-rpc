/**
 * Client interceptors.
 *
 * `createClient(Service, transport, { interceptors })` (and
 * `AsterClientWrapper` with `interceptors`) takes the same {@link Interceptor}
 * values a server does, with the semantics of the Python client
 * (`bindings/python/aster/client.py`) and the Go / .NET / Java ports:
 *
 * - `onRequest` runs in order on each request message, `onResponse` in order
 *   on each response message, `onError` in reverse order on a failed call (a
 *   `null` return swallows the error: a unary or client-stream call then
 *   resolves `undefined`, a stream just ends). The {@link CallContext}
 *   carries service, method, pattern, metadata (hooks may add to `metadata`:
 *   the call is sent with it), the deadline and `idempotent`.
 * - The hooks run once per logical call, around the one native call. Retry,
 *   backoff, the circuit breaker and the deadline budget are Rust core's, on
 *   the channel under the transport (`[connect] deadline_ms`,
 *   `[connect.retry]`, `[connect.breaker]`; see `ConnectConfig`): a retried
 *   call is still one call to the hooks, and its `CallReport` shows the
 *   attempts.
 */
import { applyErrorInterceptors, applyRequestInterceptors, applyResponseInterceptors, buildCallContext, normalizeError, } from './interceptors/base.js';
import { RpcPattern } from './types.js';
/** The hooks of a client. */
export class ClientChain {
    hooks;
    constructor(interceptors) {
        this.hooks = [...interceptors];
    }
    /** True when there is nothing to apply (the client takes the plain path). */
    get empty() {
        return this.hooks.length === 0;
    }
    async unary(transport, m, request, opts) {
        const ctx = this.context(m, opts);
        try {
            const req = await applyRequestInterceptors(this.hooks, ctx, request);
            const res = await transport.unary(m.service, m.method, req, callOptions(opts, ctx));
            return await applyResponseInterceptors(this.hooks, ctx, res);
        }
        catch (e) {
            return this.failed(ctx, e);
        }
    }
    async clientStream(transport, m, requests, opts) {
        const ctx = this.context(m, opts);
        const hooks = this.hooks;
        async function* wrapped() {
            for await (const item of requests)
                yield await applyRequestInterceptors(hooks, ctx, item);
        }
        try {
            const res = await transport.clientStream(m.service, m.method, wrapped(), callOptions(opts, ctx));
            return await applyResponseInterceptors(hooks, ctx, res);
        }
        catch (e) {
            return this.failed(ctx, e);
        }
    }
    serverStream(transport, m, request, opts) {
        const ctx = this.context(m, opts);
        const hooks = this.hooks;
        return (async function* () {
            const req = await applyRequestInterceptors(hooks, ctx, request);
            try {
                for await (const item of transport.serverStream(m.service, m.method, req, callOptions(opts, ctx))) {
                    yield await applyResponseInterceptors(hooks, ctx, item);
                }
            }
            catch (e) {
                const error = await applyErrorInterceptors(hooks, ctx, normalizeError(e));
                if (error !== null)
                    throw error;
            }
        })();
    }
    bidi(transport, m, opts) {
        const ctx = this.context(m, opts);
        const inner = transport.bidiStream(m.service, m.method, callOptions(opts, ctx));
        if (this.hooks.length === 0)
            return inner;
        return new InterceptedBidiChannel(inner, this.hooks, ctx);
    }
    context(m, opts) {
        return buildCallContext({
            service: m.service,
            method: m.method,
            metadata: { ...opts.metadata },
            deadlineSecs: opts.deadlineSecs,
            isStreaming: m.pattern !== RpcPattern.UNARY,
            pattern: m.pattern,
            idempotent: m.idempotent,
        });
    }
    /** A failed call goes through `onError`; a `null` return swallows it. */
    async failed(ctx, e) {
        const error = await applyErrorInterceptors(this.hooks, ctx, normalizeError(e));
        if (error !== null)
            throw error;
        return undefined;
    }
}
/** The options of the call: the hooks' metadata over the caller's. */
function callOptions(opts, ctx) {
    return { ...opts, metadata: ctx.metadata };
}
/** A bidi channel whose messages run through the hooks. */
class InterceptedBidiChannel {
    inner;
    hooks;
    ctx;
    constructor(inner, hooks, ctx) {
        this.inner = inner;
        this.hooks = hooks;
        this.ctx = ctx;
    }
    async send(msg) {
        await this.inner.send(await applyRequestInterceptors(this.hooks, this.ctx, msg));
    }
    async *[Symbol.asyncIterator]() {
        try {
            for await (const item of this.inner) {
                yield await applyResponseInterceptors(this.hooks, this.ctx, item);
            }
        }
        catch (e) {
            const error = await applyErrorInterceptors(this.hooks, this.ctx, normalizeError(e));
            if (error !== null)
                throw error;
        }
    }
    close() {
        return this.inner.close();
    }
    waitForTrailer() {
        return this.inner.waitForTrailer();
    }
    get cancel() {
        return this.inner.cancel?.bind(this.inner);
    }
}
//# sourceMappingURL=client-interceptors.js.map