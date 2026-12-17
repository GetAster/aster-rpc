/**
 * Which peers are connected to an `AsterServer`, and when that changes
 * (`AsterServer.peerEvents()`; semantics in Rust `aster::rpc::peers`).
 *
 * Events are per peer, not per connection: `connected` on a peer's first
 * admitted `aster/1` connection (past the node's gates, so a peer enrollment
 * or a drain refuses never appears), `disconnected` when its last one ends.
 * A consumer that falls behind the bounded queue (1024 events) gets one
 * `lagged`; its recovery is to call `peerEvents()` again and rebuild from the
 * new snapshot. Connections are never held up by a slow consumer.
 */
import type { PeerEventReceiver as NativePeerEventReceiver, PeerIdentity, PeerSnapshot } from '@aster-rpc/transport';
export type { PeerIdentity, PeerSnapshot };
/** Why a peer's last connection ended. */
export type DisconnectReason = 'closed' | 'timed_out' | 'revoked' | 'drained' | 'error';
/** A peer's first admitted connection opened. */
export interface PeerConnected {
    kind: 'connected';
    peer: string;
    alpn: string;
    identity: PeerIdentity;
}
/** A peer's last connection ended; `reason` is that connection's. */
export interface PeerDisconnected {
    kind: 'disconnected';
    peer: string;
    reason: DisconnectReason;
}
/**
 * The stream fell behind its bounded queue and `missed` events were dropped.
 * The consumer's state is stale: call `peerEvents()` again.
 */
export interface PeerLagged {
    kind: 'lagged';
    missed: number;
}
export type PeerEvent = PeerConnected | PeerDisconnected | PeerLagged;
/**
 * Async iterable of {@link PeerEvent} from the moment `peerEvents()` returned
 * it. Ends when closed or the server ends. Cancelling a pending `next()`
 * consumes nothing.
 */
export declare class PeerEvents implements AsyncIterableIterator<PeerEvent> {
    private readonly native;
    constructor(native: NativePeerEventReceiver);
    /** The next event, or `null` when closed or the server ended. */
    recv(): Promise<PeerEvent | null>;
    next(): Promise<IteratorResult<PeerEvent, undefined>>;
    return(): Promise<IteratorResult<PeerEvent, undefined>>;
    [Symbol.asyncIterator](): this;
    /** Stop the stream; a pending and every later `next()` ends it. */
    close(): void;
}
/** The peers connected now and the stream of changes after them. */
export interface PeerEventsResult {
    snapshot: PeerSnapshot[];
    events: PeerEvents;
}
/** @internal */
export declare function openPeerEvents(native: NativePeerEventReceiver): PeerEventsResult;
//# sourceMappingURL=peer-events.d.ts.map