/**
 * Typed TypeScript clients from Aster contract manifests.
 *
 * Implements _internal/docs/aster-rpc/260409_aster-client-generation.md. Lives in this package
 * so generated code tracks this runtime's API; the `aster` CLI runs it as
 * `aster-gen client …` (see `../cli/gen.ts`). Output layout:
 *
 * ```text
 * <out>/<namespace>/
 *   types/<shared-type>.ts, types/<service>-v<version>.ts
 *   services/<service>-v<version>.ts
 *   index.ts
 * ```
 *
 * Ported from the Python CLI's generator; output matched it byte for byte
 * (except the timestamp and float default formatting) until per-call
 * options: every generated method now takes a trailing `callOptions?:
 * CallOptions`, and clients have `withOptions(options)` (Rust's
 * `XClient::with_options`).
 */
export type Manifest = Record<string, any>;
/** CamelCase → snake_case (Python `re.sub` rules). */
export declare function toSnakeCase(name: string): string;
export interface GenerateOptions {
    outDir: string;
    namespace: string;
    /** Recorded in file headers. */
    source?: string;
    /** Header timestamp; defaults to now (UTC, seconds). */
    generatedAt?: string;
}
/** Write client files for `manifests` (service name → manifest); returns their paths. */
export declare function generateTypescriptClients(manifestList: Manifest[], opts: GenerateOptions): string[];
/** The snippet printed after generation. */
export declare function formatUsageSnippet(outDir: string, namespace: string, manifestList: Manifest[], address?: string): string;
//# sourceMappingURL=client.d.ts.map