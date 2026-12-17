/**
 * Simple trust-config primitives.
 *
 * Binary records are encoded by Rust core as Apache Fory XLANG. This module is
 * a typed TypeScript facade over the native helpers; it deliberately does not
 * reimplement the Fory wire shape in JavaScript.
 */
import { loadNative } from '../native.js';
export const HPKE_ENVELOPE_ALG = 'HPKE-Base-X25519-HKDF-SHA256-ChaCha20Poly1305';
const INSPECT_CUSTOM = Symbol.for('nodejs.util.inspect.custom');
let _native;
export function setNativeTrustConfigPrimitives(native) {
    _native = native;
}
function requireNative() {
    if (_native)
        return _native;
    try {
        _native = loadNative();
        return _native;
    }
    catch (err) {
        throw new Error('Native trust-config primitives are unavailable. Ensure @aster-rpc/transport is installed ' +
            `and loadable. Cause: ${err instanceof Error ? err.message : String(err)}`);
    }
}
function copyBytes(bytes) {
    return Uint8Array.from(bytes);
}
export function namespaceSecretId(secret) {
    return copyBytes(requireNative().namespaceSecretId(secret));
}
export class NamespaceCapability {
    kind;
    _namespaceId;
    _material;
    constructor(kind, _namespaceId, _material) {
        this.kind = kind;
        this._namespaceId = _namespaceId;
        this._material = _material;
    }
    static read(namespaceId) {
        if (namespaceId.byteLength !== 32) {
            throw new Error('namespace id must be 32 bytes');
        }
        return new NamespaceCapability('read', copyBytes(namespaceId), copyBytes(namespaceId));
    }
    static write(namespaceSecret) {
        if (namespaceSecret.byteLength !== 32) {
            throw new Error('namespace secret must be 32 bytes');
        }
        return new NamespaceCapability('write', namespaceSecretId(namespaceSecret), copyBytes(namespaceSecret));
    }
    static decodeFory(data) {
        const decoded = requireNative().namespaceCapabilityDecode(data);
        if (decoded.kind !== 'read' && decoded.kind !== 'write') {
            throw new Error(`unknown namespace capability kind: ${decoded.kind}`);
        }
        return new NamespaceCapability(decoded.kind, copyBytes(decoded.namespaceId), copyBytes(decoded.material));
    }
    static decodeCanonical(data) {
        return NamespaceCapability.decodeFory(data);
    }
    get namespaceId() {
        return copyBytes(this._namespaceId);
    }
    get canWrite() {
        return this.kind === 'write';
    }
    encodeFory() {
        const native = requireNative();
        return copyBytes(this.kind === 'read'
            ? native.namespaceCapabilityEncodeRead(this._material)
            : native.namespaceCapabilityEncodeWrite(this._material));
    }
    encodeCanonical() {
        return this.encodeFory();
    }
    exposeMaterial() {
        return copyBytes(this._material);
    }
    exposeSecret() {
        if (this.kind !== 'write') {
            throw new Error('read namespace capability has no namespace secret');
        }
        return copyBytes(this._material);
    }
    toString() {
        return this.kind === 'read'
            ? 'NamespaceCapability.read(<redacted>)'
            : 'NamespaceCapability.write(<redacted>)';
    }
    toJSON() {
        return {
            kind: this.kind,
            namespaceId: '<redacted>',
            canWrite: this.canWrite,
            material: '<redacted>',
        };
    }
    [INSPECT_CUSTOM]() {
        return this.toString();
    }
}
export class HpkeEnvelope {
    alg;
    _encappedKey;
    _ciphertext;
    constructor(alg, _encappedKey, _ciphertext) {
        this.alg = alg;
        this._encappedKey = _encappedKey;
        this._ciphertext = _ciphertext;
        if (alg !== HPKE_ENVELOPE_ALG) {
            throw new Error(`HPKE envelope alg must be ${HPKE_ENVELOPE_ALG}, got ${alg}`);
        }
        if (_encappedKey.byteLength !== 32) {
            throw new Error('HPKE encapped key must be 32 bytes');
        }
        if (_ciphertext.byteLength < 16) {
            throw new Error('HPKE ciphertext must include a 16-byte authentication tag');
        }
    }
    static seal(recipientPublicKey, associatedData, plaintext) {
        return HpkeEnvelope.fromNative(requireNative().hpkeSeal(recipientPublicKey, associatedData, plaintext));
    }
    static decodeFory(data) {
        return HpkeEnvelope.fromNative(requireNative().hpkeEnvelopeDecode(data));
    }
    static decodeCanonical(data) {
        return HpkeEnvelope.decodeFory(data);
    }
    static fromNative(envelope) {
        return new HpkeEnvelope(envelope.alg, copyBytes(envelope.encappedKey), copyBytes(envelope.ciphertext));
    }
    get encappedKey() {
        return copyBytes(this._encappedKey);
    }
    get ciphertext() {
        return copyBytes(this._ciphertext);
    }
    encodeFory() {
        return copyBytes(requireNative().hpkeEnvelopeEncode(this.toNative()));
    }
    encodeCanonical() {
        return this.encodeFory();
    }
    open(recipientPrivateKey, associatedData) {
        return hpkeOpen(recipientPrivateKey, associatedData, this);
    }
    toNative() {
        return {
            alg: this.alg,
            encappedKey: copyBytes(this._encappedKey),
            ciphertext: copyBytes(this._ciphertext),
        };
    }
    toString() {
        return `HpkeEnvelope(alg=${this.alg}, encappedKeyLen=${this._encappedKey.byteLength}, ciphertextLen=${this._ciphertext.byteLength})`;
    }
    [INSPECT_CUSTOM]() {
        return this.toString();
    }
}
export function hpkeGenerateKeypair() {
    const keypair = requireNative().hpkeGenerateKeypair();
    return {
        privateKey: copyBytes(keypair.privateKey),
        publicKey: copyBytes(keypair.publicKey),
    };
}
export function hpkePublicKeyFromPrivate(privateKey) {
    return copyBytes(requireNative().hpkePublicKeyFromPrivate(privateKey));
}
export function hpkeSeal(recipientPublicKey, associatedData, plaintext) {
    return HpkeEnvelope.seal(recipientPublicKey, associatedData, plaintext);
}
export function hpkeOpen(recipientPrivateKey, associatedData, envelope) {
    return copyBytes(requireNative().hpkeOpen(recipientPrivateKey, associatedData, envelope.toNative()));
}
//# sourceMappingURL=config-primitives.js.map