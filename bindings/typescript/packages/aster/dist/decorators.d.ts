/**
 * Service and method decorators for defining Aster RPC services.
 *
 * Spec reference: S7.1-7.4 (decorators), S7.6 (language ownership).
 *
 * Uses TC39 Stage 3 decorators (TS 5.0+). These compile away during
 * TypeScript compilation — no runtime decorator support needed.
 *
 * **Build-time codegen.** The scanner CLI `aster-gen` (ships in this
 * package as a `bin`) walks your `tsconfig.json` at build time and
 * emits `aster-rpc.generated.ts` carrying full service metadata
 * derived from AST types — no runtime reflection, no manual
 * `{ request, response }` options. `AsterServer.start()` auto-imports
 * the generated file. See the README for the full workflow.
 *
 * @example
 * ```ts
 * @Service({ name: "Echo", version: 1 })
 * class EchoService {
 *   @Rpc({ timeout: 30 })
 *   async echo(req: EchoRequest): Promise<EchoResponse> {
 *     return new EchoResponse({ reply: req.message });
 *   }
 *
 *   @ServerStream()
 *   async *watchItems(req: WatchRequest): AsyncGenerator<ItemUpdate> {
 *     yield new ItemUpdate({ item: "one" });
 *   }
 * }
 * ```
 */
import type { SerializationMode } from './types.js';
import type { Metadata } from './metadata.js';
import { type CapabilityRequirement } from './service.js';
export interface ServiceOptions {
    name: string;
    version?: number;
    /** Dispatch scope. Canonical values are 'shared' and 'session'.
     *  The legacy alias 'stream' is still accepted on input. */
    scoped?: 'shared' | 'session' | 'stream';
    serialization?: SerializationMode[];
    requires?: CapabilityRequirement;
    metadata?: Metadata;
}
/**
 * Decorate a class as an Aster RPC service.
 *
 * @example
 * ```ts
 * @Service({ name: "Echo", version: 1 })
 * class EchoService { ... }
 * ```
 */
export declare function Service(options: ServiceOptions): <T extends new (...args: any[]) => any>(target: T, _context?: ClassDecoratorContext) => T;
interface RpcOptions {
    /** Override wire name (defaults to the method name). */
    name?: string;
    timeout?: number;
    idempotent?: boolean;
    serialization?: SerializationMode;
    requires?: CapabilityRequirement | string;
    metadata?: Metadata;
    /**
     * Tighten this method's per-call response buffer, in bytes: 1 to 128 MiB.
     * The lower of this and the server's value applies; a method cannot raise
     * it. Runtime policy, not part of the contract id. Out of range is refused
     * at start.
     */
    responseBufferBytes?: number;
    /**
     * **Legacy.** Request message constructor. Before `aster-gen`,
     * this was required so the manifest publisher and `gen-client`
     * could reach the type despite erasure. With `aster-gen` the
     * scanner reads the first parameter type from the AST — omit
     * this option. Still honored as a fallback when the scanner
     * hasn't been run; see `_internal/docs/aster-rpc/_archive/ffi_spec/260414_ts-buildtime-audit.md`.
     *
     * @deprecated Run `bunx aster-gen` and call `registerGenerated()`
     *   instead.
     */
    request?: new (...args: any[]) => any;
    /**
     * **Legacy.** Response message constructor. See {@link request}.
     *
     * @deprecated Run `bunx aster-gen` and call `registerGenerated()`
     *   instead.
     */
    response?: new (...args: any[]) => any;
}
/**
 * Mark a method as a unary RPC (single request, single response).
 *
 * @example
 * ```ts
 * @Rpc({ timeout: 30, idempotent: true })
 * async getUser(req: GetUserRequest): Promise<User> { ... }
 * ```
 */
export declare function Rpc(options?: RpcOptions): (this: unknown, ...args: any[]) => any;
/**
 * Mark a method as a server-streaming RPC (single request, multiple responses).
 * Method must be an async generator.
 *
 * @example
 * ```ts
 * @ServerStream()
 * async *watchUpdates(req: WatchRequest): AsyncGenerator<Update> { ... }
 * ```
 */
export declare function ServerStream(options?: RpcOptions): (this: unknown, ...args: any[]) => any;
/**
 * Mark a method as a client-streaming RPC (multiple requests, single response).
 *
 * @example
 * ```ts
 * @ClientStream()
 * async uploadBatch(requests: AsyncIterable<Item>): Promise<BatchResult> { ... }
 * ```
 */
export declare function ClientStream(options?: RpcOptions): (this: unknown, ...args: any[]) => any;
/**
 * Mark a method as a bidirectional-streaming RPC.
 *
 * @example
 * ```ts
 * @BidiStream()
 * async *chat(requests: AsyncIterable<Message>): AsyncGenerator<Message> { ... }
 * ```
 */
export declare function BidiStream(options?: RpcOptions): (this: unknown, ...args: any[]) => any;
/** Metadata key for wire type tag. */
export declare const WIRE_TYPE_KEY: unique symbol;
/** Metadata key for wire type field metadata. */
export declare const WIRE_TYPE_FIELDS_KEY: unique symbol;
/**
 * Options for the `WireType` decorator.
 * @group Decorators
 */
export interface WireTypeOptions {
    /** Field-level metadata (field name -> Metadata). */
    metadata?: Record<string, Metadata>;
}
/**
 * Register a class as a Fory XLANG wire type.
 *
 * @example
 * ```ts
 * @WireType("billing/Invoice")
 * class Invoice {
 *   amount = 0;
 *   currency = "USD";
 * }
 *
 * @WireType("billing/Invoice", {
 *   metadata: { amount: new Metadata({ description: "Total in cents" }) }
 * })
 * class InvoiceWithDocs {
 *   amount = 0;
 *   currency = "USD";
 * }
 * ```
 */
export declare function WireType(tag: string, options?: WireTypeOptions): <T extends new (...args: any[]) => any>(target: T, context: ClassDecoratorContext) => T;
/** Static key holding a `@WireType` class's declared contract defaults. */
export declare const CONTRACT_DEFAULTS_KEY: unique symbol;
/**
 * Declare a field's **contract default** (Aster-ContractIdentity §11.3.2.3).
 *
 * Every TypeScript field needs an initializer, so a plain initializer is
 * *not* a contract default: such a field stays `required` in the contract.
 * Mark the fields whose default is part of the contract -- the value is then
 * baked into `contract_id` (`FieldDef.required = false`, `default_value` =
 * the canonical encoding), exactly as Rust's `#[aster(default = ...)]`.
 *
 * - `@ContractDefault()` -- the field's initializer is the default.
 * - `@ContractDefault(value)` -- `value` is the default (should equal the
 *   initializer).
 *
 * Allowed: `string`, `boolean`, `i32`/`i64`/`bigint`, `number` (float64),
 * nullable scalars (non-null default), and empty `[]` / `Set` / `Map` /
 * `Record`. Anything else fails at `aster-gen` time. Defaults never change
 * the Fory payload bytes. `aster-gen` reads these decorators statically,
 * so the value must be a literal.
 *
 * @example
 * ```ts
 * @WireType('defaults.v1/Settings')
 * class Settings {
 *   name = '';                          // required
 *   @ContractDefault() state = 'idle';  // default "idle"
 *   @ContractDefault() retries: i32 = i32(-3);
 *   @ContractDefault() tags: string[] = [];
 * }
 * ```
 * @group Decorators
 */
export declare function ContractDefault(...args: [] | [value: unknown]): (_value: undefined, context: ClassFieldDecoratorContext) => void;
/** Static key holding a `@WireType` class's `@WireName` overrides (`{ property: name }`). */
export declare const WIRE_NAMES_KEY: unique symbol;
/**
 * A field's **contract name**, when the contract is defined in another
 * language (default: the property name, verbatim; `_internal/docs/aster-rpc/specs/261016_Aster-FieldNaming.md`).
 *
 * Fory writes the property's own snake_case form on the wire, so the name's
 * snake_case form must equal the property's: `@WireName('written_by')` on
 * `writtenBy` is fine, on `author` it is refused. `aster-gen` reads this
 * decorator statically, so the name must be a string literal.
 *
 * @example
 * ```ts
 * @WireType('books.v1/Book')   // a contract defined in Rust
 * class Book {
 *   @WireName('written_by') writtenBy: Author | null = null;
 * }
 * ```
 * @group Decorators
 */
export declare function WireName(name: string): (target: unknown, context: ClassFieldDecoratorContext | string | symbol) => void;
/**
 * The contract defaults declared on a `@WireType` class, as
 * `{ fieldName: value }`. Fields declared with a bare `@ContractDefault()`
 * resolve to the value a default-constructed instance holds.
 */
export declare function getContractDefaults(cls: new (...args: any[]) => any): Record<string, unknown>;
export {};
//# sourceMappingURL=decorators.d.ts.map