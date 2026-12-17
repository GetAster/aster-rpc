/**
 * Ed25519 signing/verification helpers (used by delegated admission).
 *
 * The legacy consumer / producer credential formats that lived here were
 * retired with consumer admission: `AsterServer` admits peers with
 * Enrollment (`_internal/docs/aster-rpc/working_ideas/261012_aster-enrollment.md` §15).
 * Ed25519 operations use @noble/ed25519 for portability.
 */
/** Reserved attribute keys. */
export declare const ATTR_ROLE = "aster.role";
export declare const ATTR_NAME = "aster.name";
/**
 * Generate an ed25519 keypair.
 * Returns [privateKey (32 bytes), publicKey (32 bytes)].
 *
 * Requires @noble/ed25519:
 * ```ts
 * import { utils } from '@noble/ed25519';
 * const privKey = utils.randomPrivateKey();
 * const pubKey = await getPublicKeyAsync(privKey);
 * ```
 */
export declare function generateKeypair(): Promise<[Uint8Array, Uint8Array]>;
/**
 * Sign a message with an ed25519 private key.
 * Returns 64-byte signature.
 */
export declare function sign(privateKey: Uint8Array, message: Uint8Array): Promise<Uint8Array>;
/**
 * Verify an ed25519 signature.
 */
export declare function verify(publicKey: Uint8Array, message: Uint8Array, signature: Uint8Array): Promise<boolean>;
declare function hexToBytes(hex: string): Uint8Array;
declare function bytesToHex(bytes: Uint8Array): string;
declare function concatBytes(arrays: Uint8Array[]): Uint8Array;
/**
 * Generate a root keypair (alias for generateKeypair).
 * Returns [privateKey, publicKey] as raw 32-byte arrays.
 */
export declare function generateRootKeypair(): Promise<[Uint8Array, Uint8Array]>;
/**
 * Load a raw 32-byte private key.
 * Returns the key as-is (validates length).
 */
export declare function loadPrivateKey(privRaw: Uint8Array): Uint8Array;
/**
 * Load a raw 32-byte public key.
 * Returns the key as-is (validates length).
 */
export declare function loadPublicKey(pubRaw: Uint8Array): Uint8Array;
/**
 * Verify an ed25519 signature.
 * Alias for the low-level `verify()` with a consistent signature.
 */
export declare function verifySignature(publicKey: Uint8Array, message: Uint8Array, signature: Uint8Array): Promise<boolean>;
export { hexToBytes, bytesToHex, concatBytes };
//# sourceMappingURL=credentials.d.ts.map