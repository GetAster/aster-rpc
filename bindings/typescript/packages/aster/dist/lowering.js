/**
 * lowering.ts -- decorators → `DynamicService` (plan T4, design
 * `261003_dynamic-dispatch-design.md` §1.5 / §4.3).
 *
 * Turns a `@Service` class's {@link ServiceInfo} (from the TC39 decorators
 * or `registerGenerated`) into the JSON registration form of
 * `aster::rpc::DynamicService`, which the native `DispatchServer` serves.
 * Rust derives the contract from it, runs Gate 3 on the declared `requires`
 * and enforces the method timeouts, so what is enforced is exactly what the
 * `contract_id` commits to.
 *
 * Type hashes come from `aster-gen` (`requestTypeHash` / `responseTypeHash`,
 * stamped by `registerGenerated`); without codegen a method falls back to
 * the zero hash, as {@link fromServiceInfo} always has.
 *
 * `method_idx` is the position in `ServiceInfo.methods` (insertion order),
 * which is also the index the dispatcher's handler table uses.
 */
import { getServiceInfo } from './service.js';
import { canonicalSerializationModes } from './contract/identity.js';
import { loadNative } from './native.js';
const ZERO_HASH = '0'.repeat(64);
const WIRE_TYPE_KEY = Symbol.for('aster.wire_type');
const PATTERNS = new Set(['unary', 'server_stream', 'client_stream', 'bidi_stream']);
/**
 * A `requires=` value as `{kind, roles}` (or `undefined`). Accepts a
 * {@link CapabilityRequirement} or a role string (one role, `role` kind).
 */
export function normalizeRequirement(req) {
    if (req == null)
        return undefined;
    if (typeof req === 'string')
        return { kind: 'role', roles: [req] };
    const kind = String(req.kind);
    if (kind !== 'role' && kind !== 'any_of' && kind !== 'all_of') {
        throw new TypeError(`unknown capability kind ${JSON.stringify(req.kind)}`);
    }
    return { kind, roles: req.roles.map(String) };
}
function hex(data) {
    if (!data)
        return ZERO_HASH;
    let out = '';
    for (const b of data)
        out += b.toString(16).padStart(2, '0');
    return out;
}
function display(tp) {
    if (typeof tp !== 'function')
        return undefined;
    const tag = tp[WIRE_TYPE_KEY];
    if (typeof tag === 'string' && tag)
        return tag;
    return tp.name || undefined;
}
function lowerMethod(name, mi) {
    const pattern = (PATTERNS.has(mi.pattern) ? mi.pattern : 'unary');
    const m = {
        name: name.normalize('NFC'),
        pattern,
        request: { hash: hex(mi.requestTypeHash) },
        response: { hash: hex(mi.responseTypeHash) },
    };
    const reqDisplay = display(mi.requestType);
    const respDisplay = display(mi.responseType);
    if (reqDisplay)
        m.request.display = reqDisplay;
    if (respDisplay)
        m.response.display = respDisplay;
    if (mi.idempotent)
        m.idempotent = true;
    if (mi.timeout && mi.timeout > 0)
        m.default_timeout = Number(mi.timeout);
    const req = normalizeRequirement(mi.requires);
    if (req)
        m.requires = req;
    if (mi.responseBufferBytes !== undefined) {
        const n = mi.responseBufferBytes;
        if (typeof n !== 'number' || !Number.isSafeInteger(n) || n < 0) {
            throw new RangeError(`method ${JSON.stringify(name)}: responseBufferBytes ${String(n)} is outside 1..=134217728 bytes (1 byte to 128 MiB)`);
        }
        // The range (1..=128 MiB) is validated by the native registration.
        m.limits = { ...m.limits, response_buffer_bytes: n };
    }
    return m;
}
function infoOf(service) {
    if (service.methods instanceof Map && typeof service.name === 'string') {
        return service;
    }
    const info = getServiceInfo(service);
    if (!info)
        throw new TypeError('not a @Service class, instance or ServiceInfo');
    return info;
}
/**
 * Lower a service to its `DynamicService` JSON object (design §1.5).
 * `manifestJson` passes a binding manifest through verbatim (§1.3).
 */
export function lowerService(service, opts) {
    const info = infoOf(service);
    const modes = canonicalSerializationModes(info.serializationModes);
    const out = {
        name: info.name.normalize('NFC'),
        version: info.version,
        scope: info.scoped === 'session' || info.scoped === 'stream' ? 'session' : 'shared',
        serialization_modes: modes,
        methods: [],
    };
    if (modes.includes('native'))
        out.producer_language = 'typescript';
    const req = normalizeRequirement(info.requires);
    if (req)
        out.requires = req;
    for (const [name, mi] of info.methods)
        out.methods.push(lowerMethod(name, mi));
    if (opts?.manifestJson !== undefined)
        out.manifest_json = opts.manifestJson;
    return out;
}
/** {@link lowerService}, serialized. */
export function lowerServiceJson(service, opts) {
    return JSON.stringify(lowerService(service, opts));
}
/**
 * The contract id Rust derives from the lowered service (it validates the
 * registration too). Equals `contractIdFromContract(fromServiceInfo(info))`.
 */
export function dynamicContractId(service) {
    const spec = Array.isArray(service.methods)
        ? service
        : lowerService(service);
    return loadNative().dynamicServiceContractId(JSON.stringify(spec));
}
//# sourceMappingURL=lowering.js.map