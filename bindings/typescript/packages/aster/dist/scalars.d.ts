/**
 * Canonical `uuid` / `ulid` / `date` / `decimal` / `decimal(p,s)` payload
 * types (260401_Aster-ContractIdentity.md, "Time, UUID, and Decimal").
 *
 * | TypeScript                 | contract type   | wire                         |
 * |----------------------------|-----------------|------------------------------|
 * | {@link uuid} (string)      | `uuid`          | Fory BINARY, exactly 16 bytes |
 * | {@link ulid} (string)      | `ulid`          | Fory BINARY, exactly 16 bytes |
 * | {@link date} (string)      | `date`          | Fory DATE (days since epoch)  |
 * | {@link Decimal}            | `decimal`       | Fory DECIMAL, its own scale   |
 * | {@link decimal}`<P, S>`    | `decimal(P,S)`  | Fory DECIMAL at scale `S`     |
 * | `Date`                     | `timestamp`     | Fory TIMESTAMP (ms in JS)     |
 *
 * Fory JS has no UUID type, so a `uuid` / `ulid` value travels as the
 * 16-byte BINARY Rust and Python send; the codec converts the string form
 * to bytes on encode and back on decode, and refuses any other length.
 * `decimal(p, s)` is rescaled to scale `s` by zero padding on encode and
 * decode; a value that would need rounding or has more than `p` digits is
 * refused with {@link ScalarError}, never rounded.
 *
 * @example
 * ```ts
 * import { WireType, uuid, ulid, date, Decimal, type decimal } from '@aster-rpc/aster';
 *
 * @WireType('shop.v1/Order')
 * class Order {
 *   id: uuid = uuid('0190f2a8-1b2c-7d3e-8f40-123456789abc');
 *   trace: ulid = ulid('01ARZ3NDEKTSV4RRFFQ69G5FAV');
 *   day: date = date('2024-03-01');
 *   price: decimal<18, 4> = Decimal.parse('0');
 * }
 * ```
 */
/**
 * A value outside a canonical scalar type: an identifier that is not 16
 * bytes, a malformed UUID / ULID / date string, or a decimal that does not
 * fit its declared precision and scale.
 */
export declare class ScalarError extends Error {
    constructor(message: string);
}
/** A UUID in its canonical string form (`8-4-4-4-12` lowercase hex); `uuid` on the wire (16 bytes). */
export type uuid = string & {
    readonly __asterBrand: 'uuid';
};
/** Parse and normalise a UUID string (hyphenated or 32 hex digits, any case). */
export declare function uuid(value: string | Uint8Array): uuid;
/** The 16 bytes (RFC 9562 order) of a UUID string. */
export declare function uuidToBytes(value: string): Uint8Array;
/** The canonical string of a 16-byte UUID; {@link ScalarError} for any other length. */
export declare function uuidFromBytes(bytes: Uint8Array): uuid;
/**
 * A ULID in its string form: 26 characters of Crockford base32, upper case.
 * `ulid` on the wire (16 bytes: 48-bit big-endian ms timestamp, 80 random bits).
 */
export type ulid = string & {
    readonly __asterBrand: 'ulid';
};
/** Parse and normalise a ULID string (case-insensitive) or 16 bytes. */
export declare function ulid(value: string | Uint8Array): ulid;
/** The 16 bytes of a ULID string; {@link ScalarError} when malformed. */
export declare function ulidToBytes(value: string): Uint8Array;
/** The string form of a 16-byte ULID; {@link ScalarError} for any other length. */
export declare function ulidFromBytes(bytes: Uint8Array): ulid;
/** A new ULID for `timestampMs` (default now) with 80 random bits. */
export declare function generateUlid(timestampMs?: number): ulid;
/** The millisecond timestamp in a ULID's first 48 bits. */
export declare function ulidTimestamp(value: string): number;
/** A calendar date with no time zone, `YYYY-MM-DD`; `date` on the wire (Fory DATE). */
export type date = string & {
    readonly __asterBrand: 'date';
};
/** Days since 1970-01-01 of a `YYYY-MM-DD` string. */
export declare function dateToDays(value: string): number;
/** The `YYYY-MM-DD` string of a day count since 1970-01-01. */
export declare function dateFromDays(days: number): date;
/**
 * A `date` value: a `YYYY-MM-DD` string (validated), or the UTC calendar
 * day of a `Date` that is exactly UTC midnight.
 */
export declare function date(value: string | Date): date;
/** The largest declared precision of a `decimal(p, s)`. */
export declare const MAX_DECIMAL_PRECISION = 1000;
/**
 * An exact decimal: `unscaledValue × 10^-scale` (Fory DECIMAL's shape).
 * `decimal` on the wire; the field type {@link decimal}`<P, S>` publishes
 * `decimal(P,S)`. Never built from a float: use a string, a bigint or a
 * safe integer.
 */
export declare class Decimal {
    readonly unscaledValue: bigint;
    readonly scale: number;
    constructor(unscaledValue: bigint | number | string, scale?: number);
    /** Parse a decimal string: `-12.50`, `1e-3`, `+7`. */
    static parse(text: string): Decimal;
    /**
     * A Decimal from a Decimal (Aster's or Fory's), a decimal string, a
     * bigint, or a safe integer. A non-integral `number` is refused
     * (`TypeError`): floats are not exact.
     */
    static from(value: unknown): Decimal;
    /** Plain notation at this value's scale: `-12345.6700`, `99999`. */
    toString(): string;
    toJSON(): string;
    /** Numeric equality (`1.5` equals `1.50`). */
    equals(other: unknown): boolean;
}
/**
 * Field type for `decimal(P,S)`: a {@link Decimal} constrained to `P`
 * significant digits with exactly `S` after the point. The type parameters
 * are what `aster-gen` reads; values are ordinary `Decimal`s.
 */
export type decimal<P extends number, S extends number> = Decimal & {
    readonly __asterDecimal?: readonly [P, S];
};
/** The declared precision and scale of a `decimal(p, s)`. */
export declare class DecimalSpec {
    readonly precision: number;
    readonly scale: number;
    constructor(precision: number, scale: number);
    /** The canonical contract name, `decimal(p,s)` (no spaces). */
    get typePrimitive(): string;
    /** Parse `decimal(p,s)`; `undefined` for any other name. */
    static parse(prim: string): DecimalSpec | undefined;
    /**
     * `value` at exactly `scale` digits after the point, or
     * {@link ScalarError} when that needs rounding or leaves more than
     * `precision` digits.
     */
    rescale(value: unknown): Decimal;
}
/**
 * What one field slot (a scalar, a container element, or a map key) needs
 * from the codec: a canonical scalar to convert, a nested struct (by wire
 * tag) to walk, or nothing.
 * @internal
 */
export type ScalarLeaf = {
    kind: 'uuid';
} | {
    kind: 'ulid';
} | {
    kind: 'date';
} | {
    kind: 'decimal';
} | {
    kind: 'fixed';
    spec: DecimalSpec;
} | {
    kind: 'ref';
    tag: string;
} | {
    kind: 'none';
};
/** @internal */
export interface ScalarFieldPlan {
    name: string;
    container: 'none' | 'list' | 'set' | 'map';
    value: ScalarLeaf;
    key?: ScalarLeaf;
}
/** The leaf a canonical `type_primitive` needs. @internal */
export declare function scalarLeafFor(prim: string): ScalarLeaf;
/**
 * Record how the codec converts the fields of wire type `tag`. Called by
 * `registerGenerated` and the dynamic type factory. @internal
 */
export declare function registerScalarPlan(tag: string, fields: readonly ScalarFieldPlan[]): void;
/** Whether values of `tag` hold (transitively) a canonical scalar. @internal */
export declare function scalarsNeeded(tag: string | undefined): boolean;
/**
 * `value` (a wire type `tag` object) with canonical-scalar values replaced
 * by what Fory writes. Converted structs are shallow copies; `value` is not
 * modified. @internal
 */
export declare function scalarsToWire(value: unknown, tag: string | undefined): unknown;
/**
 * A freshly decoded `value` with Fory's carriers converted back to the
 * canonical scalars and checked (in place). @internal
 */
export declare function scalarsFromWire(value: unknown, tag: string | undefined): unknown;
//# sourceMappingURL=scalars.d.ts.map