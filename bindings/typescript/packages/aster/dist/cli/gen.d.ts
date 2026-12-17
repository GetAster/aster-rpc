#!/usr/bin/env node
/**
 * `aster-gen` — build-time scanner for `@aster-rpc/aster` services.
 *
 * Reads a TypeScript project via the TS compiler API, finds every
 * class decorated with `@Service` / `@WireType` from `@aster-rpc/aster`,
 * and emits an `aster-rpc.generated.ts` file that exports `SERVICES` and
 * `WIRE_TYPES` literals, auto-imported by `AsterServer.start()`.
 *
 * See `_internal/docs/aster-rpc/_archive/ffi_spec/260414_ts-buildtime-audit.md` for the design notes and
 * `_internal/docs/aster-rpc/specs/260401_Aster-ContractIdentity.md` §11.3.2.3 for the authoritative
 * TS type → wire type mapping.
 *
 * Usage:
 * ```
 *   npx aster-gen                           # defaults: ./tsconfig.json, ./aster-rpc.generated.ts
 *   npx aster-gen -p tsconfig.app.json
 *   npx aster-gen -o build/aster-rpc.generated.ts
 * ```
 */
declare class ScanError extends Error {
    loc?: string | undefined;
    constructor(msg: string, loc?: string | undefined);
}
export interface GenerateOptions {
    /** Path to `tsconfig.json`. */
    project: string;
    /** Output path for `aster-rpc.generated.ts`. */
    out: string;
    /** Log discovered classes to stderr. */
    verbose?: boolean;
}
export interface GenerateResult {
    outPath: string;
    wireTypeCount: number;
    serviceCount: number;
    warnings: readonly string[];
}
/**
 * Programmatic entry point: scan a TypeScript project and write
 * `aster-rpc.generated.ts`. Used by the `aster-gen` CLI, the Vite /
 * Webpack plugins, and test harnesses.
 *
 * Throws `ScanError` on unsupported types; callers decide whether to
 * surface as a warning or hard-fail.
 */
export declare function generate(options: GenerateOptions): GenerateResult;
export { ScanError };
//# sourceMappingURL=gen.d.ts.map