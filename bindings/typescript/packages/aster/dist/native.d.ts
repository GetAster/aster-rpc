/**
 * Typed loader for the NAPI-RS addon (`@aster-rpc/transport`).
 *
 * The addon is a CommonJS package; this module is ESM, so it resolves the
 * addon through `createRequire(import.meta.url)`. That works on plain Node
 * ESM as well as Bun and bundlers. The type of the addon comes from the
 * `index.d.ts` that `napi build` generates next to the native loader.
 */
import type * as NativeModule from '@aster-rpc/transport';
/** The full NAPI addon surface, typed from the generated `index.d.ts`. */
export type NativeAddon = typeof NativeModule;
/** A CommonJS `require` scoped to this module (ESM has no global one). */
export declare const requireCjs: NodeJS.Require;
/**
 * Load the native addon, or return `null` if it can't be found.
 *
 * Resolution order:
 *   1. the `@aster-rpc/transport` package (workspace link or npm install);
 *   2. a `.node` binary in `$ASTER_NATIVE_PATH`;
 *   3. a `.node` binary in the usual monorepo locations.
 */
export declare function tryLoadNative(): NativeAddon | null;
/** Load the native addon, throwing a descriptive error if unavailable. */
export declare function loadNative(): NativeAddon;
//# sourceMappingURL=native.d.ts.map