/**
 * RCAN (Role-based Capability Access control Network) validation.
 *
 * Spec reference: 260403_Aster-trust-spec.md
 *
 * Evaluates caller roles against capability requirements (ROLE, ANY_OF, ALL_OF).
 * Also provides encode/decode for RCAN grant bytes (opaque until spec pins format).
 */
import type { CapabilityRequirement } from '../service.js';
/** Extract caller roles from attributes (comma-separated aster.role). */
export declare function extractCallerRoles(attributes: Record<string, string>): Set<string>;
/**
 * Evaluate a capability requirement against caller attributes.
 *
 * @returns true if the caller satisfies the requirement.
 */
export declare function evaluateCapability(requirement: CapabilityRequirement, callerAttributes: Record<string, string>): boolean;
/**
 * Validate an RCAN grant (opaque bytes).
 * Currently a stub — non-empty grants accepted, empty bytes rejected.
 *
 * @returns [valid, reason]
 */
export declare function validateRcan(rcanBytes: Uint8Array): [boolean, string | undefined];
/** Pass-through encoder for RCAN grant bytes. */
export declare function encodeRcan(data: Uint8Array): Uint8Array;
/** Pass-through decoder for RCAN grant bytes. */
export declare function decodeRcan(data: Uint8Array): Uint8Array;
//# sourceMappingURL=rcan.d.ts.map