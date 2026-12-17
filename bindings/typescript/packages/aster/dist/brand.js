/**
 * Branded numeric types for explicit wire-type selection.
 *
 * TypeScript's `number` is IEEE 754 double, so the spec's language
 * mapping table (`_internal/docs/aster-rpc/specs/260401_Aster-ContractIdentity.md` §11.3.2.3) maps
 * it to `float64` — the honest mapping. When a field needs a narrower
 * integer or a specific float width on the wire, annotate it with one
 * of the branded types here. The build-time scanner (`aster-gen`)
 * recognizes the brand and emits the right wire type.
 *
 * These are zero-cost at runtime: the brand is a type-level phantom.
 * The cast helpers exist so you can write `const n: i32 = i32(42)` at
 * call sites that need the branded type.
 *
 * @example
 * ```ts
 * import { WireType } from '@aster-rpc/aster';
 * import type { i32, i64, u32, f32 } from '@aster-rpc/aster';
 *
 * @WireType('inventory/Item')
 * class Item {
 *   sku = '';
 *   quantity: i32 = 0 as i32;
 *   total_bytes: i64 = 0n as i64;
 * }
 * ```
 */
export const i8 = (n) => n;
export const i16 = (n) => n;
export const i32 = (n) => n;
export const i64 = (n) => n;
export const u8 = (n) => n;
export const u16 = (n) => n;
export const u32 = (n) => n;
export const u64 = (n) => n;
export const f32 = (n) => n;
export const f64 = (n) => n;
/** Canonical wire type token for each brand, matching the §11.3.2.3 wire type set. */
export const BRAND_TO_WIRE = {
    i8: 'int8',
    i16: 'int16',
    i32: 'int32',
    i64: 'int64',
    u8: 'uint8',
    u16: 'uint16',
    u32: 'uint32',
    u64: 'uint64',
    f32: 'float32',
    f64: 'float64',
};
//# sourceMappingURL=brand.js.map