/**
 * Field names (`_internal/docs/aster-rpc/specs/261016_Aster-FieldNaming.md`). A field's contract name is
 * the TypeScript property name, verbatim, or its `@WireName('...')` when the
 * contract is defined in another language. Fory JS matches fields by its
 * snake_case form of the property name, so contract definition (`aster-gen`)
 * refuses a name that is not plain, a property whose Fory form differs from
 * the snake_case form of its name, and two fields with one snake_case form.
 */
/**
 * The reference snake_case form: Rust fory-core's `to_snake_case`, which Fory
 * JS's `TypeMeta.toSnakeCase` also implements (the conformance vectors pin
 * both).
 */
export declare function referenceSnakeCase(name: string): string;
/**
 * Why `name` is not plain, or `undefined` when it is: every ASCII capital
 * starts the name or follows an ASCII lowercase letter or a digit, no
 * non-ASCII letter is uppercase, and the name does not end in `_`.
 */
export declare function notPlain(name: string): string | undefined;
/** A plain spelling of `name` (`userID` -> `userId`, `HTTPServer` -> `HttpServer`). */
export declare function plainSuggestion(name: string): string;
/** One field: Fory's snake_case form of the member, and the contract name. */
export interface FieldNameEntry {
    memberSnake: string;
    name: string;
}
/** Check one type's fields; throws an `Error` naming the first offending field. */
export declare function checkFieldNames(fields: readonly FieldNameEntry[]): void;
//# sourceMappingURL=field-names.d.ts.map