/**
 * Registry key-schema helpers.
 *
 * All functions return UTF-8 string keys for iroh-docs set/query calls.
 * They match core/src/registry.rs (and bindings/python/aster/registry/keys.py)
 * byte for byte.
 *
 * The keys are **prefix-free**: no key is a byte prefix of another. iroh-docs
 * lets a write at a key (a value or a deletion marker) supersede the same
 * author's older entries whose keys extend it, so with `.../versions/v1` a
 * prefix of `.../versions/v10`, publishing or retracting v1 would remove v10.
 * Every segment ends in `/` and variable segments escape `%` and `/` (`%25`,
 * `%2F`), so a segment never holds a raw `/` and no family's key is an
 * interior path of another.
 */
/** Escape a variable key segment: `%` -> `%25`, `/` -> `%2F`. */
export declare function keySegment(segment: string): string;
/** Invert {@link keySegment}; `null` for a segment no builder produces. */
export declare function decodeKeySegment(segment: string): string | null;
/** Key for a published contract artifact: `contracts/{contractId}/`. */
export declare function contractKey(contractId: string): string;
/** Key for an inline manifest shortcut: `manifests/{contractId}/`.
 *
 * The ArtifactRef at `contracts/{contractId}/` points at a blob collection;
 * reading `manifest.json` from it needs a round-trip. The server also writes
 * the manifest JSON inline at this key so dynamic consumers can skip the blob
 * download.
 */
export declare function manifestKey(contractId: string): string;
/** Key for a service version pointer: `services/{name}/versions/v{version}/`. */
export declare function versionKey(serviceName: string, version: number): string;
/** Prefix selecting every version pointer of one service, and nothing else. */
export declare function versionPrefix(serviceName: string): string;
/** `[name, version]` of a {@link versionKey}, or `null` for any other key.
 * Strict: one spelling per pointer (no `+`, no leading zeros, no `-0`). */
export declare function parseVersionKey(key: string): [string, number] | null;
/** Key for a service channel alias (e.g., "stable", "canary"). */
export declare function channelKey(serviceName: string, channel: string): string;
/** Key for a service tag. */
export declare function tagKey(serviceName: string, tag: string): string;
/** Key for an endpoint lease. */
export declare function leaseKey(serviceName: string, contractId: string, endpointId: string): string;
/** Prefix for listing all endpoint leases for a service+contract. */
export declare function leasePrefix(serviceName: string, contractId: string): string;
/** Key for ACL entries. */
export declare function aclKey(subkey: string): string;
/** Key for internal config. */
export declare function configKey(subkey: string): string;
/** The registry key families a client syncs (a `nothing_except` download
 * policy keeps these). Every family a builder above writes must be covered, or
 * the entry syncs without its value; `endpoints/` and `compatibility/` are
 * spec-reserved families with no builder yet. */
export declare const REGISTRY_PREFIXES: string[];
//# sourceMappingURL=keys.d.ts.map