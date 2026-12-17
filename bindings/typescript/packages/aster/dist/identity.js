/**
 * Gateway identity: calling Aster services on behalf of a user
 * (`_internal/docs/aster-rpc/web_gateway/261016_gateway-identity.md`). Everything runs in Rust
 * on the config-driven path; this module is the TypeScript surface:
 *
 * - server: `config.identity` / `config.remoteConfig`, and in handlers
 *   `ctx.actor`, `ctx.authMethods`, `ctx.requireAuthMethod(..)`,
 *   `ctx.onBehalfOf`, `ctx.nodeProperties`, `ctx.nodeAttribute(..)`;
 * - edge: a call's `onBehalfOf` option, `AsterClientWrapper.mintUserToken`,
 *   {@link bearerToken}, the publisher notices;
 * - admins: {@link NodeConfigClient} (`aster.ops.NodeConfig`).
 *
 * @module
 */
import { loadNative } from './native.js';
import { mapTransportError } from './transport/iroh.js';
/** The call metadata entry carrying a user's JWT (the `onBehalfOf` call option). @group Gateway identity */
export const ON_BEHALF_OF_METADATA = 'aster-on-behalf-of';
/** The role that lets a node forward users' identities. @group Gateway identity */
export const GATEWAY_ROLE = 'aster.gateway';
/** The role `aster.ops.NodeConfig` requires. @group Gateway identity */
export const CONFIG_ADMIN_ROLE = 'aster.config-admin';
/** The role a node needs to publish issuer keys into the fleet namespace. @group Gateway identity */
export const IDENTITY_PUBLISHER_ROLE = 'aster.identity-publisher';
/** The credential attribute naming the roles a gateway may put in tokens it mints. @group Gateway identity */
export const ISSUABLE_ROLES_ATTRIBUTE = 'aster.identity.issuable_roles';
/** `amr`: a passkey (WebAuthn) sign-in. @group Gateway identity */
export const AMR_WEBAUTHN = 'webauthn';
/** `amr`: a password sign-in. @group Gateway identity */
export const AMR_PASSWORD = 'pwd';
/** `amr`: an API key. @group Gateway identity */
export const AMR_API_KEY = 'apikey';
/**
 * The token of an `Authorization: Bearer <token>` header value (Rust
 * `rpc::bearer_token`); `undefined` for any other scheme or an empty token.
 * @group Gateway identity
 */
export function bearerToken(authorization) {
    return loadNative().bearerToken(authorization) ?? undefined;
}
function identityJson(o) {
    const out = {};
    if (o.acceptOnBehalfOf !== undefined)
        out.accept_on_behalf_of = o.acceptOnBehalfOf;
    if (o.trustedIssuers !== undefined) {
        out.trusted_issuers = o.trustedIssuers.map((t) => ({
            iss: t.iss,
            audiences: t.audiences,
            ...(t.rolesClaim !== undefined ? { roles_claim: t.rolesClaim } : {}),
            ...(t.roleMap !== undefined ? { role_map: t.roleMap } : {}),
            ...(t.maxTokenLifetimeSecs !== undefined ? { max_token_lifetime_secs: Number(t.maxTokenLifetimeSecs) } : {}),
            ...(t.callerBinding !== undefined ? { caller_binding: t.callerBinding } : {}),
        }));
    }
    if (o.edgeTokenMaxLifetimeSecs !== undefined)
        out.edge_token_max_lifetime_secs = o.edgeTokenMaxLifetimeSecs;
    if (o.clockLeewaySecs !== undefined)
        out.clock_leeway_secs = o.clockLeewaySecs;
    if (o.maxKeySetAgeSecs !== undefined)
        out.max_key_set_age_secs = o.maxKeySetAgeSecs;
    return out;
}
function ackOf(j) {
    return {
        complete: j.complete,
        generation: j.generation,
        appliedGeneration: j.applied_generation,
        outstanding: j.outstanding ?? [],
    };
}
function viewOf(j) {
    return {
        nodeId: j.node_id,
        generation: j.generation,
        appliedGeneration: j.applied_generation,
        change: j.change,
        changedBy: j.changed_by,
        changedAtMs: j.changed_at_ms,
        name: j.name,
        tags: j.tags,
        attributes: j.attributes,
        sections: j.sections,
        ignoredSections: j.ignored_sections,
        settings: j.settings,
        overridableSections: j.overridable_sections,
        lockedSections: j.locked_sections,
    };
}
/**
 * The `aster.ops.NodeConfig` admin client (Rust `NodeConfigClient`): reads
 * and changes a server's remote overrides over an `aster/1` connection. The
 * calling node needs `aster.config-admin` from its own Enrollment
 * credential; Gate 3 checks it on every method. Get one from
 * `AsterClientWrapper.nodeConfig()`.
 *
 * `set`, `clear` and `ack` answer only once the change is in effect.
 * @group Gateway identity
 */
export class NodeConfigClient {
    connection;
    constructor(connection) {
        this.connection = connection;
    }
    async call(method, request, opts) {
        const body = { ...request, ...(opts?.deadlineMs ? { deadline_ms: opts.deadlineMs } : {}) };
        try {
            return JSON.parse(await loadNative().nodeConfigCall(this.connection, method, JSON.stringify(body)));
        }
        catch (e) {
            throw mapTransportError(e);
        }
    }
    /** The record and every overridable setting's effective value and source. */
    async get(opts) {
        return viewOf(await this.call('get', {}, opts));
    }
    /** Replace the record; answers once the new generation is in effect. */
    async set(request, opts) {
        const sections = { ...request.sections };
        if (request.identity)
            sections.identity = identityJson(request.identity);
        return ackOf(await this.call('set', {
            expected_generation: request.expectedGeneration ?? 0,
            name: request.name ?? '',
            tags: request.tags ?? [],
            attributes: request.attributes ?? {},
            sections,
        }, opts));
    }
    /** Remove every override and property, reverting the node to its own configuration. */
    async clear(expectedGeneration = 0, opts) {
        return ackOf(await this.call('clear', { expected_generation: expectedGeneration }, opts));
    }
    /** Is `generation` in effect? Waits up to `timeoutMs` (0: 10 s; at most 60 s). */
    async ack(generation, timeoutMs = 0, opts) {
        return ackOf(await this.call('ack', { generation, timeout_ms: timeoutMs }, opts));
    }
}
//# sourceMappingURL=identity.js.map