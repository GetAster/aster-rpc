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
function toEvent(wire) {
    switch (wire.kind) {
        case 'connected':
            return { kind: 'connected', peer: wire.peer, alpn: wire.alpn, identity: wire.identity };
        case 'disconnected':
            return { kind: 'disconnected', peer: wire.peer, reason: wire.reason };
        case 'lagged':
            return { kind: 'lagged', missed: wire.missed };
    }
}
/**
 * Async iterable of {@link PeerEvent} from the moment `peerEvents()` returned
 * it. Ends when closed or the server ends. Cancelling a pending `next()`
 * consumes nothing.
 */
export class PeerEvents {
    native;
    constructor(native) {
        this.native = native;
    }
    /** The next event, or `null` when closed or the server ended. */
    async recv() {
        const wire = await this.native.next();
        return wire ? toEvent(wire) : null;
    }
    async next() {
        const event = await this.recv();
        return event ? { value: event, done: false } : { value: undefined, done: true };
    }
    async return() {
        this.close();
        return { value: undefined, done: true };
    }
    [Symbol.asyncIterator]() {
        return this;
    }
    /** Stop the stream; a pending and every later `next()` ends it. */
    close() {
        this.native.close();
    }
}
/** @internal */
export function openPeerEvents(native) {
    return { snapshot: native.takeSnapshot(), events: new PeerEvents(native) };
}
//# sourceMappingURL=peer-events.js.map