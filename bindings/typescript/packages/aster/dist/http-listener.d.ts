import type { DispatchServer } from '@aster-rpc/transport';
import { type UpcallContext } from './upcalls.js';
/** Credentials and routing information for one HTTP/WebTransport RPC. */
export interface RpcAuthRequest {
    peerId: string;
    service: string;
    method: string;
    sessionId: number;
    metadata: Record<string, string>;
}
/** A nonempty principal and attributes local to this call. */
export interface RpcAuthIdentity {
    principal: string;
    attributes?: Record<string, string>;
}
/** Return null for UNAUTHENTICATED. Errors/timeouts fail closed with UNAVAILABLE. */
export type RpcAuthenticator = (request: RpcAuthRequest, context: UpcallContext) => RpcAuthIdentity | null | Promise<RpcAuthIdentity | null>;
export interface HttpListenerOptions {
    /** IP socket address; defaults to 127.0.0.1:0. */
    bindAddr?: string;
    certificatePem: Uint8Array;
    privateKeyPem: Uint8Array;
    /** Bind QUIC on the selected TCP port too. */
    webTransport?: boolean;
    /** Zero/absent selects 256 pending authentications / 64 KiB payloads. */
    maxPendingAuth?: number;
    maxAuthPayloadBytes?: number;
    /** Checked before and after native bind; cancellation joins cleanup. */
    signal?: AbortSignal;
}
/** Startup failed after binding and cleanup also failed. The listener remains owned for retry. */
export declare class HttpListenerStartError extends Error {
    readonly listener: HttpListener;
    readonly cleanupError: unknown;
    constructor(listener: HttpListener, cause: unknown, cleanupError: unknown);
}
/** Owns a listener and, for authenticated mode, its private callback table. */
export declare class HttpListener implements AsyncDisposable {
    private readonly native;
    private readonly upcalls;
    private readonly uninstall;
    private onClosed?;
    private closing;
    private constructor();
    /** @internal */
    static start(server: DispatchServer, options: HttpListenerOptions, authenticate: RpcAuthenticator, onClosed?: (listener: HttpListener) => void): Promise<HttpListener>;
    /** @internal Explicit anonymous mode; no authentication callback table is allocated. */
    static startPublic(server: DispatchServer, options: HttpListenerOptions, onClosed?: (listener: HttpListener) => void): Promise<HttpListener>;
    get tcpAddr(): string;
    get quicAddr(): string | null;
    /** Application grace in ms. QUIC protocol/socket drain can extend beyond it. */
    stop(graceMs?: number): Promise<void>;
    close(): Promise<void>;
    [Symbol.asyncDispose](): Promise<void>;
}
//# sourceMappingURL=http-listener.d.ts.map