import type { RawWtSessionHandle, RawWtStreamHandle } from '@aster-rpc/transport';
import type { RpcAuthenticator } from './http-listener.js';
export interface WebTransportOptions {
    certificatePem: Uint8Array;
    privateKeyPem: Uint8Array;
    bindAddr?: string;
    path?: string;
    maxSessions?: number;
    maxStreams?: number;
    maxDatagrams?: number;
    maxDatagramBytes?: number;
    maxReadBytes?: number;
    signal?: AbortSignal;
}
export interface WebTransportOperation {
    signal?: AbortSignal;
}
/** Values use JavaScript numbers; use statsJson() to preserve exact large counters. */
export interface WebTransportSessionInfo {
    connection_id: number;
    session_id: number;
    peer_address: string;
    closed: boolean;
    principal: string | null;
    attributes: Record<string, string>;
}
export interface WebTransportStreamInfo {
    stream_id: number;
    has_send: boolean;
    has_receive: boolean;
}
export interface WebTransportCloseInfo {
    kind: string;
    code: number | null;
    reason: string;
}
export interface WebTransportStats {
    rtt_micros: number;
    cwnd: number;
    mtu: number;
    sent_packets: number;
    lost_packets: number;
    lost_bytes: number;
    congestion_events: number;
    udp_tx_bytes: number;
    udp_tx_packets: number;
    udp_rx_bytes: number;
    udp_rx_packets: number;
    ping_tx: number;
    ack_rx: number;
}
/** Raw media endpoint, separate from framed RPC. Admission authenticates CONNECT before upgrade. */
export declare class WebTransportListener implements AsyncDisposable {
    private readonly native;
    private readonly upcalls?;
    private readonly uninstall?;
    private closing;
    private constructor();
    static start(options: WebTransportOptions, authenticate: RpcAuthenticator): Promise<WebTransportListener>;
    static startPublic(options: WebTransportOptions): Promise<WebTransportListener>;
    get tcpAddr(): string;
    get quicAddr(): string;
    accept(options?: WebTransportOperation): Promise<WebTransportSession>;
    stop(graceMs?: number): Promise<void>;
    close(): Promise<void>;
    [Symbol.asyncDispose](): Promise<void>;
}
/** Owns a session. close() closes the entire underlying QUIC connection. */
export declare class WebTransportSession implements Disposable {
    private readonly native;
    /** @internal */ constructor(native: RawWtSessionHandle);
    info(): WebTransportSessionInfo;
    stats(): WebTransportStats;
    /** Exact integer JSON, available without IEEE-754 conversion. */
    statsJson(): string;
    get maxDatagramSize(): number | null;
    sendDatagram(data: Uint8Array): void;
    receiveDatagram(options?: WebTransportOperation): Promise<Uint8Array>;
    acceptBi(options?: WebTransportOperation): Promise<WebTransportStream>;
    acceptUni(options?: WebTransportOperation): Promise<WebTransportStream>;
    openBi(options?: WebTransportOperation): Promise<WebTransportStream>;
    openUni(options?: WebTransportOperation): Promise<WebTransportStream>;
    close(code?: number, reason?: Uint8Array<ArrayBuffer>): void;
    closed(options?: WebTransportOperation): Promise<WebTransportCloseInfo>;
    [Symbol.dispose](): void;
}
/** Keep alive after FIN until transportAcked or explicit reset. Releasing it aborts unfinished directions. */
export declare class WebTransportStream implements AsyncDisposable {
    private readonly native;
    /** @internal */ constructor(native: RawWtStreamHandle);
    info(): WebTransportStreamInfo;
    /** Empty bytes are EOF. Reads preserve unread data when cancelled. */
    read(maximum?: number, options?: WebTransportOperation): Promise<Uint8Array>;
    /** Cancellation after writing starts resets the send direction; a prefix may have reached the peer. */
    write(data: Uint8Array, options?: WebTransportOperation): Promise<void>;
    finish(options?: WebTransportOperation): Promise<void>;
    reset(code?: number): Promise<void>;
    stop(code?: number): Promise<void>;
    setPriority(priority: number): Promise<void>;
    priority(): Promise<number | null>;
    /** Delivery to peer transport, not application receipt. False means reset/loss. */
    transportAcked(options?: WebTransportOperation): Promise<boolean>;
    close(): Promise<void>;
    [Symbol.asyncDispose](): Promise<void>;
}
//# sourceMappingURL=webtransport.d.ts.map