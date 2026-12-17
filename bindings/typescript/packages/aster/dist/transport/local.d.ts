/**
 * LocalTransport — in-process transport for testing.
 *
 * Executes RPC calls directly against a ServiceRegistry without
 * network I/O or serialization. Useful for unit testing service logic.
 */
import type { ServiceRegistry } from '../service.js';
import type { AsterTransport, CallOptions, BidiChannel } from './base.js';
/**
 * In-memory receive stream for testing.
 * Wraps a pre-filled buffer and exposes a read() interface.
 */
export declare class MemRecvStream {
    private data;
    private pos;
    constructor(data: Uint8Array);
    /**
     * Read up to n bytes. Returns null at EOF.
     */
    read(n: number): Uint8Array | null;
    readExact(n: number): Promise<Uint8Array>;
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
export declare class LocalTransport implements AsterTransport {
    private registry;
    constructor(registry: ServiceRegistry);
    unary(service: string, method: string, request: unknown, _opts?: CallOptions): Promise<unknown>;
    serverStream(service: string, method: string, request: unknown, _opts?: CallOptions): AsyncIterable<unknown>;
    clientStream(service: string, method: string, requests: AsyncIterable<unknown>, _opts?: CallOptions): Promise<unknown>;
    bidiStream(service: string, method: string, _opts?: CallOptions): BidiChannel;
    close(): Promise<void>;
    /** The remote endpoint ID (always 'local' for in-process transport). */
    get remoteId(): string;
    private resolve;
    private assertPattern;
}
//# sourceMappingURL=local.d.ts.map