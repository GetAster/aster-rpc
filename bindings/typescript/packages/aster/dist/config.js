/**
 * AsterConfig — node / server / client configuration.
 *
 * A typed options object lowered onto the Rust `aster::AsterConfig`. Loading
 * is done by the Rust loaders (plan D1), so env / TOML semantics are the same
 * in every binding (`docs/aster-rust-getstarted.md` §2.2):
 *
 *   defaults < `aster.toml` ({@link AsterConfig.fromFile}) <
 *   `ASTER_*` env ({@link AsterConfig.fromEnv}) < fields set in code
 *
 * @example
 * ```ts
 * await using node = await Node.start({
 *   ...AsterConfig.fromEnv(),
 *   storagePath: '/var/lib/my-app',
 *   secretKeyFile: '/var/lib/my-app/node.key',
 * });
 * ```
 */
import { loadNative } from './native.js';
function keyHex(value) {
    if (value === undefined || value === null)
        return undefined;
    return typeof value === 'string' ? value : Buffer.from(value).toString('hex');
}
/** Lower an {@link AsterConfig} to the native object shape. @internal */
export function toNativeConfig(config = {}) {
    const { rootPubkey, secretKey, alpns, ...rest } = config;
    const out = {};
    for (const [k, v] of Object.entries(rest)) {
        if (v !== undefined && v !== null)
            out[k] = v;
    }
    const root = keyHex(rootPubkey);
    if (root !== undefined)
        out.rootPubkey = root;
    const secret = keyHex(secretKey);
    if (secret !== undefined)
        out.secretKey = secret;
    if (alpns) {
        out.alpns = alpns.map((a) => (typeof a === 'string' ? Buffer.from(a) : Buffer.from(a)));
    }
    return out;
}
/**
 * The `ASTER_*` entries of `process.env`, handed to the Rust loaders so they
 * see what JavaScript sees. Rust would otherwise read the C environment,
 * which Bun does not update when a program assigns `process.env.X` at run
 * time (Node does).
 */
function asterEnv() {
    // Windows variable names are case-insensitive, as Rust's lookup there was.
    const fold = process.platform === 'win32';
    const out = {};
    for (const [k, v] of Object.entries(process.env)) {
        const key = fold ? k.toUpperCase() : k;
        if (key.startsWith('ASTER_') && v !== undefined)
            out[key] = v;
    }
    return out;
}
function fromNative(native) {
    const out = {};
    for (const [k, v] of Object.entries(native)) {
        if (v !== undefined && v !== null)
            out[k] = v;
    }
    return out;
}
/**
 * Loaders for {@link AsterConfig}, backed by the Rust `aster::AsterConfig`.
 * @group Server and Client
 */
export const AsterConfig = {
    /** Defaults overlaid with the `ASTER_*` entries of `process.env`. */
    fromEnv() {
        return fromNative(loadNative().asterConfigFromEnv(asterEnv()));
    },
    /** Defaults < the `aster.toml` at `path` < `ASTER_*` entries of `process.env`. */
    fromFile(path) {
        return fromNative(loadNative().asterConfigFromFile(path, asterEnv()));
    },
    /**
     * Validate `config` in Rust and return it with every default filled in.
     * Reads neither env nor files.
     */
    resolve(config = {}) {
        return fromNative(loadNative().asterConfigResolve(toNativeConfig(config)));
    },
};
/**
 * Overlay `override` on `base` the way `AsterServer` / `AsterClient` resolve
 * their configuration (`{ ...AsterConfig.fromEnv(), ...opts.config }`), but
 * merging the `enrollment` section (and its `limits` / `roles`), `identity`
 * and `remoteConfig` field by field, so setting one value in code keeps the
 * rest from the environment or file.
 */
export function mergeConfig(base, override = {}) {
    const out = { ...base, ...override };
    if (base.enrollment && override.enrollment) {
        const b = base.enrollment;
        const o = override.enrollment;
        out.enrollment = {
            ...b,
            ...o,
            ...(b.limits || o.limits ? { limits: { ...b.limits, ...o.limits } } : {}),
            ...(b.roles || o.roles ? { roles: { ...b.roles, ...o.roles } } : {}),
        };
    }
    if (base.issuerNaming && override.issuerNaming) {
        out.issuerNaming = { ...base.issuerNaming, ...override.issuerNaming };
    }
    if (base.identity && override.identity) {
        out.identity = { ...base.identity, ...override.identity };
    }
    if (base.connect && override.connect) {
        out.connect = { ...base.connect, ...override.connect };
    }
    if (base.remoteConfig && override.remoteConfig) {
        out.remoteConfig = { ...base.remoteConfig, ...override.remoteConfig };
    }
    return out;
}
/**
 * Whether `config` enables enrollment (Rust
 * `AsterConfig::is_enrollment_enabled`): `enrollment.enabled` when set,
 * otherwise when an audience, fleet namespace, issuer delegation or
 * credential is configured. The root key alone does not enable it.
 * @group Enrollment
 */
export function isEnrollmentEnabled(config) {
    return loadNative().asterConfigIsEnrollmentEnabled(toNativeConfig(config));
}
/**
 * The deployment root public key (hex) from `rootPubkey` / `rootPubkeyFile`
 * (Rust `AsterConfig::resolve_root_pubkey`). Both are read and must agree; a
 * missing file falls back to `rootPubkey`; a malformed file throws.
 */
export function resolveRootPubkey(config) {
    return loadNative().asterConfigResolveRootPubkey(toNativeConfig(config)) ?? undefined;
}
/**
 * Load a `.aster-identity` credential file (Rust `AsterConfig::load_identity`).
 *
 * `path` defaults to `./.aster-identity`. Peer selection: `peerName` wins,
 * else the first peer with `role`, else the first peer. Returns `null` when
 * the file does not exist; a malformed file throws.
 */
export function loadIdentity(path, peerName, role) {
    const raw = loadNative().loadAsterIdentity(path, peerName, role);
    if (!raw)
        return null;
    const out = { path: raw.path };
    if (raw.secretKey)
        out.secretKey = raw.secretKey;
    if (raw.peer) {
        const p = raw.peer;
        const peer = {
            attributes: { ...p.attributes },
            publishedServices: (p.publishedServices ?? {}),
        };
        if (p.name != null)
            peer.name = p.name;
        if (p.role != null)
            peer.role = p.role;
        if (p.rootPubkey != null)
            peer.rootPubkey = p.rootPubkey;
        if (p.credentialType != null)
            peer.credentialType = p.credentialType;
        if (p.expiresAt != null)
            peer.expiresAt = p.expiresAt;
        if (p.endpointId != null)
            peer.endpointId = p.endpointId;
        if (p.signature != null)
            peer.signature = p.signature;
        out.peer = peer;
    }
    return out;
}
/**
 * Parse TOML text with the Rust `toml` crate into plain values. Used by the
 * frozen credential readers, which need the raw `[[peers]]` entries.
 * @internal
 */
export function parseToml(text) {
    return loadNative().parseToml(text);
}
/**
 * Producer tokens in a peer's published services: service name → entry, for
 * entries that carry a `producer_token`.
 */
export function getProducerTokens(peer) {
    const tokens = {};
    for (const [svcName, entry] of Object.entries(peer.publishedServices ?? {})) {
        if (entry && typeof entry === 'object' && entry.producer_token) {
            tokens[svcName] = entry;
        }
    }
    return tokens;
}
/** Print a resolved config (sensitive values masked). */
export function printConfig(config) {
    const mask = (v) => (v ? '****' : '<not set>');
    const root = keyHex(config.rootPubkey);
    console.log(`  [trust]`);
    console.log(`    root_pubkey             : ${root ? `${root.slice(0, 8)}...` : '<not set>'}`);
    console.log(`    enrollment_credential   : ${config.enrollmentCredentialFile ?? (config.enrollmentCredentialChain ? '<inline chain>' : '<not set>')}`);
    const e = config.enrollment ?? {};
    console.log(`  [enrollment]`);
    console.log(`    enabled                 : ${isEnrollmentEnabled(config)}`);
    console.log(`    audience                : ${e.audience ?? '<not set>'}`);
    console.log(`    fleet_namespace         : ${e.fleetNamespace ? `${e.fleetNamespace.slice(0, 8)}...` : '<not set>'}`);
    console.log(`    state_path              : ${e.statePath ?? '<default>'}`);
    console.log(`  [connect]`);
    console.log(`    endpoint_addr           : ${config.endpointAddr ?? '<not set>'}`);
    console.log(`  [network]`);
    console.log(`    secret_key              : ${mask(config.secretKey)}`);
    console.log(`    secret_key_file         : ${config.secretKeyFile ?? '<not set>'}`);
    console.log(`    relay_mode              : ${config.relayMode ?? '<default>'}`);
    console.log(`    bind_addr               : ${config.bindAddr ?? '<any>'}`);
    console.log(`  [storage]`);
    console.log(`    path                    : ${config.storagePath ?? '<in-memory>'}`);
    console.log(`  [logging]`);
    console.log(`    format                  : ${config.logFormat ?? 'text'}`);
    console.log(`    level                   : ${config.logLevel ?? 'info'}`);
    console.log(`  [health]`);
    console.log(`    port                    : ${config.healthPort || (config.healthEnabled ? 'ephemeral' : 'disabled')}`);
    console.log(`    host                    : ${config.healthHost ?? '127.0.0.1'}`);
}
//# sourceMappingURL=config.js.map