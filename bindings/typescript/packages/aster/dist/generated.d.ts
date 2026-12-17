/**
 * Types and registration glue for files emitted by `aster-gen`.
 *
 * `aster-gen` scans a TypeScript project at build time and emits a
 * single `aster-rpc.generated.ts` file exporting `SERVICES` and `WIRE_TYPES`
 * literals that describe every `@Service` and `@WireType` class found.
 * The runtime decorators are pure markers — all the metadata lives in
 * the generated file.
 *
 * The generated file is auto-imported by `AsterServer.start()`:
 *
 * ```ts
 * // Run `npx aster-gen` first — emits aster-rpc.generated.ts
 * const server = new AsterServer({
 *   services: [new MissionControlService()],
 * });
 * await server.start();  // auto-imports aster-rpc.generated.js
 * ```
 *
 * Under the hood, `start()` calls {@link registerGenerated} which
 * stamps the generated metadata onto each class constructor under the
 * existing `SERVICE_INFO_KEY` / `WIRE_TYPE_KEY` symbols, so the runtime
 * path (`ServiceRegistry.register`, the JSON shape validator, Fory type
 * registration) keeps working unchanged.
 */
import type { SerializationMode } from './types.js';
import { RpcPattern } from './types.js';
import type { Metadata } from './metadata.js';
import { type CapabilityRequirement } from './service.js';
import type { ManifestField } from './contract/manifest.js';
import type { CanonicalPrimitive } from './wire-types.js';
/**
 * Canonical wire type tokens recognized by the scanner.
 *
 * Mirrors the wire-type set in `_internal/docs/aster-rpc/specs/260401_Aster-ContractIdentity.md`
 * §11.3.2.3. Container types (`list<T>`, `map<K,V>`, `set<T>`,
 * `nullable<T>`) are represented via the {@link WireFieldShape.container}
 * discriminator rather than embedded in a string, so readers don't have
 * to parse.
 */
export type WirePrimitive = CanonicalPrimitive;
/**
 * A single field on a `@WireType` class, as the scanner sees it.
 *
 * `kind` discriminates between primitives, references to other
 * `@WireType` classes (by tag), and container types. Nullable wraps
 * any of these.
 */
export type WireFieldShape = {
    name: string;
    kind: 'primitive';
    wire: WirePrimitive;
    nullable: boolean;
} | {
    name: string;
    kind: 'ref';
    refTag: string;
    nullable: boolean;
} | {
    name: string;
    kind: 'list';
    element: WireFieldShape;
    nullable: boolean;
} | {
    name: string;
    kind: 'set';
    element: WireFieldShape;
    nullable: boolean;
} | {
    name: string;
    kind: 'map';
    key: WireFieldShape;
    value: WireFieldShape;
    nullable: boolean;
} | {
    name: string;
    kind: 'enum';
    refTag: string;
    nullable: boolean;
};
/**
 * A `@WireType` class as described in the generated file.
 *
 * The scanner emits one entry per class, in dependency order (leaves
 * first) so Fory type registration respects forward references.
 * `foryTypeInfo` is the pre-built object passed to
 * `fory.registerSerializer(...)` — users never write it themselves.
 */
export interface WireTypeShape {
    /** Constructor of the `@WireType`-decorated class. */
    ctor: new (...args: any[]) => any;
    /** The string tag from `@WireType(tag)`. */
    tag: string;
    /** Ordered field list from the class body (declaration order). */
    fields: readonly WireFieldShape[];
    /** Fast-lookup field name set, for the JSON shape validator. */
    fieldNameSet: ReadonlySet<string>;
    /** field name -> nested `@WireType` class, for recursive JSON validation. */
    nestedTypes: ReadonlyMap<string, new (...args: any[]) => any>;
    /** field name -> list-element `@WireType` class, for recursive JSON validation. */
    elementTypes: ReadonlyMap<string, new (...args: any[]) => any>;
    /**
     * Pre-built Fory typeInfo object, ready to pass to
     * `fory.registerSerializer(...)`. Opaque to the runtime — only
     * ForyCodec understands its shape.
     */
    foryTypeInfo: unknown;
    /**
     * Hex-encoded BLAKE3 hash (64 chars) of this type's canonical XLANG
     * bytes. Populated by `aster-gen`; used by the publisher to key the
     * `types/{hash}.bin` collection entries and by dynamic clients to
     * cross-reference TypeDefs in the fetched contract collection.
     */
    typeHashHex?: string;
    /**
     * Canonical XLANG bytes of this type's TypeDef. Populated by
     * `aster-gen` so the publisher can emit `types/{hash}.bin` without
     * re-running the scanner. Kept optional so legacy generated files
     * without this field still load — publication falls back to
     * manifest-only collection in that case.
     */
    typeDefBytes?: Uint8Array;
}
/**
 * A method on a `@Service` class, as the scanner saw it.
 *
 * All of `requestType`, `responseType`, and `acceptsCtx` come from the
 * AST — not from runtime introspection. `acceptsCtx` is true iff the
 * method declares a second parameter whose type is `CallContext`.
 */
export interface GeneratedMethodDef {
    name: string;
    pattern: RpcPattern;
    requestType: (new (...args: any[]) => any) | undefined;
    responseType: (new (...args: any[]) => any) | undefined;
    acceptsCtx: boolean;
    idempotent: boolean;
    timeout: number | undefined;
    serialization: SerializationMode | undefined;
    requires: CapabilityRequirement | undefined;
    metadata: Metadata | undefined;
    /**
     * Pre-derived manifest fields for the request type. Replaces the
     * runtime `new Ctor()` + `Object.keys` introspection path in
     * `_buildManifest` — handles empty arrays, nullable nested types,
     * and non-default-constructible classes without instantiating.
     */
    requestFields: readonly ManifestField[];
    /** Same as `requestFields`, for the response type. */
    responseFields: readonly ManifestField[];
    /**
     * 32-byte BLAKE3 hash of the canonical request TypeDef, computed by
     * aster-gen by round-tripping each `@WireType` class through the
     * Rust core via NAPI. `undefined` only when the method has no
     * declared request type or the scanner could not resolve it.
     *
     * Spec: `_internal/docs/aster-rpc/specs/260401_Aster-ContractIdentity.md` §11.3. This is what
     * makes the TS binding's `contract_id` equivalent to Python/Java —
     * without it, the runtime falls back to a zero hash and the
     * resulting contract_id is stable-per-service but not cross-language
     * equivalent.
     */
    requestTypeHash?: Uint8Array;
    /** Counterpart to {@link requestTypeHash}. */
    responseTypeHash?: Uint8Array;
}
/**
 * A `@Service` class as described in the generated file.
 *
 * `methods` is an ordered list (not yet a Map) so the generated
 * literal stays readable. {@link registerGenerated} converts it to
 * the Map shape the runtime dispatch path expects.
 */
export interface GeneratedServiceDef {
    ctor: new (...args: any[]) => any;
    name: string;
    version: number;
    scoped: 'shared' | 'session';
    serializationModes: readonly SerializationMode[];
    requires: CapabilityRequirement | undefined;
    metadata: Metadata | undefined;
    methods: readonly GeneratedMethodDef[];
}
/** Look up pre-derived manifest fields for a method. Returns `undefined` if the project was not generated. */
export declare function getGeneratedMethodFields(service: string, version: number, method: string): {
    requestFields: readonly ManifestField[];
    responseFields: readonly ManifestField[];
} | undefined;
/** Look up the pre-built shape for a `@WireType` class. */
export declare function getWireShape(cls: new (...args: any[]) => any): WireTypeShape | undefined;
/**
 * Minimal codec surface `registerGenerated` uses to register Fory
 * type infos. Matches `ForyCodec.registerType` without importing the
 * class directly (avoids a circular module dep).
 */
export interface GeneratedCodec {
    registerType(typeInfo: unknown): void;
}
/** Options for {@link registerGenerated}. */
export interface RegisterGeneratedOptions {
    /** SERVICES export from `aster-rpc.generated.ts`. */
    SERVICES: readonly GeneratedServiceDef[];
    /** WIRE_TYPES export from `aster-rpc.generated.ts`. */
    WIRE_TYPES: readonly WireTypeShape[];
    /**
     * Optional Fory codec. When provided, every wire type is
     * registered with Fory in dependency order (leaves first). For
     * JSON-only services this can be omitted.
     */
    codec?: GeneratedCodec;
    /**
     * Optional BUILD_ALL_TYPES function from `aster-rpc.generated.ts`.
     * When provided, called with (fory, Type, codec) to register all
     * @WireType classes with Fory using Type.struct() — replacing the
     * legacy foryTypeInfo path.
     */
    buildAllTypes?: (fory: any, Type: any, codec: GeneratedCodec) => Map<string, any>;
    /**
     * The Fory instance from @apache-fory/core. Required when
     * buildAllTypes is provided.
     */
    fory?: any;
    /**
     * The Type namespace from @apache-fory/core. Required when
     * buildAllTypes is provided.
     */
    Type?: any;
}
/**
 * Wire the generated file into the runtime.
 *
 * Normally you don't call this directly — `AsterServer.start()`
 * auto-imports `aster-rpc.generated.js` and calls this for you.
 *
 * If called directly, call once before constructing `AsterServer`. It:
 *
 * 1. Stamps `WIRE_TYPE_KEY` onto every wire type class constructor
 *    and records its pre-built shape in the shape registry so the
 *    JSON validator doesn't `new cls()` at decode time.
 * 2. If a codec is provided, registers every wire type with Fory in
 *    dependency order.
 * 3. For every service, builds a `ServiceInfo` (the same shape the
 *    old `@Service` decorator used to produce), attaches handler
 *    references from the class prototype, and stamps it onto the
 *    class constructor under `SERVICE_INFO_KEY`. The existing
 *    `ServiceRegistry.register(instance)` path then finds it
 *    unchanged.
 *
 * Calling this more than once is safe — later calls overwrite any
 * previous registration for the same class.
 */
export declare function registerGenerated(opts: RegisterGeneratedOptions): void;
//# sourceMappingURL=generated.d.ts.map