/**
 * Contract identity — canonical serialization and BLAKE3 hashing.
 *
 * Spec reference: 260401_Aster-ContractIdentity.md S11.3
 *
 * Contract ID = BLAKE3(canonical_xlang_bytes(ServiceContract))
 *
 * All canonical encoding and hashing is delegated to the Rust core via
 * NAPI-RS. The native binding is required — without it, there is no Iroh
 * transport either, so the entire binding is non-functional.
 */
export declare const TypeKind: {
    readonly PRIMITIVE: 0;
    readonly REF: 1;
    readonly SELF_REF: 2;
    readonly ANY: 3;
};
export declare const ContainerKind: {
    readonly NONE: 0;
    readonly LIST: 1;
    readonly SET: 2;
    readonly MAP: 3;
};
export declare const TypeDefKind: {
    readonly MESSAGE: 0;
    readonly ENUM: 1;
    readonly UNION: 2;
};
export declare const MethodPattern: {
    readonly UNARY: 0;
    readonly SERVER_STREAM: 1;
    readonly CLIENT_STREAM: 2;
    readonly BIDI_STREAM: 3;
};
export declare const CapabilityKind: {
    readonly ROLE: 0;
    readonly ANY_OF: 1;
    readonly ALL_OF: 2;
};
export declare const ScopeKind: {
    readonly SHARED: 0;
    readonly SESSION: 1;
    /** Legacy alias kept for back-compat with code that imported ScopeKind.STREAM.
     *  Resolves to the same integer (1), so contract ids are unaffected. */
    readonly STREAM: 1;
};
export interface CapabilityRequirement {
    kind: number;
    roles: string[];
}
export interface MethodDef {
    name: string;
    pattern: number;
    requestType: Uint8Array;
    responseType: Uint8Array;
    idempotent: boolean;
    defaultTimeout: number;
    requires?: CapabilityRequirement;
}
export interface ServiceContract {
    name: string;
    version: number;
    methods: MethodDef[];
    serializationModes: string[];
    scoped: number;
    requires?: CapabilityRequirement;
}
/**
 * Normalise declared serialization modes to the canonical lowercase names.
 * An empty / absent list means the default, `["xlang"]` -- the same default
 * the Rust (`#[aster::service]`) and Python producers apply, so the three
 * compute the same `contract_id` for the same service.
 */
export declare function canonicalSerializationModes(modes?: readonly (number | string)[]): string[];
interface NativeContract {
    canonicalBytesFromJson(typeName: string, json: string): Uint8Array;
    canonicalBytesToJson(typeName: string, data: Uint8Array): string;
    computeTypeHash(data: Uint8Array): Uint8Array;
    computeContractIdFromJson(json: string): string;
}
/**
 * Set the native contract binding. Called once at startup when the
 * NAPI-RS addon is loaded.
 */
export declare function setNativeContract(native: NativeContract): void;
/** Serialize a ServiceContract to canonical XLANG bytes via Rust core. */
export declare function canonicalXlangBytes(contract: ServiceContract): Uint8Array;
/** Compute BLAKE3 hash of canonical bytes. Returns 64-char hex string. */
export declare function computeContractId(canonicalBytes: Uint8Array): string;
/** Compute contract ID directly from a ServiceContract (most efficient path). */
export declare function contractIdFromJson(contract: ServiceContract): string;
/** Alias for contractIdFromJson. */
export declare function contractIdFromContract(contract: ServiceContract): string;
/**
 * Decoded `FieldDef` shape matching the Rust core struct. Lives here
 * rather than in `manifest.ts` because it's the canonical view — the
 * manifest's `ManifestField` is a human-friendly projection on top of
 * it. Hex-encoded fields (type_ref, container_key_ref, default_value)
 * are kept as hex strings to round-trip the canonical byte form.
 */
export interface CanonicalFieldDef {
    id: number;
    name: string;
    typeKind: number;
    typePrimitive: string;
    typeRef: string;
    selfRefName: string;
    optional: boolean;
    refTracked: boolean;
    container: number;
    containerKeyKind: number;
    containerKeyPrimitive: string;
    containerKeyRef: string;
    required: boolean;
    defaultValue: string;
}
export interface CanonicalEnumValueDef {
    name: string;
    value: number;
}
export interface CanonicalUnionVariantDef {
    name: string;
    id: number;
    typeRef: string;
}
export interface CanonicalTypeDef {
    kind: number;
    package: string;
    name: string;
    fields: CanonicalFieldDef[];
    enumValues: CanonicalEnumValueDef[];
    unionVariants: CanonicalUnionVariantDef[];
}
/**
 * Decode canonical XLANG bytes of a `TypeDef` (produced by
 * `canonicalXlangBytes` on a single type graph node) back into the
 * struct form. Hash-bearing bytes fields are returned hex-encoded.
 *
 * Wraps `canonicalBytesToJson("TypeDef", bytes)` in the NAPI binding.
 * Callers that only need the field list (dynamic proxy nested-type
 * resolution) can read `.fields` directly; the decoded shape mirrors
 * the Rust `TypeDef` struct one-to-one.
 */
export declare function decodeTypeDefBytes(bytes: Uint8Array): CanonicalTypeDef;
/**
 * Compute a contract ID from a @Service-decorated class.
 * Builds the ServiceContract from service info and computes its ID.
 */
export declare function contractIdFromService(serviceClass: new (...args: any[]) => any): string;
/**
 * Build the transitive type graph for a set of @WireType classes.
 * Alias for walkTypeGraph (from codec.ts) for contract identity use.
 */
export declare function buildTypeGraph(rootTypes: (new (...args: any[]) => any)[]): (new (...args: any[]) => any)[];
/**
 * Build a ServiceContract from a ServiceInfo object.
 * Used for contract identity verification.
 *
 * When `requestTypeHash` / `responseTypeHash` are present on a method
 * (populated by `registerGenerated` from the aster-gen build-time
 * scanner), they're threaded through to the ServiceContract so that
 * the resulting `contract_id` matches what Python/Java compute for the
 * same logical service. When absent (runtime-only path without
 * codegen), the method falls back to 32 zero bytes — contract_id is
 * then stable-per-service but not cross-language equivalent.
 */
export declare function fromServiceInfo(info: {
    name: string;
    version: number;
    scoped?: string;
    methods: Map<string, {
        name: string;
        pattern: string;
        idempotent?: boolean;
        timeout?: number;
        requires?: {
            kind: string;
            roles: string[];
        } | string;
        requestTypeHash?: Uint8Array;
        responseTypeHash?: Uint8Array;
    }>;
    requires?: {
        kind: string;
        roles: string[];
    } | string;
    serializationModes?: readonly (number | string)[];
}): ServiceContract;
export {};
//# sourceMappingURL=identity.d.ts.map