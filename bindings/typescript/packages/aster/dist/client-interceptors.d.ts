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
import { type Interceptor } from './interceptors/base.js';
import type { AsterTransport, BidiChannel, CallOptions } from './transport/base.js';
import { RpcPattern } from './types.js';
/** What the chain needs to know about the method being called. */
export interface ClientMethod {
    service: string;
    method: string;
    pattern: RpcPattern;
    idempotent: boolean;
}
/** The hooks of a client. */
export declare class ClientChain {
    private readonly hooks;
    constructor(interceptors: readonly Interceptor[]);
    /** True when there is nothing to apply (the client takes the plain path). */
    get empty(): boolean;
    unary(transport: AsterTransport, m: ClientMethod, request: unknown, opts: CallOptions): Promise<unknown>;
    clientStream(transport: AsterTransport, m: ClientMethod, requests: AsyncIterable<unknown>, opts: CallOptions): Promise<unknown>;
    serverStream(transport: AsterTransport, m: ClientMethod, request: unknown, opts: CallOptions): AsyncIterable<unknown>;
    bidi(transport: AsterTransport, m: ClientMethod, opts: CallOptions): BidiChannel;
    private context;
    /** A failed call goes through `onError`; a `null` return swallows it. */
    private failed;
}
//# sourceMappingURL=client-interceptors.d.ts.map