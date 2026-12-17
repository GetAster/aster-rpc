import { HttpListener, type HttpListenerOptions, type RpcAuthenticator } from './http-listener.js';
import { type PeerEventsResult } from './peer-events.js';
import type { DrainReport, IrohConnection } from '@aster-rpc/transport';
import { type AsterConfig } from './config.js';
import type { Codec } from './codec.js';
import { ServiceRegistry } from './service.js';
import { type Interceptor, type NodeProperties } from './interceptors/base.js';
import { type AsterLogger } from './logging.js';
import { type DispatchDelivery, type DispatchServerTuning, type NativeDispatchServer } from './dispatch-server.js';
/** Options for {@link RpcServer}. */
export interface ServerOptions extends DispatchServerTuning {
    /** The services to serve (registered instances). */
    registry: ServiceRegistry;
    /** Payload codec (default: Fory XLANG). */
    codec?: Codec;
    /** Server interceptors, run in order around every handler. */
    interceptors?: Interceptor[];
    logger?: AsterLogger;
    /** Event delivery (default `tsfn-batched`; TSFN variants use a bounded coalesced drain). */
    delivery?: DispatchDelivery;
    /**
     * Connections on non-RPC ALPNs no Rust handler claimed (an application
     * ALPN in `config.alpns`). Without a handler they are closed.
     */
    onNonRpc?: (alpn: string, connection: IrohConnection) => void;
    /** Called once per closed `aster/1` connection. */
    onConnectionClosed?: (connectionId: number, peer: string) => void;
    /**
     * Attribute bridge (design §2.6), for `start(node)` only: Gate 3 also
     * reads each caller's attributes from this gate's admission store, so
     * `requires` admits peers admitted there with attributes. Costs one task
     * per call in Rust.
     */
    gateAttributes?: {
        native: unknown;
    };
    /**
     * `ctx.attributes` for calls Rust delivered without attributes (no
     * `requires` anywhere): looked up on first access.
     */
    peerAttributes?: (peer: string) => Record<string, string> | undefined;
}
/**
 * Aster RPC server: the registry's services served by `aster::rpc::Server`
 * on a node (started with `aster/1` among its ALPNs).
 *
 * @example
 * ```ts
 * const server = new RpcServer({ registry, codec });
 * await server.start(node);   // or `await server.serve(node)` (resolves on close)
 * ```
 */
export declare class RpcServer {
    private readonly registry;
    private readonly codec;
    private readonly interceptors;
    private readonly logger;
    private readonly opts;
    private table;
    private readonly calls;
    private loop;
    private native;
    private readonly httpListeners;
    /** `nodeProperties()` of the generation last read (handlers share it). */
    private nodeProps;
    private readonly loadNodeProperties;
    private closedP;
    private resolveClosed;
    private closing;
    constructor(opts: ServerOptions);
    /** The service registry used by this server. */
    get serviceRegistry(): ServiceRegistry;
    /** The native dispatch server (after `start`). */
    get dispatchServer(): NativeDispatchServer | null;
    /**
     * This node's `aster.ops.NodeConfig` properties now (what handlers read
     * as `ctx.nodeProperties`), re-read only when the generation changes.
     * They describe the node and never authorise anything.
     */
    nodeProperties(): NodeProperties;
    /** Calls Rust still tracks (in flight, unanswered). */
    get liveCalls(): number;
    /**
     * Attribute bridge (design §2.6): the attributes Gate 3 checks `requires`
     * against for `peer`. `null` clears them. For a peer with a live
     * enrollment session the credential sets the maximum roles: `aster.role`
     * here throws (narrow it with `AsterServer.restrictPeerRoles`).
     */
    setPeerAttributes(peer: string, attributes: Record<string, string> | Map<string, string> | null): void;
    /** Start serving on `node` (the native `Node`, or the `Node` wrapper). */
    start(node: unknown): Promise<void>;
    /**
     * Start the Rust `AsterServer` from `config` (its own node) and serve on
     * it. This is the path `AsterServer` uses: the configuration's
     * `[enrollment]` section installs Enrollment there, so Gate 0 admits
     * enrolled peers only and `requires` reads each peer's credential roles.
     * `close()` shuts the node down; reach it with `dispatchServer.node()`.
     */
    startWithConfig(config: AsterConfig): Promise<void>;
    private startLoop;
    /** Start serving on `node` and resolve once `close()` is called. */
    serve(node: unknown): Promise<void>;
    /** Resolves once the server is closed. */
    waitUntilStopped(): Promise<void>;
    /** Start an authenticated PEM HTTPS/optional WebTransport listener. */
    startHttp(options: HttpListenerOptions, authenticate: RpcAuthenticator): Promise<HttpListener>;
    /** Explicit anonymous HTTPS/WebTransport. Attribute gates remain enforced; sessions are disabled. */
    startPublicHttp(options: HttpListenerOptions): Promise<HttpListener>;
    /**
     * Drain (Rust `aster::rpc::drain`): refuse new connections and calls
     * (`UNAVAILABLE`, {@link RpcError.isDraining}), close connections as they
     * go idle, let in-flight calls and calls on live sessions run until
     * `graceMs`, then close what remains, cancelling it. The server keeps
     * refusing until {@link close}, which should follow. A second call while
     * a drain runs resolves with the same report.
     */
    drain(graceMs: number): Promise<DrainReport>;
    /** Whether {@link drain} has started. */
    get isDraining(): boolean;
    /** The peers connected now and a stream of changes after them (see `peer-events.ts`). */
    peerEvents(): Promise<PeerEventsResult>;
    /** Stop serving. The node stays up. */
    close(): Promise<void>;
    private entryOf;
    private instanceFor;
    private closeSession;
    private onEvent;
    private onCall;
    /** Answer a failed call with its status (design §2.7). */
    private fail;
    private decode;
    private run;
    private respond;
    /** The request stream: the event's first request, then `recv` until the end. */
    private requests;
    /** Drive a handler's async iterable of responses, then the trailer. */
    private stream;
}
//# sourceMappingURL=dispatch.d.ts.map