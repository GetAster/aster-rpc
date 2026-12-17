/**
 * Data-plane helpers and type names for the Rust `aster::{Blobs, Docs,
 * Gossip}` facades the NAPI clients wrap (`node.blobs()`, `node.docs()`,
 * `node.gossip()`).
 *
 * Doc and gossip event streams are `AsyncIterable`:
 *
 * ```ts
 * const events = await doc.subscribe();
 * for await (const ev of events) {
 *   if (ev.kind === 'insert_remote') console.log(ev.peer, ev.entry?.key);
 * }
 * ```
 */
import { loadNative } from './native.js';
/**
 * The correlation fingerprint (64 hex) of a `(namespace, access)` pair —
 * what an `AuthorityReport` carries, so a caller can derive it from its own
 * grant record and compare. Correlation, not evidence.
 */
export function authorityFingerprint(namespace, access) {
    return loadNative().authorityFingerprint(namespace, access);
}
/** The docs default-author id of a node secret key (equals the node id). */
export function defaultAuthorId(secretKey) {
    return loadNative().defaultAuthorId(secretKey);
}
//# sourceMappingURL=data-plane.js.map