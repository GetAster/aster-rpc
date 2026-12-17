/**
 * Payload codec -- Fory XLANG serialization of call payloads.
 *
 * Spec reference: Aster-SPEC §5.1 (serialization). Compression (§5.6) is a
 * framing concern handled by Rust core (`framing.ts` -> `encodePayloadFrame`
 * / `payloadOf`), and the RPC envelope is AEv1 (`protocol.ts`), so a codec
 * here only turns payload objects into Fory bytes and back.
 *
 * JSON serialization (mode 3) is retired across all bindings (Aster-SPEC
 * §5.1); there is no JSON codec.
 */
import { WIRE_TYPE_KEY } from './decorators.js';
/** Default compression threshold in bytes (4 KiB). Payloads strictly larger are zstd-compressed by core. */
export declare const DEFAULT_COMPRESSION_THRESHOLD = 4096;
/** Re-export WIRE_TYPE_KEY as wireType for API compatibility. */
export { WIRE_TYPE_KEY as wireType };
/** Get the wire type tag from a @WireType-decorated class. */
export declare function getWireType(cls: unknown): string | undefined;
/** Payload codec interface: objects to wire bytes and back. */
export interface Codec {
    encode(obj: unknown, hintType?: unknown): Uint8Array;
    decode(payload: Uint8Array, hintType?: unknown): unknown;
}
/**
 * Walk the type graph starting from root types, discovering nested @WireType
 * classes by inspecting default values of instances.
 *
 * Returns all discovered types in dependency order (leaves first), suitable
 * for registration with Fory. This is the TS equivalent of Python's
 * `_walk_type_graph()`.
 *
 * **Deprecation path.** Prefer the generated file from `bunx aster-gen`:
 * it walks the type graph at build time via the TS compiler API and emits
 * a topologically-ordered `WIRE_TYPES` list with full type information,
 * correctly handling empty arrays, optional fields, and non-default-
 * constructible classes. This runtime path warns once per root type when
 * invoked and will be removed after the Fory JS binding exposes a
 * declarative typeInfo schema. Tracked in
 * `_internal/docs/aster-rpc/_archive/ffi_spec/260414_ts-buildtime-audit.md`.
 *
 * Limitations (compared to Python's dataclass introspection):
 * - Only discovers nested types whose default values are instances of @WireType classes
 * - Types in arrays, optionals, or maps that default to empty/null must be registered explicitly
 *
 * @param rootTypes - Classes decorated with @WireType
 * @returns All types in dependency order (leaves first)
 */
export declare function walkTypeGraph(rootTypes: (new (...args: any[]) => any)[]): (new (...args: any[]) => any)[];
/**
 * ForyCodec -- cross-language payload serialization via `@apache-fory/core`.
 *
 * Build it over a runtime from {@link getXlangForyAndType} /
 * {@link createXlangCodec} so the Fory options match every other binding
 * (xlang, compatible, ref tracking off -- see `xlang.ts`).
 *
 * @example
 * ```ts
 * const codec = createXlangCodec();
 * codec.registerType(myStructTypeInfo);
 * const bytes = codec.encode(new MyStruct({ ... }));
 * ```
 */
export declare class ForyCodec implements Codec {
    readonly fory: any;
    private serializers;
    constructor(foryInstance: any);
    /**
     * Register a struct type for serialization.
     *
     * If the typeInfo has been linked to a class via `initMeta(cls)`, the
     * class is registered, so Fory's generated deserializer constructs
     * instances of it; otherwise the typeInfo itself is registered.
     */
    registerType(typeInfo: any): void;
    /**
     * Walk the type graph from root types and register all discovered
     * @WireType classes with Fory. Types are registered in dependency
     * order (leaves first).
     *
     * @param rootTypes - Classes decorated with @WireType
     * @param buildTypeInfo - Function that converts a class to a Fory typeInfo object.
     *   Receives (cls, wireTag) and should return the object to pass to registerType().
     */
    registerTypeGraph(rootTypes: (new (...args: any[]) => any)[], buildTypeInfo: (cls: new (...args: any[]) => any, wireTag: string) => any): void;
    encode(obj: unknown, hintType?: unknown): Uint8Array;
    decode(payload: Uint8Array, hintType?: unknown): unknown;
    /** Registered wire tags (`namespace/TypeName`). */
    registeredTypes(): string[];
}
//# sourceMappingURL=codec.d.ts.map