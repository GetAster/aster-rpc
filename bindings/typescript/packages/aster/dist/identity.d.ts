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
import type { IrohConnection } from '@aster-rpc/transport';
import type { NodeAttribute } from './interceptors/base.js';
import type { TrustedIssuer } from './config.js';
/** The call metadata entry carrying a user's JWT (the `onBehalfOf` call option). @group Gateway identity */
export declare const ON_BEHALF_OF_METADATA = "aster-on-behalf-of";
/** The role that lets a node forward users' identities. @group Gateway identity */
export declare const GATEWAY_ROLE = "aster.gateway";
/** The role `aster.ops.NodeConfig` requires. @group Gateway identity */
export declare const CONFIG_ADMIN_ROLE = "aster.config-admin";
/** The role a node needs to publish issuer keys into the fleet namespace. @group Gateway identity */
export declare const IDENTITY_PUBLISHER_ROLE = "aster.identity-publisher";
/** The credential attribute naming the roles a gateway may put in tokens it mints. @group Gateway identity */
export declare const ISSUABLE_ROLES_ATTRIBUTE = "aster.identity.issuable_roles";
/** `amr`: a passkey (WebAuthn) sign-in. @group Gateway identity */
export declare const AMR_WEBAUTHN = "webauthn";
/** `amr`: a password sign-in. @group Gateway identity */
export declare const AMR_PASSWORD = "pwd";
/** `amr`: an API key. @group Gateway identity */
export declare const AMR_API_KEY = "apikey";
/**
 * The token of an `Authorization: Bearer <token>` header value (Rust
 * `rpc::bearer_token`); `undefined` for any other scheme or an empty token.
 * @group Gateway identity
 */
export declare function bearerToken(authorization: string): string | undefined;
/**
 * An override of `[identity]` set through `aster.ops.NodeConfig`: only the
 * fields given override; `trustedIssuers` replaces the whole list. The
 * section that results is validated as a whole before anything is stored.
 * @group Gateway identity
 */
export interface IdentityOverride {
    acceptOnBehalfOf?: boolean;
    trustedIssuers?: TrustedIssuer[];
    edgeTokenMaxLifetimeSecs?: number;
    clockLeewaySecs?: number;
    maxKeySetAgeSecs?: number;
}
/**
 * `aster.ops.NodeConfig` `set`: replaces the node's whole record.
 * @group Gateway identity
 */
export interface NodeConfigSetRequest {
    /** `0` / unset: unconditional; otherwise refused with `ABORTED` unless the current generation equals it. */
    expectedGeneration?: number;
    name?: string;
    tags?: string[];
    /** Typed attributes; keys may not start with `aster.`. They never authorise. */
    attributes?: Record<string, NodeAttribute>;
    /** The `[identity]` override. */
    identity?: IdentityOverride;
    /** Other sections by name, as their JSON objects (a section that is not overridable is refused). */
    sections?: Record<string, Record<string, unknown>>;
}
/** One overridable setting's effective value and where it came from. @group Gateway identity */
export interface EffectiveSetting {
    /** `section.field`, e.g. `identity.accept_on_behalf_of`. */
    key: string;
    value: unknown;
    /** `default`, `file`, `env`, `code` or `override`. */
    source: string;
}
/** `aster.ops.NodeConfig` `get`. @group Gateway identity */
export interface NodeConfigView {
    nodeId: string;
    /** The stored record's generation; `0` when there has never been one. */
    generation: number;
    appliedGeneration: number;
    /** `set`, `clear`, or empty. */
    change: string;
    changedBy: string;
    changedAtMs: number;
    name: string;
    tags: string[];
    attributes: Record<string, NodeAttribute>;
    /** The section overrides in force, by section. */
    sections: Record<string, unknown>;
    ignoredSections: string[];
    settings: EffectiveSetting[];
    overridableSections: string[];
    lockedSections: string[];
}
/** A part of a record not (yet) in effect. @group Gateway identity */
export interface NodeConfigOutstanding {
    /** `record`, `properties` or a section name. */
    part: string;
    /** `pending`, `superseded`, `not-applied` or `not-in-effect`. */
    state: string;
    detail: string;
}
/** The answer of `set`, `clear` and `ack`: `complete` once the generation is stored and in effect. @group Gateway identity */
export interface NodeConfigAck {
    complete: boolean;
    generation: number;
    appliedGeneration: number;
    outstanding: NodeConfigOutstanding[];
}
/** Per-call options of {@link NodeConfigClient}. @group Gateway identity */
export interface NodeConfigCallOptions {
    /** Call deadline in milliseconds (0 / unset: none). */
    deadlineMs?: number;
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
export declare class NodeConfigClient {
    private readonly connection;
    constructor(connection: IrohConnection);
    private call;
    /** The record and every overridable setting's effective value and source. */
    get(opts?: NodeConfigCallOptions): Promise<NodeConfigView>;
    /** Replace the record; answers once the new generation is in effect. */
    set(request: NodeConfigSetRequest, opts?: NodeConfigCallOptions): Promise<NodeConfigAck>;
    /** Remove every override and property, reverting the node to its own configuration. */
    clear(expectedGeneration?: number, opts?: NodeConfigCallOptions): Promise<NodeConfigAck>;
    /** Is `generation` in effect? Waits up to `timeoutMs` (0: 10 s; at most 60 s). */
    ack(generation: number, timeoutMs?: number, opts?: NodeConfigCallOptions): Promise<NodeConfigAck>;
}
//# sourceMappingURL=identity.d.ts.map