import { loadNative } from './native.js';
/** Create a self-signed certificate, optionally signed by a 32-byte node identity secret. */
export function generateSelfSignedCertificate(sans = [], nodeSecret) {
    return loadNative().generateSelfSignedCertificate(sans, nodeSecret && Buffer.from(nodeSecret));
}
/** Create a P-256 certificate with a validity period shorter than 14 days. */
export function generateWebTransportCertificate(subject, sans = [], nodeSecret) {
    return loadNative().generateWebTransportCertificate(subject, sans, nodeSecret && Buffer.from(nodeSecret));
}
/** Verify signed node ownership using a trusted expectedNodeId, not an id read only from the certificate.
 * This proves the signed TLS public-key binding, not the whole certificate, chain, expiry, hostname or PKI trust. */
export function verifyCertificateBinding(certificatePem, expectedNodeId) {
    loadNative().verifyCertificateBinding(Buffer.from(certificatePem), expectedNodeId);
}
//# sourceMappingURL=tls.js.map