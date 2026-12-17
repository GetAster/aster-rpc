/**
 * Expose — local services over Aster (Rust `aster::expose`).
 *
 * Three target shapes on a node's {@link Expose} registry:
 *
 * ```ts
 * const host = await Node.start({ alpns: ['aster-expose/demo'] });
 * const expose = host.expose();
 *
 * // 1. A local TCP socket (raw L4 splice; your own server, any protocol).
 * expose.exposeSocket('web', '127.0.0.1:8080', async ({ peer }) => allowed.has(peer));
 *
 * // 2. A JavaScript HTTP handler, one upcall per request.
 * expose.exposeHttp('app', async (req) => {
 *   const body = await req.readBody();
 *   return { status: 201, headers: { 'content-type': 'text/plain' }, body: Buffer.concat([Buffer.from('hi '), body]) };
 * }, { authorize: async ({ peer }) => allowed.has(peer) });
 *
 * // 3. Act as an edge: peers register routes, a JavaScript policy decides.
 * const router = new EdgeRouter();
 * expose.serveRoutes(router, ({ specs }) => specs.filter((s) => s.host.endsWith('.example')));
 *
 * const server = host.serveExpose(expose, ['aster-expose/demo']);
 * ```
 *
 * Consumer side, on a connection to that ALPN:
 *
 * ```ts
 * const conn = await client.connect(host.addr, 'aster-expose/demo');
 * const stream = await conn.openExposeStream('web');                        // socket target
 * const resp = await relayHttp(conn, 'app', { method: 'POST', body: 'you' }); // HTTP target
 * const reg = await requestRoute(conn, [{ host: 'a.example', port: 443, serviceId: 'app' }]);
 * const up = await relayHttpStream(conn, 'app', { method: 'PUT', body: chunks() }); // streamed both ways
 * for await (const chunk of up.body) sink(chunk);
 * ```
 *
 * **Streaming consumer** ({@link relayHttpStream}): the request `body` may be
 * text, bytes or an (async) iterable of chunks, uploaded with backpressure;
 * the response `body` is an {@link HttpRelayBody} (`read()`, `for await`,
 * `await response.readBody(limit)`). The exchange is full duplex: the call
 * resolves as soon as the response head is in, possibly before the body is
 * uploaded (an early `413`, or a handler that streams back as it reads), and
 * the upload carries on in the background until it is done, the handler stops
 * reading, or you close the response body before its end (which resets an
 * unfinished upload; a response that has ended cleanly leaves the upload to
 * finish). If the body iterator throws, the request is reset (the handler
 * sees a failed body, never a truncated one); before the head the iterator's
 * own error rejects the call, after it the error goes to `onUploadError`
 * (default `console.warn`). A handler can proxy by returning the relayed
 * response, or its `body`. {@link relayHttpStreaming} is the low-level form:
 * JavaScript has no deterministic drop, so an upload you leave unfinished
 * stalls the handler until the connection idles out.
 *
 * **Authorization** (kind `expose_authorize`) runs once per `(connection,
 * service)`: an error or timeout applies the kind's failure mode
 * (fail-closed by default).
 *
 * **HTTP handlers** (kind `expose_http`). `request.body` is a `Buffer` when
 * the request declared a `content-length` of at most `inlineRequestMax`
 * (64 KiB), else an {@link HttpBodyStream} to `await read()` or `for await`
 * over (`await request.readBody()` covers both). Return an
 * {@link HttpResponse} (or a `string` / `Uint8Array` for a `200`) whose
 * `body` is a string / bytes (sent inline with the head) or a sync / async
 * iterable of chunks (streamed after the head; each write awaits the queue,
 * so a slow consumer is backpressure on your iterator), finished with
 * `trailers`. The kind's timeout (`policies.expose_http`, default 5 s)
 * bounds the time to the response *head* only; raise it for long-polling
 * handlers. A handler that throws answers `500` (the message is logged,
 * never sent), a timeout `504`, a missing handler `501`, an unusable value
 * `502`; an error while streaming aborts the response (the consumer sees a
 * failed response, never a truncated body). When the consumer goes away
 * before the head, `ctx.signal` aborts; after it, the next `write` rejects
 * with a `cancelled` {@link HttpBodyError} and your iterator is closed.
 * `HEAD` responses keep their headers and drop the body. Trailers do not
 * cross the relay hop yet (`aster-expose` V2).
 *
 * **Route policies** (kind `expose_route_policy`): the callback returns the
 * granted {@link RouteSpec}s or their indexes (`true`: all, `false`: none).
 * No usable answer applies the failure mode: fail-closed grants nothing,
 * fail-open grants every requested route.
 * @module
 */
import type { Expose as NativeExpose, HttpBodyHandle as NativeHttpBodyHandle, HttpRelayBody as NativeHttpRelayBody, HttpRelayResponse as NativeHttpRelayResponse, HttpUpload as NativeHttpUpload, IrohConnection, RouteRegistration as NativeRouteRegistration, EdgeRouter as NativeEdgeRouter } from '@aster-rpc/transport';
import type { NodeId } from './node.js';
import type { AsterServer } from './runtime.js';
import { type UpcallContext, type Upcalls } from './upcalls.js';
/** Who is asking for an exposed service. @group Expose */
export interface ExposeAuthorizeRequest {
    serviceId: string;
    /** The authenticated peer. */
    peer: NodeId;
    /** Metadata the peer attached to the connection. */
    metadata: Uint8Array;
}
/** Admit (`true`) or refuse a peer for one service. @group Expose */
export type ExposeAuthorizer = (request: ExposeAuthorizeRequest, ctx: UpcallContext) => Promise<boolean> | boolean;
/** One header (or trailer): lowercase `name`, raw `value` bytes. @group Expose */
export interface HttpHeader {
    readonly name: string;
    readonly value: Buffer;
}
/**
 * Headers to send: an object (`string`, bytes, or an array of them per
 * name) or `[name, value]` pairs. Names are lowercased.
 * @group Expose
 */
export type HttpHeadersInit = Record<string, string | Uint8Array | ReadonlyArray<string | Uint8Array>> | Iterable<readonly [string, string | Uint8Array] | HttpHeader>;
/** HTTP version of a request. @group Expose */
export type HttpVersion = 'HTTP/0.9' | 'HTTP/1.0' | 'HTTP/1.1' | 'HTTP/2' | 'HTTP/3';
/** A body chunk. @group Expose */
export type HttpBodyChunk = string | Uint8Array;
/** A response body: inline bytes / text, or a sync / async iterable of chunks. @group Expose */
export type HttpResponseBody = HttpBodyChunk | Iterable<HttpBodyChunk> | AsyncIterable<HttpBodyChunk> | null | undefined;
/** A body operation failed. @group Expose */
export declare class HttpBodyError extends Error {
    /**
     * `unknown_stream`, `cancelled` (the consumer went away), `too_large`,
     * `chunk_too_large`, `finished`, `timeout`, `read`, `invalid_trailers`
     * or `blocking_on_runtime`.
     */
    readonly kind: string;
    /** The stable ABI code (1-9). */
    readonly code: number;
    readonly name = "HttpBodyError";
    constructor(message: string, 
    /**
     * `unknown_stream`, `cancelled` (the consumer went away), `too_large`,
     * `chunk_too_large`, `finished`, `timeout`, `read`, `invalid_trailers`
     * or `blocking_on_runtime`.
     */
    kind: string, 
    /** The stable ABI code (1-9). */
    code: number);
}
/**
 * One exchange's body handle (`request.handle`; also `request.body` when
 * the request body streams). Read the request body with `await read()` or
 * `for await (const chunk of stream)`. The runtime writes a streamed
 * response through it after the head; `write` / `finish` / `abort` are
 * there for handlers that drive it themselves. A rejected call throws an
 * {@link HttpBodyError}.
 * @group Expose
 */
export declare class HttpBodyStream implements AsyncIterable<Buffer> {
    private readonly handle;
    /** @internal */
    constructor(handle: NativeHttpBodyHandle);
    get streamId(): number;
    /** The next request-body chunk (at most `max` bytes), or `null` at the end. */
    read(max?: number): Promise<Buffer | null>;
    [Symbol.asyncIterator](): AsyncGenerator<Buffer, void, undefined>;
    /**
     * Queue a response-body chunk, resolving once it is queued (waits while
     * the queue is full: backpressure). Write after the response head.
     */
    write(chunk: HttpBodyChunk): Promise<void>;
    /** Queue a chunk without waiting: `false` when the queue is full (nothing queued). */
    tryWrite(chunk: HttpBodyChunk): boolean;
    /** End the response body, optionally with trailers. */
    finish(trailers?: HttpHeadersInit): void;
    /** Abort the response: the consumer sees a failed response, not a truncated one. */
    abort(message?: string): void;
}
/** One HTTP request for an {@link HttpHandler}. @group Expose */
export declare class HttpRequest {
    readonly serviceId: string;
    /**
     * The transport-authenticated node (`null` off the relay: refuse it if
     * you attribute requests).
     */
    readonly peer: NodeId | null;
    readonly streamId: number;
    readonly version: HttpVersion;
    readonly method: string;
    readonly uri: string;
    readonly headers: readonly HttpHeader[];
    /** `Buffer` (inline) or the {@link HttpBodyStream} to read it from. */
    readonly body: Buffer | HttpBodyStream;
    /** The exchange's body handle either way. */
    readonly handle: HttpBodyStream;
    /** @internal */
    constructor(serviceId: string, 
    /**
     * The transport-authenticated node (`null` off the relay: refuse it if
     * you attribute requests).
     */
    peer: NodeId | null, streamId: number, version: HttpVersion, method: string, uri: string, headers: readonly HttpHeader[], 
    /** `Buffer` (inline) or the {@link HttpBodyStream} to read it from. */
    body: Buffer | HttpBodyStream, 
    /** The exchange's body handle either way. */
    handle: HttpBodyStream);
    /** The first value of header `name` (case-insensitive) as text, or `undefined`. */
    header(name: string): string | undefined;
    /** The whole request body; `limit` rejects with `too_large` past that many bytes. */
    readBody(limit?: number): Promise<Buffer>;
}
/** A handler's answer. @group Expose */
export interface HttpResponse {
    /** 100-999 (default 200). */
    status?: number;
    headers?: HttpHeadersInit;
    /** Inline bytes / text, or an iterable of chunks (streamed). Default empty. */
    body?: HttpResponseBody;
    /** Sent after a streamed body. */
    trailers?: HttpHeadersInit;
}
/**
 * A JavaScript HTTP service for {@link Expose.exposeHttp}: answer one
 * request. A `string` / `Uint8Array` is a `200`; throwing is a `500`.
 * `ctx.signal` aborts when the consumer goes away before the head or the
 * kind's timeout passes.
 * @group Expose
 */
export type HttpHandler = (request: HttpRequest, ctx: UpcallContext) => Promise<HttpResponse | HttpStreamResponse | HttpBodyChunk | AsyncIterable<HttpBodyChunk>> | HttpResponse | HttpStreamResponse | HttpBodyChunk | AsyncIterable<HttpBodyChunk>;
/** Options of {@link Expose.exposeHttp}. @group Expose */
export interface ExposeHttpOptions {
    /** Per-`(connection, service)` admission; omitted admits every peer that reaches the ALPN. */
    authorize?: ExposeAuthorizer;
    /** A declared body of at most this many bytes arrives inline (default 65 536). */
    inlineRequestMax?: number;
    /** Cap on the request body: a declared length over it is a `413` without calling the handler. */
    maxRequestBody?: number;
    /** Cap on the response body: inline over it is a `502`, streamed is aborted. */
    maxResponseBody?: number;
    /** Largest single body chunk (default 1 MiB, > 0): reads return at most this many bytes, writes split. */
    maxChunk?: number;
    /** Response chunks queued before a write waits (default 8). */
    responseBuffer?: number;
}
/**
 * A route an edge binds for a peer: `host` (`""` = any) and `port` (`0` =
 * the listener's default) to match, carried as `protocol` to the origin's
 * exposed `serviceId`.
 * @group Expose
 */
export interface RouteSpec {
    host: string;
    port?: number;
    protocol?: 'http' | 'tcp';
    serviceId: string;
}
/** What an edge's {@link RoutePolicy} is asked. @group Expose */
export interface RoutePolicyRequest {
    /** The authenticated registering peer. */
    peer: NodeId;
    /** Metadata the peer attached to its registration. */
    metadata: Uint8Array;
    specs: readonly Required<RouteSpec>[];
    /**
     * The registering peer's verified claims, path → values (e.g.
     * `{ scope: ['ops'], 'attr.aster.route.name': ['alice'] }`). Filled when
     * {@link Expose.serveRoutes} was given `claimsFrom`; empty otherwise.
     */
    claims: Readonly<Record<string, readonly string[]>>;
}
/**
 * Which requested routes to grant: the specs (or indexes into
 * `request.specs`); `true` grants all, `false` none.
 * @group Expose
 */
export type RoutePolicy = (request: RoutePolicyRequest, ctx: UpcallContext) => Promise<boolean | Iterable<Required<RouteSpec> | number>> | boolean | Iterable<Required<RouteSpec> | number>;
/** A live route of an {@link EdgeRouter}. @group Expose */
export interface EdgeRoute {
    serviceId: string;
    protocol: 'http' | 'tcp';
    /** The origin node. */
    node: NodeId;
}
/**
 * An edge's `(host, port) -> origin route` table, filled by
 * {@link Expose.serveRoutes} as peers register routes.
 * @group Expose
 */
export declare class EdgeRouter {
    /** @internal */
    readonly native: NativeEdgeRouter;
    /**
     * The live routes for `(host, port)` (then `(host, 0)`), one per origin,
     * ordered by origin id; empty when none.
     */
    lookup(host: string, port?: number): EdgeRoute[];
    /** Drop `origin`'s route for `(host, port)`, or every origin's when `origin` is omitted. */
    unregister(host: string, port?: number, origin?: NodeId | string): void;
}
/**
 * A live route registration ({@link requestRoute}): the edge keeps the
 * routes bound while it is open. `close()` ends it.
 * @group Expose
 */
export declare class RouteRegistration implements AsyncDisposable {
    private readonly native;
    /** The requested routes the edge granted. */
    readonly granted: readonly Required<RouteSpec>[];
    /** @internal */
    constructor(native: NativeRouteRegistration);
    get closed(): boolean;
    /** End the registration (the edge evicts the routes). Idempotent. */
    close(): Promise<void>;
    [Symbol.asyncDispose](): Promise<void>;
}
/** A buffered request for {@link relayHttp}. @group Expose */
export interface RelayHttpRequest {
    /** Default `GET`. */
    method?: string;
    /** Default `/`. */
    uri?: string;
    headers?: HttpHeadersInit;
    body?: HttpBodyChunk;
}
/** The collected response of {@link relayHttp}. @group Expose */
export interface RelayedHttpResponse {
    status: number;
    headers: readonly HttpHeader[];
    body: Buffer;
    /** The first value of header `name` (case-insensitive) as text, or `undefined`. */
    header(name: string): string | undefined;
}
/**
 * Relay one buffered HTTP request to the HTTP service `serviceId` on
 * `conn` and collect the response. Rejects when the response fails
 * mid-body (never a truncated body) or the service refuses. Trailers do not
 * cross the relay hop yet.
 * @group Expose
 */
export declare function relayHttp(conn: IrohConnection, serviceId: string, request?: RelayHttpRequest): Promise<RelayedHttpResponse>;
/**
 * The request body of a streaming relay exchange
 * ({@link relayHttpStreaming}). Write chunks (awaiting each is the
 * backpressure), then `finish()`, or `abort()` to reset the request.
 *
 * **JavaScript has no deterministic drop: an upload left unfinished (neither
 * `finish()` nor `abort()`) keeps the handler's request body open and stalls
 * the handler until the connection idles out.** {@link relayHttpStream}
 * does this bookkeeping for you.
 * @group Expose
 */
export declare class HttpUpload {
    private readonly native;
    /** @internal */
    constructor(native: NativeHttpUpload);
    /** The largest piece one write queues (bigger chunks are split). */
    get maxChunk(): number;
    /** Whether the upload is over: finished, aborted, or the request is gone (writes would fail). */
    get closed(): boolean;
    /**
     * Queue a chunk, resolving once it is queued (waits while the buffer is
     * full). Rejects with an {@link HttpBodyError}: `cancelled` when the
     * request is gone (stop producing), `finished` after `finish()` / `abort()`.
     */
    write(chunk: HttpBodyChunk): Promise<void>;
    /** Queue a chunk (at most `maxChunk` bytes) without waiting: `false` when the buffer is full (nothing queued). */
    tryWrite(chunk: HttpBodyChunk): boolean;
    /** End the request body cleanly (queued chunks are still sent). A second end throws `finished`. */
    finish(): void;
    /** End the request body with an error: the request is reset and the handler sees a failed body, never a truncated one. */
    abort(message?: string): void;
}
/**
 * The response body of a streaming relay exchange: `await read()`, or
 * `for await (const chunk of body)`. A response that failed partway rejects
 * with a `read` {@link HttpBodyError} (code 7) on every read, never a clean
 * end. `close()` stops it early (the handler's further writes are
 * cancelled); so does `await using`, and leaving a `for await` early.
 * Returning it (or the whole response) from an {@link HttpHandler} proxies
 * it.
 * @group Expose
 */
export declare class HttpRelayBody implements AsyncIterable<Buffer>, AsyncDisposable {
    private readonly native;
    /** @internal */
    constructor(native: NativeHttpRelayBody);
    /** The largest chunk a read returns. */
    get maxChunk(): number;
    /** Whether `close()` was called. */
    get closed(): boolean;
    /** The next chunk (at most `max` bytes, and at most `maxChunk`), or `null` at the end (sticky). */
    read(max?: number): Promise<Buffer | null>;
    /** Stop reading; later reads reject `cancelled`. Idempotent. */
    close(): void;
    [Symbol.asyncIterator](): AsyncGenerator<Buffer, void, undefined>;
    [Symbol.asyncDispose](): Promise<void>;
}
/**
 * A streamed response: the head and an {@link HttpRelayBody}. An
 * {@link HttpHandler} can return it as its own answer to proxy it (the body
 * streams through without buffering).
 * @group Expose
 */
export declare class HttpStreamResponse {
    readonly status: number;
    readonly headers: readonly HttpHeader[];
    readonly body: HttpRelayBody;
    /** @internal */
    constructor(status: number, headers: readonly HttpHeader[], body: HttpRelayBody);
    /** The first value of header `name` (case-insensitive) as text, or `undefined`. */
    header(name: string): string | undefined;
    /**
     * The whole body. `limit`: reject with `too_large` past that many bytes
     * (the body is closed first).
     */
    readBody(limit?: number): Promise<Buffer>;
}
/** A running streaming exchange until its response head is in. @group Expose */
export declare class HttpStreamPending {
    private readonly native;
    /** @internal */
    constructor(native: NativeHttpRelayResponse);
    /**
     * The response. Resolves as soon as the head is in, possibly while the
     * upload is still going (full duplex; keep writing); rejects when the
     * exchange failed before the head (refused, unknown service, upload
     * aborted, connection lost) or was cancelled. Call it once.
     */
    wait(): Promise<HttpStreamResponse>;
    /** Cancel the exchange: the request is reset and `wait()` rejects. No effect once the head is in. */
    cancel(): void;
}
/** Options of {@link relayHttpStreaming}. @group Expose */
export interface RelayHttpStreamingOptions {
    /** Default `GET`. */
    method?: string;
    /** Default `/`. */
    uri?: string;
    headers?: HttpHeadersInit;
    /** Largest upload piece and largest read (default 1 MiB, > 0). */
    maxChunk?: number;
    /** Upload chunks buffered before a write waits (default 8, > 0). */
    capacity?: number;
}
/** Options of {@link relayHttpStream}. @group Expose */
export interface RelayHttpStreamOptions extends RelayHttpStreamingOptions {
    /**
     * The request body: text, bytes, an (async) iterable of chunks, or none.
     * An iterable is pulled with backpressure.
     */
    body?: HttpResponseBody;
    /**
     * Abort the call until the response head is in: the request is reset and
     * the promise rejects with `signal.reason`. (After the head, close the
     * body yourself.)
     */
    signal?: AbortSignal;
    /**
     * Called when the request body source fails (or an upload write fails
     * unexpectedly) after the head has been returned, when the call can no
     * longer reject. The request has been reset by then. Defaults to a
     * `console.warn`. Not called for failures before the head (those reject the
     * call), nor when the upload simply ends because the handler stopped
     * reading or the response body was closed. Must not throw.
     */
    onUploadError?: (error: unknown) => void;
}
/**
 * Low level: start one HTTP exchange with `serviceId` on `conn`, streamed
 * both ways. Returns the {@link HttpUpload} to write the request body
 * through and the {@link HttpStreamPending} response, at once; the exchange
 * is already running.
 *
 * You must drive the upload yourself, concurrently with `response.wait()`:
 * the exchange is full duplex, so `wait()` resolves as soon as the head is
 * in, possibly mid-upload, and you keep writing after it. A write refused
 * because the server stopped reading rejects `cancelled`; closing the
 * response body before its end resets an unfinished upload (a response that
 * ended cleanly leaves it to finish). **JavaScript has no deterministic drop: an
 * upload left neither finished nor aborted stalls the handler until the
 * connection idles out**, so `finish()` or `abort()` it on every path, and
 * `cancel()` the response if you give up. {@link relayHttpStream} does that
 * bookkeeping.
 *
 * Throws at once on an invalid method, URI, header or option.
 * @group Expose
 */
export declare function relayHttpStreaming(conn: IrohConnection, serviceId: string, options?: RelayHttpStreamingOptions): {
    upload: HttpUpload;
    response: HttpStreamPending;
};
/**
 * Consumer side: one HTTP exchange with `serviceId` on `conn`, streamed
 * both ways. `options.body` may be text, bytes, an (async) iterable of
 * chunks or nothing; chunks are uploaded with backpressure. Resolves to an
 * {@link HttpStreamResponse} whose `body` is an {@link HttpRelayBody} to
 * `read()`, `for await` over, or collect with `await response.readBody()`.
 *
 * ```ts
 * const resp = await relayHttpStream(conn, 'app', { method: 'PUT', uri: '/up', body: chunks() });
 * for await (const chunk of resp.body) sink(chunk);
 * ```
 *
 * **Full duplex.** The promise resolves as soon as the response head is in,
 * possibly while the body is still uploading (an early `413`, or a handler
 * that echoes as it reads); the upload keeps running in the background. It
 * ends when the source is exhausted, when the handler stops reading (the
 * source is then closed), or when you close the response body before its end
 * (`close()`, `await using`, leaving `for await` early), which resets an
 * unfinished upload; a response that has ended cleanly leaves the upload to
 * finish. `options.signal` covers the call only until the head: after it the
 * upload continues, and closing the body is how you stop it.
 *
 * **Failures never truncate.** If the body iterable throws, the request is
 * reset (the handler sees a failed body, never a short complete one). Before
 * the head, your iterator's own error rejects the call, not the relay reset
 * it caused. After the head the call has already resolved, so the error is
 * passed to `options.onUploadError` (default: `console.warn`) instead. The
 * upload is aborted on every path that did not finish cleanly. A
 * response that fails partway rejects `read()` with a `read`
 * {@link HttpBodyError}; closing the body early (`close()`, `await using`,
 * leaving `for await`) cancels the handler's writes.
 *
 * A handler can proxy by returning the relayed response (or just its
 * `body`) from {@link Expose.exposeHttp}; pass `request.body` as the body to
 * stream the request through too.
 * @group Expose
 */
export declare function relayHttpStream(conn: IrohConnection, serviceId: string, options?: RelayHttpStreamOptions): Promise<HttpStreamResponse>;
/**
 * Ask the edge at the other end of `conn` to route `specs` to this node,
 * attaching `metadata` for its route policy. Hold the registration for the
 * routes to stay live.
 * @group Expose
 */
export declare function requestRoute(conn: IrohConnection, specs: readonly RouteSpec[], metadata?: Uint8Array): Promise<RouteRegistration>;
/**
 * A node-wide exposure registry — from `node.expose()`. Serve it with
 * `node.serveExpose(expose, alpns)`.
 *
 * Each registry answers its authorizations, HTTP requests and route
 * policies on one {@link Upcalls} table (a private one unless you pass it to
 * `node.expose({ upcalls })`): raise the HTTP timeout for long-polling
 * handlers with `new Upcalls({ policies: { expose_http: { timeoutMs } } })`.
 * @group Expose
 */
export declare class Expose implements Disposable {
    /** @internal */
    readonly native: NativeExpose;
    private readonly authorizers;
    private readonly httpServices;
    private routePolicy;
    private readonly table;
    private readonly owned;
    private readonly removers;
    /**
     * A registry bound to no node, for `new AsterServer({ expose: { alpn,
     * registry } })`: that server serves it on `alpn` and advertises its
     * targets as `http:<id>` (Rust `with_expose`). Answers on `upcalls` (a
     * private table by default), as `node.expose()`.
     */
    static create(options?: {
        upcalls?: Upcalls;
    }): Expose;
    /** @internal */
    constructor(
    /** @internal */
    native: NativeExpose, upcalls?: Upcalls);
    /** The table authorizations are answered on. */
    get upcalls(): Upcalls;
    /**
     * Expose the local TCP service at `addr` (`"127.0.0.1:8080"`) as
     * `serviceId`, admitting the peers `authorize` accepts (asked once per
     * connection and service).
     */
    exposeSocket(serviceId: string, addr: string, authorize: ExposeAuthorizer): void;
    /**
     * Expose a JavaScript HTTP handler as `serviceId` (kind `expose_http`):
     * `handler` is asked once per request (see the module docs).
     * `options.authorize` admits peers once per `(connection, service)`;
     * without it every peer that reaches the ALPN is admitted.
     */
    exposeHttp(serviceId: string, handler: HttpHandler, options?: ExposeHttpOptions): void;
    /**
     * Act as an edge: accept route registrations from peers into `router`,
     * granting what `policy` allows (kind `expose_route_policy`; no usable
     * answer applies its failure mode). Without a `policy`, every requested
     * route is granted. A second call replaces the policy.
     *
     * `options.claimsFrom`: an enrolled `AsterServer` on this edge; the policy
     * then sees each registering peer's verified claims from its Enrollment
     * (`request.claims`, Rust `aster::expose::enrollment_claims`).
     */
    serveRoutes(router: EdgeRouter, policy?: RoutePolicy, options?: {
        claimsFrom?: AsterServer;
    }): void;
    /** Stop exposing `serviceId`. */
    unexpose(serviceId: string): void;
    /** Remove the handlers (and close a private table). */
    close(): void;
    [Symbol.dispose](): void;
    private httpInstalled;
    private installHttp;
    private routesInstalled;
    private installRoutePolicy;
    private serveHttp;
    private grantRoutes;
}
//# sourceMappingURL=expose.d.ts.map