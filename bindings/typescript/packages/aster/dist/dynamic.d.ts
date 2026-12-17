/**
 * DynamicTypeFactory — synthesize wire-compatible types from contract manifests.
 *
 * Enables calling remote services without local type definitions.
 * Given a ContractManifest, this factory creates JavaScript classes
 * with the correct field names and Fory wire tags.
 *
 * Used by the shell, MCP server, and dynamic clients.
 */
import type { ManifestMethod, ManifestField } from './contract/manifest.js';
import type { CanonicalTypeDef } from './contract/identity.js';
/** A dynamically synthesized type class. */
export interface DynamicType {
    new (init?: Record<string, unknown>): Record<string, unknown>;
    wireTag: string;
}
/**
 * Create a dynamic type class from a wire tag and field descriptors.
 *
 * The returned class:
 * - Has the correct wire tag (set via WIRE_TYPE_KEY symbol)
 * - Accepts a partial init object in the constructor
 * - Has default values for all fields based on their type
 */
export declare function createDynamicType(wireTag: string, fields: ManifestField[]): DynamicType;
/**
 * Factory that synthesizes types for all methods in a manifest.
 *
 * Returns a map of wire tag -> DynamicType for both request and response types.
 */
export declare class DynamicTypeFactory {
    private types;
    /** Wire tags that have been registered with a Fory instance via registerWithFory. */
    private foryRegistered;
    /**
     * Synthesize types for a method's request and response.
     * Returns [RequestType, ResponseType] or undefined if wire tags are missing.
     */
    synthesizeForMethod(method: ManifestMethod): [DynamicType, DynamicType] | undefined;
    /**
     * Synthesize classes for each method's request/response types, build a
     * Fory `Type.struct` per wire tag, and register with the provided codec
     * so that `codec.encode(instance)` produces Fory bytes rather than JSON.
     *
     * Mirrors Python's `DynamicTypeFactory.register_from_manifest` followed
     * by `ForyCodec(types=factory.get_all_types())`, but for TS's register-
     * by-name Fory API.
     *
     * Idempotent per (factory, wire-tag) — calling twice with the same tag
     * is a no-op after the first call.
     */
    registerWithFory(methods: ManifestMethod[], _fory: unknown, Type: {
        struct: (opts: unknown, fields: unknown, meta?: unknown) => any;
    }, codec: {
        registerType(typeInfo: unknown): void;
    }): void;
    private registerOne;
    /** Get a previously synthesized type by wire tag. */
    get(wireTag: string): DynamicType | undefined;
    /** Get a type by wire tag (alias for get()). */
    getType(wireTag: string): DynamicType | undefined;
    /** Return all synthesized types. */
    getAllTypes(): DynamicType[];
    /** Number of registered types. */
    get typeCount(): number;
    /**
     * Register types from a manifest's method descriptors.
     * Synthesizes request and response types for all methods.
     */
    registerFromManifest(manifest: {
        methods: ManifestMethod[];
    }): void;
    /**
     * Build a request object for a method using default values.
     * Returns an instance of the synthesized request type.
     */
    buildRequest(method: ManifestMethod, overrides?: Record<string, unknown>): unknown;
    /** All synthesized types. */
    allTypes(): IterableIterator<[string, DynamicType]>;
    private getOrCreate;
    /**
     * Register Fory types by walking the canonical TypeDef graph. This is
     * the high-fidelity path used when the client has fetched the full
     * contract collection (`types/{hash}.bin` blobs) and decoded them via
     * `decodeTypeDefBytes`. Unlike `registerWithFory`, this walks
     * transitively — nested user types in `REF` fields are resolved via
     * the typeDef graph and registered recursively.
     *
     * @param rootWireTags wire tags to start the walk from (method
     *   request/response types).
     * @param typeDefs two lookup views of the same set of TypeDefs: by
     *   `{package}/{name}` tag, and by hex BLAKE3 hash. Callers build both
     *   once per contract and pass them in.
     * @returns the set of wire tags that were resolved via the typeDef
     *   graph. Callers can diff against `rootWireTags` to decide whether
     *   to fall back to the flat manifest path for unresolved roots.
     */
    registerFromTypeDefs(rootWireTags: readonly string[], typeDefs: {
        byTag: ReadonlyMap<string, CanonicalTypeDef>;
        byHash: ReadonlyMap<string, CanonicalTypeDef>;
    }, Type: ForyTypeNamespace, codec: {
        registerType(typeInfo: unknown): void;
    }): Set<string>;
    private getOrCreateFromTypeDef;
}
/** The `Type` namespace of `@apache-fory/core` (1.7). */
type ForyTypeNamespace = any;
export {};
//# sourceMappingURL=dynamic.d.ts.map