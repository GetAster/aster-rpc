/**
 * Canonical wire primitives (Aster-ContractIdentity §11.3.2.3) and their
 * Fory 1.7 type descriptors.
 *
 * The canonical name is what goes into `FieldDef.type_primitive` (and so
 * into `contract_id`); it names the *wire encoding*, not the TypeScript
 * type. Names match the Rust (`aster::rpc::contract` `prim_wire!`) and
 * Python producers byte for byte: `i32` is a zig-zag varint, so it is
 * `"varint32"`, not `"int32"` (which is fixed 4-byte).
 *
 * Fory 1.7's `Type.int32()` / `int64()` / `uint32()` / `uint64()` default to
 * the varint encodings, matching Rust's `i32`/`i64`/`u32`/`u64`.
 */
/** Every `type_primitive` a TypeScript producer can emit or consume. */
export declare const CANONICAL_PRIMITIVES: readonly ["bool", "string", "binary", "int8", "int16", "int32", "varint32", "int64", "varint64", "uint8", "uint16", "uint32", "var_uint32", "uint64", "var_uint64", "float32", "float64", "timestamp", "date", "decimal", "uuid", "ulid"];
/**
 * A canonical `type_primitive`: one of {@link CANONICAL_PRIMITIVES}, or a
 * constrained decimal `decimal(p,s)` (e.g. `decimal(18,4)`).
 */
export type CanonicalPrimitive = (typeof CANONICAL_PRIMITIVES)[number] | `decimal(${number},${number})`;
/**
 * The Fory `Type` factory expression for a canonical primitive, as source
 * text (`aster-gen` emits it into the generated file).
 */
export declare function foryTypeExpr(prim: string): string;
/** Build the Fory `Type` descriptor for a canonical primitive at runtime. */
export declare function foryTypeFor(prim: string, Type: any): any;
/**
 * Lower a declared contract default to `FieldDef.default_value` (hex).
 *
 * @param prim - the field's canonical `type_primitive` (element type for a
 *   container field)
 * @param container - `'none' | 'list' | 'set' | 'map'`
 * @param value - the default; for containers it must be empty
 * @throws on any default the v1 table does not define (reserved wire
 *   types, non-empty containers, non-finite / subnormal floats, out-of-range
 *   integers) -- producers must fail fast (§11.3.2.3 corollary 1).
 */
export declare function encodeContractDefault(prim: string, container: 'none' | 'list' | 'set' | 'map', value: unknown, fieldName?: string): string;
//# sourceMappingURL=wire-types.d.ts.map