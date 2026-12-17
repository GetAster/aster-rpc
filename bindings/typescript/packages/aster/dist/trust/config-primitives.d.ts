/**
 * Simple trust-config primitives.
 *
 * Binary records are encoded by Rust core as Apache Fory XLANG. This module is
 * a typed TypeScript facade over the native helpers; it deliberately does not
 * reimplement the Fory wire shape in JavaScript.
 */
export declare const HPKE_ENVELOPE_ALG: "HPKE-Base-X25519-HKDF-SHA256-ChaCha20Poly1305";
declare const INSPECT_CUSTOM: unique symbol;
interface NativeDecodedNamespaceCapability {
    kind: string;
    namespaceId: Uint8Array;
    canWrite: boolean;
    material: Uint8Array;
}
interface NativeHpkeKeyPair {
    privateKey: Uint8Array;
    publicKey: Uint8Array;
}
interface NativeHpkeEnvelope {
    alg: string;
    encappedKey: Uint8Array;
    ciphertext: Uint8Array;
}
interface NativeTrustConfigPrimitives {
    namespaceSecretId(secret: Uint8Array): Uint8Array;
    namespaceCapabilityEncodeRead(namespaceId: Uint8Array): Uint8Array;
    namespaceCapabilityEncodeWrite(namespaceSecret: Uint8Array): Uint8Array;
    namespaceCapabilityDecode(data: Uint8Array): NativeDecodedNamespaceCapability;
    hpkeEnvelopeAlg(): string;
    hpkeGenerateKeypair(): NativeHpkeKeyPair;
    hpkePublicKeyFromPrivate(privateKey: Uint8Array): Uint8Array;
    hpkeSeal(recipientPublicKey: Uint8Array, associatedData: Uint8Array, plaintext: Uint8Array): NativeHpkeEnvelope;
    hpkeOpen(recipientPrivateKey: Uint8Array, associatedData: Uint8Array, envelope: NativeHpkeEnvelope): Uint8Array;
    hpkeEnvelopeEncode(envelope: NativeHpkeEnvelope): Uint8Array;
    hpkeEnvelopeDecode(data: Uint8Array): NativeHpkeEnvelope;
}
export declare function setNativeTrustConfigPrimitives(native: NativeTrustConfigPrimitives): void;
export declare function namespaceSecretId(secret: Uint8Array): Uint8Array;
export declare class NamespaceCapability {
    readonly kind: 'read' | 'write';
    private readonly _namespaceId;
    private readonly _material;
    private constructor();
    static read(namespaceId: Uint8Array): NamespaceCapability;
    static write(namespaceSecret: Uint8Array): NamespaceCapability;
    static decodeFory(data: Uint8Array): NamespaceCapability;
    static decodeCanonical(data: Uint8Array): NamespaceCapability;
    get namespaceId(): Uint8Array;
    get canWrite(): boolean;
    encodeFory(): Uint8Array;
    encodeCanonical(): Uint8Array;
    exposeMaterial(): Uint8Array;
    exposeSecret(): Uint8Array;
    toString(): string;
    toJSON(): Record<string, unknown>;
    [INSPECT_CUSTOM](): string;
}
export interface HpkeKeyPair {
    privateKey: Uint8Array;
    publicKey: Uint8Array;
}
export declare class HpkeEnvelope {
    readonly alg: string;
    private readonly _encappedKey;
    private readonly _ciphertext;
    constructor(alg: string, _encappedKey: Uint8Array, _ciphertext: Uint8Array);
    static seal(recipientPublicKey: Uint8Array, associatedData: Uint8Array, plaintext: Uint8Array): HpkeEnvelope;
    static decodeFory(data: Uint8Array): HpkeEnvelope;
    static decodeCanonical(data: Uint8Array): HpkeEnvelope;
    private static fromNative;
    get encappedKey(): Uint8Array;
    get ciphertext(): Uint8Array;
    encodeFory(): Uint8Array;
    encodeCanonical(): Uint8Array;
    open(recipientPrivateKey: Uint8Array, associatedData: Uint8Array): Uint8Array;
    toNative(): NativeHpkeEnvelope;
    toString(): string;
    [INSPECT_CUSTOM](): string;
}
export declare function hpkeGenerateKeypair(): HpkeKeyPair;
export declare function hpkePublicKeyFromPrivate(privateKey: Uint8Array): Uint8Array;
export declare function hpkeSeal(recipientPublicKey: Uint8Array, associatedData: Uint8Array, plaintext: Uint8Array): HpkeEnvelope;
export declare function hpkeOpen(recipientPrivateKey: Uint8Array, associatedData: Uint8Array, envelope: HpkeEnvelope): Uint8Array;
export {};
//# sourceMappingURL=config-primitives.d.ts.map