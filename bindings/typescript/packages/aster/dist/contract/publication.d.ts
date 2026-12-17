/**
 * Contract publication — write contracts to registry doc + blob store.
 *
 * Spec reference: 260401_Aster-ContractIdentity.md S11.4
 *
 * On server startup, each service's contract is:
 * 1. Serialized to canonical bytes
 * 2. Stored as a blob collection (contract.bin + manifest.json)
 * 3. Referenced in the registry doc via an ArtifactRef
 */
import { type ContractManifest } from './manifest.js';
/** Reference to a contract artifact in the blob store. */
export interface ArtifactRef {
    contractId: string;
    collectionHash: string;
    collectionTicket: string;
}
/**
 * Build a collection of contract artifacts for blob storage.
 *
 * Returns a list of [name, data] pairs suitable for upload. Layout
 * matches spec `260401_Aster-ContractIdentity.md` §11.4:
 *
 * - `contract.bin` — canonical XLANG bytes of the ServiceContract
 * - `manifest.json` — human/machine-readable ContractManifest
 * - `types/{hex_hash}.bin` — one entry per TypeDef referenced by the
 *   contract, when a non-empty `typeDefs` map is passed
 *
 * Publishing TypeDef blobs lets cross-language dynamic clients decode
 * the canonical type graph directly rather than relying on the flat
 * manifest view. Optional so legacy callers that don't yet track
 * per-type canonical bytes keep working (the resulting collection is
 * spec-valid but missing the type blobs — Python parity requires them).
 *
 * @param manifest - The contract manifest
 * @param canonicalBytes - The canonical XLANG bytes of the ServiceContract
 * @param typeDefs - Optional map of hex BLAKE3 hash → canonical TypeDef bytes
 */
export declare function buildCollection(manifest: ContractManifest, canonicalBytes: Uint8Array, typeDefs?: ReadonlyMap<string, Uint8Array>): [name: string, data: Uint8Array][];
/**
 * Upload a pre-built collection of [name, data] entries to the blob store
 * as a native iroh HashSeq collection. GC protection is handled automatically.
 * Returns the collection hash.
 */
export declare function uploadCollection(blobsClient: {
    addCollection(entries: [string, Uint8Array][]): Promise<string>;
}, entries: [name: string, data: Uint8Array][]): Promise<string>;
/**
 * Fetch a collection from the blob store by hash using native HashSeq.
 * Returns [name, data] pairs.
 */
export declare function fetchFromCollection(blobsClient: {
    listCollection(hash: string): Promise<Array<{
        name: string;
        hash: string;
        size: number;
    }>>;
    read(hash: string): Promise<Uint8Array>;
}, collectionHash: string): Promise<[name: string, data: Uint8Array][]>;
/**
 * Fetch a contract manifest from the blob store by its collection hash.
 */
export declare function fetchContract(blobsClient: {
    listCollection(hash: string): Promise<Array<{
        name: string;
        hash: string;
        size: number;
    }>>;
    read(hash: string): Promise<Uint8Array>;
}, collectionHash: string): Promise<ContractManifest>;
/**
 * Fetch the raw canonical TypeDef bytes keyed by hex hash from a
 * contract collection. Returns an empty map when the collection
 * contains no `types/*.bin` entries (legacy TS publisher pre-§11.4
 * parity). Callers decode the bytes via
 * `decodeTypeDefBytes` from `contract/identity.ts`.
 */
export declare function fetchContractTypeDefBytes(blobsClient: {
    listCollection(hash: string): Promise<Array<{
        name: string;
        hash: string;
        size: number;
    }>>;
    read(hash: string): Promise<Uint8Array>;
}, collectionHash: string): Promise<Map<string, Uint8Array>>;
/**
 * Publish a contract collection to the blob store.
 *
 * This is the high-level function called by AsterServer on startup.
 * It takes a BlobsClient (from NAPI), uploads the collection, and
 * returns an ArtifactRef.
 */
export declare function publishContract(blobsClient: {
    addCollection(entries: [string, Uint8Array][]): Promise<string>;
    createCollectionTicket(hash: string): string;
}, manifest: ContractManifest, canonicalBytes?: Uint8Array): Promise<ArtifactRef>;
//# sourceMappingURL=publication.d.ts.map