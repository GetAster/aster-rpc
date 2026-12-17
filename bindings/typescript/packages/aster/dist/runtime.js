/**
 * High-level AsterServer and AsterClient wrappers.
 *
 * These provide one-liner setup for the common case, hiding the details of
 * endpoint creation, enrollment and transport wiring. Both run on the Rust
 * `AsterServer` / `AsterClient`: an `AsterConfig` whose `[enrollment]`
 * section is set admits only enrolled peers, and each peer's credential
 * roles are what `requires` checks (design:
 * `_internal/docs/aster-rpc/working_ideas/261012_aster-enrollment.md` §15).
 */
import { resolve as resolvePath } from 'node:path';
import { ServiceRegistry, getServiceInfo } from './service.js';
import { LocalTransport } from './transport/local.js';
import { createClient, mergeCallOptions } from './client.js';
import { AsterConfig, loadIdentity, mergeConfig, toNativeConfig } from './config.js';
import { Node } from './node.js';
import { createLogger } from './logging.js';
import { ensureObservability } from './observability.js';
import { DEFAULT_BACKOFF, RpcPattern, RpcScope } from './types.js';
import { createXlangCodec, getXlangForyAndType } from './xlang.js';
import { RpcServer } from './dispatch.js';
import { HeldResources } from './held.js';
import { NodeConfigClient } from './identity.js';
import { buildTypeGraph, canonicalXlangBytes, contractIdFromContract, fromServiceInfo } from './contract/identity.js';
import { getGeneratedMethodFields, getWireShape, registerGenerated } from './generated.js';
import { IrohTransport, setOnBehalfOfNotice } from './transport/iroh.js';
import { StatusCode, RpcError } from './status.js';
import { loadNative, tryLoadNative } from './native.js';
// ── Constants ────────────────────────────────────────────────────────────────
/**
 * The `aster.ops.NodeInfo` attribute an `AsterServer` announces its contract
 * registry in (the registry doc's namespace id, 64 hex). Clients read it
 * after connecting to discover services for `proxy()` and generated clients.
 */
export const REGISTRY_NAMESPACE_ATTRIBUTE = 'aster.registry_namespace';
// ── AsterServer ──────────────────────────────────────────────────────────────
/** Well-known filename emitted by `npx aster-gen`. */
const GENERATED_FILENAME = 'aster-rpc.generated.ts';
/**
 * Wait up to `timeoutMs` for a completed sync round or for an entry under
 * `prefix`; resolves whether either happened.
 *
 * A failed round (refused, aborted, or an unreachable peer) also ends with
 * `sync_finished`, with `syncOk` false. It counts as no news: waiting
 * continues until the deadline, checking for entries while events are quiet.
 *
 * @internal
 */
/** How long `listServices()` waits for synced manifest values to download. */
const MANIFEST_CONTENT_WAIT_MS = 6000;
/**
 * The values of `hashes`, waiting up to `timeoutMs` for any not yet complete
 * locally. A value still missing at the deadline is `null` at its index.
 */
export async function readWhenComplete(doc, hashes, timeoutMs) {
    const deadline = Date.now() + timeoutMs;
    for (;;) {
        const values = (await doc.readEntryContentsIfComplete(hashes)).map((v) => v ?? null);
        if (values.every((v) => v) || Date.now() >= deadline)
            return values;
        // Downloads complete in milliseconds on a live connection; poll briefly.
        await new Promise((r) => setTimeout(r, 25));
    }
}
export async function waitForInitialSync(doc, events, timeoutMs, prefix = 'contracts/') {
    const hasEntries = async () => {
        try {
            return (await doc.queryKeyPrefix(prefix)).length > 0;
        }
        catch {
            return false;
        }
    };
    const deadline = Date.now() + timeoutMs;
    // One receive stays outstanding across quiet intervals, so an event that
    // lands after a timeout is not lost to an abandoned receive.
    let pending = null;
    const QUIET = Symbol('quiet');
    while (Date.now() < deadline) {
        pending ??= events.recv();
        const waitMs = Math.min(deadline - Date.now(), 1000);
        let timer;
        const ev = await Promise.race([
            pending,
            new Promise((r) => { timer = setTimeout(() => r(QUIET), waitMs); }),
        ]).finally(() => clearTimeout(timer));
        if (ev === QUIET) {
            if (await hasEntries())
                return true;
            continue;
        }
        pending = null;
        // The subscription ended; nothing more will arrive.
        if (ev === null)
            return hasEntries();
        if (ev.kind === 'sync_finished' && ev.syncOk) {
            await new Promise((r) => setTimeout(r, 100));
            return true;
        }
    }
    return hasEntries();
}
/**
 * High-level Aster RPC server.
 *
 * Starts the Rust `AsterServer` from the resolved {@link AsterConfig},
 * serves the registered services on it, publishes their contracts and prints
 * a startup banner.
 *
 * Without enrollment configured the server is open: any peer may call any
 * method without `requires`. With enrollment configured (`config.enrollment`
 * / `ASTER_ENROLLMENT_*` and the `[trust]` root and credential), only peers
 * holding a credential from the root connect, and each peer's credential
 * roles are what `requires` is checked against, on every call. A
 * misconfiguration fails `start()` with an error naming the setting.
 *
 * @example
 * ```ts
 * // Run `npx aster-gen` first — start() auto-imports aster-rpc.generated.js
 * const server = new AsterServer({
 *   services: [new MissionControl()],
 * });
 * await server.start();
 * console.log(server.address);
 * await server.serve();
 * ```
 *
 * @group Server and Client
 */
export class AsterServer {
    registry;
    config;
    logger;
    _health = null;
    _node = null;
    _rpcServer = null;
    _running = false;
    _closed = false;
    _userInterceptors = [];
    _builtinTopology = false;
    _topologyRequires;
    _pendingServices = [];
    _explicitGenerated;
    _signalHandlers = [];
    _starting;
    _closing;
    _serviceSummaries = [];
    _registryNamespace = '';
    _servePromise = null;
    _acceptOnBehalfOf;
    _responseBufferBytes;
    _auditOutbox;
    _expose;
    _codec = null;
    constructor(opts) {
        // Rust loaders (ASTER_* env); fields set in code win.
        this.config = mergeConfig(AsterConfig.fromEnv(), opts.config);
        if (opts.identity) {
            this.config.identityFile = opts.identity;
        }
        this.logger = createLogger({
            format: this.config.logFormat,
            level: this.config.logLevel,
            mask: this.config.logMask,
        });
        this.registry = new ServiceRegistry();
        this._userInterceptors = opts.interceptors ?? [];
        this._builtinTopology = opts.builtinTopology ?? false;
        this._topologyRequires = opts.topologyRequires;
        this._acceptOnBehalfOf = opts.acceptOnBehalfOf;
        this._responseBufferBytes = opts.responseBufferBytes;
        this._auditOutbox = opts.auditOutbox;
        if (opts.expose && (!opts.expose.alpn || opts.expose.alpn === 'aster/1')) {
            throw new Error('expose: the ALPN must be a non-RPC ALPN');
        }
        this._expose = opts.expose;
        this._pendingServices = opts.services;
        this._explicitGenerated = opts.generated;
    }
    /** Serve the registered services through authenticated HTTPS/WebTransport. */
    async startHttp(options, authenticate) {
        if (this._closed)
            throw new Error('server is closed');
        await this.start();
        if (this._closed || !this._rpcServer)
            throw new Error('server is closed');
        return this._rpcServer.startHttp(options, authenticate);
    }
    /**
     * Explicit anonymous HTTPS/WebTransport; no callback is required or inferred.
     *
     * An HTTP caller has no enrollment identity: it never gets enrollment
     * roles, and methods without `requires` stay open to it. Serve
     * enrollment-gated services over Iroh only.
     */
    async startPublicHttp(options) {
        if (this._closed)
            throw new Error('server is closed');
        await this.start();
        if (this._closed || !this._rpcServer)
            throw new Error('server is closed');
        return this._rpcServer.startPublicHttp(options);
    }
    /**
     * Whether the configuration installed Enrollment: only enrolled peers
     * connect, and `requires` reads each peer's credential roles. `false`
     * before `start()`.
     */
    get enrolled() {
        return this._native?.enrolled ?? false;
    }
    /**
     * The attributes `requires` sees for `peer` (hex node id) right now: its
     * credential roles (`aster.role`) and claim attributes when enrolled.
     */
    peerAttributes(peer) {
        return { ...(this._native?.peerAttributes(peer) ?? {}) };
    }
    /**
     * Narrow an enrolled peer's roles at runtime. The credential sets the
     * maximum; runtime settings can only restrict. From the peer's next call
     * (calls in flight finish) its effective roles are its credential roles
     * intersected with `roles`: a role the credential lacks is never granted,
     * and `[]` leaves it none. Replaces an earlier restriction, survives
     * renewals of the same credential subject, and ends with the peer's
     * enrollment session (revocation, eviction, expiry). Throws when `peer`
     * (hex node id) has no live enrollment session.
     */
    restrictPeerRoles(peer, roles) {
        if (!this._native)
            throw new Error('server is not serving');
        this._native.restrictPeerRoles(peer, [...roles]);
    }
    /**
     * Remove `peer`'s role restriction; its credential roles apply again from
     * its next call. Returns whether one was set.
     */
    clearPeerRestriction(peer) {
        if (!this._native)
            throw new Error('server is not serving');
        return this._native.clearPeerRestriction(peer);
    }
    /**
     * This node's `aster.ops.NodeConfig` properties (name, tags, typed
     * attributes) as handlers see them (`ctx.nodeProperties`). They describe
     * the node and never authorise anything. Empty before `start()` or with
     * NodeConfig off.
     */
    nodeProperties() {
        return this._rpcServer?.nodeProperties() ?? { generation: 0, name: '', tags: [], attributes: {} };
    }
    get _native() {
        return this._rpcServer?.dispatchServer ?? null;
    }
    /** The native server while serving. @internal */
    get dispatchServer() {
        return this._native;
    }
    _requireNative() {
        const native = this._native;
        if (!native)
            throw new Error('server is not serving');
        return native;
    }
    /**
     * What this server holds (Rust `AsterServer::held_resources`). The first
     * call turns the holder check on: a call carrying `aster.lease.resource`
     * for a resource the table does not show as held (at the call's
     * `aster.lease.epoch` or newer) is refused before dispatch with
     * `FAILED_PRECONDITION` and `aster.lease.not_holder`, so the client asks
     * its authority again. `set` / `remove` / `get` edit it; `track(lease)`
     * follows a grantor lease and `trackCoordination(lease)` a coordination
     * lease until they end. A handler that finds it no longer holds a
     * resource throws `notHolder(resource, heldEpoch)`. Routing is an optimisation: the
     * lease's fence still guards every protected write.
     */
    heldResources() {
        return new HeldResources(this._requireNative().heldResources());
    }
    /**
     * This server's outbound channel (Rust `AsterServer::channel`): calls
     * pick a node by peer selection under the config's live `connect`, and
     * follow an `aster.ops.NodeConfig` override without a restart. Pass it
     * wherever a client takes a transport, e.g.
     * `createClient(Inventory, await server.channel())`. Candidates are
     * admitted through this server's Enrollment; this node is never one.
     * Every channel shares candidates, pooled connections and breakers.
     */
    async channel() {
        const native = this._requireNative();
        return IrohTransport.forChannel(await native.channel(), this._codec ?? createXlangCodec());
    }
    /**
     * What {@link channel}'s selection would do for `service` (a name or a
     * `@Service` class): every candidate and why it is or is not eligible.
     * Calls nothing. The text holds node ids: log it locally, never return it
     * to a caller.
     */
    async explainSelection(service) {
        const name = typeof service === 'string' ? service : getServiceInfo(service)?.name;
        if (!name)
            throw new TypeError('explainSelection: pass a service name or a @Service class');
        return this._requireNative().explainSelection(name);
    }
    /**
     * Issue an enrollment credential with a route name (Rust
     * `Issuer::issue_named`), on a server whose issuer runs
     * `issuerNaming` (`[enrollment.issuer.naming]`): `options.name` when
     * given, else the name `subject` (64-hex node id) already holds, else a
     * fresh one. Rejects without an issuer or route names, or for a refused
     * name (invalid, reserved, taken). Claims must not carry
     * `aster.route.name`: the allocator signs it.
     */
    async issueNamed(subject, options) {
        return this._requireNative().issueNamed(subject, options ?? null);
    }
    /**
     * Create an invite from the profile `name` (`enrollment.invites`; Rust
     * `AsterServer::invite`). The `aster1…` ticket is a secret until the
     * invite is used up or expires; a node configured with it
     * (`enrollment.invite`) or a client given it as the address redeems it
     * with this server's issuer. Rejects for an unknown profile, without an
     * issuer, or for claims beyond the issuer's delegation.
     */
    async invite(name) {
        return this._requireNative().invite(name);
    }
    /**
     * The issuer's route names (`issuerNaming`): `current`, `rename`,
     * `rebind`, `revoke`, `remove` and `records`; `null` without route names.
     */
    get routeNames() {
        return this._native?.routeNames() ?? null;
    }
    /**
     * Start the node and prepare for serving. Idempotent.
     *
     * On first call, auto-imports `aster-rpc.generated.js` from the
     * working directory (unless `generated` was passed explicitly),
     * registers the generated metadata, then registers all services.
     */
    start() {
        if (this._closed)
            return Promise.reject(new Error('server is closed'));
        if (this._starting)
            return this._starting;
        if (this._node)
            return Promise.resolve();
        this._starting = this._start().finally(() => { this._starting = undefined; });
        return this._starting;
    }
    async _start() {
        if (this._node)
            return;
        if (this._builtinTopology && !this.config.enableMonitoring) {
            throw new Error('builtinTopology requires monitoring');
        }
        // ── Register generated metadata + services ──────────────────────
        // Create the xlang codec early so BUILD_ALL_TYPES (if present in the
        // generated file) can register all @WireType classes before we build
        // the RpcServer. Reuse the same codec instance for RpcServer.
        let xlangCodec;
        if (this._pendingServices.length > 0) {
            const { fory, Type } = getXlangForyAndType();
            xlangCodec = createXlangCodec(fory, Type);
            if (this._explicitGenerated) {
                // Explicit generated: caller provided the object directly. Pass the
                // codec so Fory types can be registered if buildAllTypes is present.
                registerGenerated({
                    ...this._explicitGenerated,
                    codec: xlangCodec,
                    buildAllTypes: this._explicitGenerated.buildAllTypes,
                    fory,
                    Type,
                });
            }
            else {
                try {
                    const resolved = await import(
                    /* webpackIgnore: true */
                    resolvePath(process.cwd(), GENERATED_FILENAME));
                    if (resolved.SERVICES && resolved.WIRE_TYPES) {
                        registerGenerated({
                            SERVICES: resolved.SERVICES,
                            WIRE_TYPES: resolved.WIRE_TYPES,
                            codec: xlangCodec,
                            buildAllTypes: resolved.BUILD_ALL_TYPES,
                            fory,
                            Type,
                        });
                    }
                }
                catch (err) {
                    this.logger.warn(`[aster] ${GENERATED_FILENAME} not found in working directory. ` +
                        `The runtime will fall back to reflection for type metadata, which ` +
                        `cannot handle empty arrays, nullable nested types, or non-default-constructible ` +
                        `classes. Run 'npx aster-gen' to generate it.`);
                }
            }
            for (const svc of this._pendingServices) {
                this.registry.register(svc);
            }
            this._pendingServices = [];
        }
        // Load native addon
        const native = loadNative();
        // Initialize contract identity binding (needed for _publishContracts)
        const { setNativeContract } = await import('./contract/identity.js');
        setNativeContract(native);
        const { setNativeTrustConfigPrimitives } = await import('./trust/config-primitives.js');
        setNativeTrustConfigPrimitives(native);
        const config = {
            ...this.config,
            // The health listener is started below on the node, after the
            // contracts are published (`server.health`).
            healthEnabled: false,
            healthPort: 0,
        };
        // Serve through the Rust `AsterServer` (Rust owns accept, Gate 0,
        // routing, sessions, Gate 3, deadlines). With `[enrollment]` configured
        // it validates the whole section before the node starts, installs
        // Enrollment (which owns Gate 0), serves the enrollment handshake and a
        // configured issuer, and feeds Gate 3 each peer's credential roles.
        // Observability starts from the environment unless the application
        // called `initObservability()` first (design Q2).
        await ensureObservability();
        const rpcServer = new RpcServer({
            registry: this.registry,
            builtinTopology: this._builtinTopology,
            topologyRequires: this._topologyRequires,
            acceptOnBehalfOf: this._acceptOnBehalfOf,
            responseBufferBytes: this._responseBufferBytes,
            auditOutbox: this._auditOutbox,
            expose: this._expose,
            codec: (this._codec = xlangCodec ?? createXlangCodec()),
            interceptors: [...this._userInterceptors],
            logger: this.logger,
            peerAttributes: (peer) => {
                const m = this._native?.peerAttributes(peer);
                return m && Object.keys(m).length ? { ...m } : undefined;
            },
        });
        await rpcServer.startWithConfig(config);
        this._rpcServer = rpcServer;
        const nativeNode = rpcServer.dispatchServer?.node();
        if (!nativeNode)
            throw new Error('AsterServer: the native server has no node');
        this._node = Node.fromNative(nativeNode);
        const nodeId = this._node.id;
        const rpcAddr = Buffer.from(nodeId).toString('base64');
        this._serviceSummaries = [];
        for (const info of this.registry.getAllServices()) {
            this._serviceSummaries.push({
                name: info.name,
                version: info.version,
                contractId: '',
                pattern: info.scoped ?? 'shared',
                methods: Object.keys(info.methods),
                channels: { rpc: rpcAddr },
                // TS binding speaks XLANG (Fory) by default.
                serializationModes: ['xlang'],
            });
        }
        // Publish contracts to the registry doc (non-fatal on failure) and
        // announce it in `aster.ops.NodeInfo`, where clients discover it.
        await this._publishContracts();
        if (this._registryNamespace) {
            this._native?.setNodeAttribute(REGISTRY_NAMESPACE_ATTRIBUTE, this._registryNamespace);
        }
        await this._startHealth();
        this._running = true;
        this._printBanner();
        // Always log startup info (visible even when stderr is not a TTY)
        const serviceNames = this._serviceSummaries.map(s => s.name).join(', ');
        this.logger.info(`server starting runtime=typescript services=[${serviceNames}] mode=${this.enrolled ? 'enrollment' : 'open'}`);
    }
    /**
     * Create a registry doc and publish each service's contract.
     *
     * After publication, `_registryNamespace` is set to the 64-char hex
     * namespace ID, which `start()` announces in `aster.ops.NodeInfo`.
     *
     * Non-fatal: if publication fails, the server still works — consumers
     * just won't get rich contract metadata.
     */
    async _publishContracts() {
        try {
            const dc = this._node.docs();
            const bc = this._node.blobs();
            // Step 1: Create registry doc and author
            const registryDoc = await dc.create();
            const authorId = await dc.createAuthor();
            // Step 2-10: For each service, build contract and publish
            for (const info of this.registry.getAllServices()) {
                // Build ServiceContract from service info
                const contract = fromServiceInfo(info);
                const contractId = contractIdFromContract(contract);
                // Build manifest with method field descriptors
                const manifest = this._buildManifest(info, contractId);
                const canonicalBytes = canonicalXlangBytes(contract);
                // Collect canonical TypeDef bytes for every wire type reachable
                // from this service's methods. Emitted as `types/{hash}.bin`
                // entries per spec §11.4 so cross-language dynamic clients can
                // walk the canonical type graph without re-running a scanner.
                const typeDefs = this._collectReachableTypeDefs(info);
                // Build collection and upload to blob store
                const { buildCollection: build } = await import('./contract/publication.js');
                const entries = build(manifest, canonicalBytes, typeDefs);
                const collectionHash = await bc.addCollection(entries.map(([name, data]) => [name, Buffer.from(data)]));
                const ticket = bc.createCollectionTicket(collectionHash);
                // Write ArtifactRef to registry doc
                const { contractKey, manifestKey, versionKey } = await import('./registry/keys.js');
                const artifactRef = {
                    contract_id: contractId,
                    collection_hash: collectionHash,
                    ticket,
                    published_by: authorId,
                    published_at_epoch_ms: Date.now(),
                    collection_format: 'index',
                };
                const encoder = new TextEncoder();
                await registryDoc.setBytes(authorId, contractKey(contractId), Buffer.from(encoder.encode(JSON.stringify(artifactRef))));
                // Write manifest shortcut (avoids blob download round-trip)
                const { manifestToJson } = await import('./contract/manifest.js');
                await registryDoc.setBytes(authorId, manifestKey(contractId), Buffer.from(encoder.encode(manifestToJson(manifest))));
                // Write version pointer
                await registryDoc.setBytes(authorId, versionKey(info.name, info.version), Buffer.from(encoder.encode(contractId)));
                // Update service summary with contract ID
                const summary = this._serviceSummaries.find(s => s.name === info.name);
                if (summary)
                    summary.contractId = contractId;
                this.logger.debug(`published contract ${contractId.slice(0, 12)} for ${info.name} v${info.version}`);
            }
            // Share registry doc (read-only) and store namespace ID
            await registryDoc.shareWithAddr('read');
            this._registryNamespace = registryDoc.docId();
            this.logger.info(`registry doc ready — namespace=${this._registryNamespace.slice(0, 16)}… ` +
                `services=${this.registry.getAllServices().length}`);
        }
        catch (err) {
            // Non-fatal: server still works, but cross-language peers will see
            // empty method tables. Log loudly so this isn't silently swallowed --
            // every cross-language interop test depends on this code path.
            const msg = err instanceof Error ? `${err.message}\n${err.stack ?? ''}` : String(err);
            this.logger.error(`contract publication failed (non-fatal): cross-language clients ` +
                `will see empty method tables. Cause: ${msg}`);
        }
    }
    /**
     * Walk every wire type reachable from this service's methods
     * (request + response types, transitively through nested `@WireType`
     * fields) and collect their canonical TypeDef bytes keyed by
     * hex-encoded type hash. The scanner (`aster-gen`) stamps both
     * `typeHashHex` and `typeDefBytes` on each WireTypeShape; if either
     * is missing on a type we simply skip it — the publisher falls back
     * to emitting a manifest-only collection, which is still spec-valid
     * but limits cross-language dynamic clients to the flat manifest
     * view.
     */
    _collectReachableTypeDefs(info) {
        const typeDefs = new Map();
        const roots = [];
        for (const [, m] of info.methods) {
            if (m.requestType)
                roots.push(m.requestType);
            if (m.responseType)
                roots.push(m.responseType);
        }
        const reachable = buildTypeGraph(roots);
        // eslint-disable-next-line no-console
        console.error(`[ASTER-DEBUG-SRV] collect ${info.name}: roots=${roots.length} reachable=${reachable.length}`);
        for (const cls of reachable) {
            const shape = getWireShape(cls);
            if (!shape?.typeHashHex || !shape?.typeDefBytes)
                continue;
            typeDefs.set(shape.typeHashHex, shape.typeDefBytes);
        }
        // eslint-disable-next-line no-console
        console.error(`[ASTER-DEBUG-SRV] collect ${info.name}: ${typeDefs.size} typeDefs`);
        return typeDefs;
    }
    /**
     * Build a ContractManifest from a ServiceInfo with field-level detail.
     */
    _buildManifest(info, contractId) {
        const WIRE_TYPE_KEY = Symbol.for('aster.wire_type');
        const methods = [];
        // Once-per-service-per-method-per-kind dedupe for the fallback
        // warning so server startup doesn't spam logs. Reset each build
        // since _buildManifest runs once per registered service per
        // process.
        const warnedFallback = new Set();
        /**
         * Extract a field list by instantiating a constructor and reading keys.
         * TODO(aster-gen): this is the runtime fallback. The preferred path is
         * `getGeneratedMethodFields(service, version, method)` which reads the
         * list built at scan time by `bunx aster-gen`. Remove this helper once
         * every consumer runs the scanner. Tracked in
         * `_internal/docs/aster-rpc/_archive/ffi_spec/260414_ts-buildtime-audit.md`.
         */
        const extractFields = (Ctor) => {
            if (!Ctor || typeof Ctor !== 'function')
                return [];
            try {
                const inst = new Ctor();
                const out = [];
                for (const key of Object.keys(inst)) {
                    const val = inst[key];
                    let fieldType = 'str';
                    if (typeof val === 'number')
                        fieldType = Number.isInteger(val) ? 'int' : 'float';
                    else if (typeof val === 'boolean')
                        fieldType = 'bool';
                    else if (Array.isArray(val))
                        fieldType = 'list';
                    else if (val && typeof val === 'object')
                        fieldType = 'dict';
                    // Capture the field default so cross-language codegen can emit
                    // it. JSON-safe primitives only -- nested objects round-trip via
                    // JSON.stringify which would lose Date/Map/Set semantics.
                    let defaultValue = undefined;
                    if (val === null ||
                        typeof val === 'string' ||
                        typeof val === 'number' ||
                        typeof val === 'boolean') {
                        defaultValue = val;
                    }
                    else if (Array.isArray(val)) {
                        defaultValue = [];
                    }
                    else if (val && typeof val === 'object') {
                        defaultValue = {};
                    }
                    out.push({
                        name: key,
                        type: fieldType,
                        required: val === '' || val === 0 || val === false,
                        default: defaultValue,
                    });
                }
                return out;
            }
            catch {
                return [];
            }
        };
        const wireTagOf = (Ctor) => {
            if (!Ctor || typeof Ctor !== 'function')
                return undefined;
            return Ctor[WIRE_TYPE_KEY];
        };
        const displayNameOf = (Ctor) => {
            if (!Ctor || typeof Ctor !== 'function')
                return '';
            return Ctor.name ?? '';
        };
        for (const [methodName, mi] of info.methods.entries()) {
            // RpcPattern is a string enum -- 'unary' / 'server_stream' /
            // 'client_stream' / 'bidi_stream'. The previous integer comparison
            // (mi.pattern === 1, etc.) silently fell through to 'unary' for
            // every method, so the published manifest mislabeled @ServerStream
            // and @BidiStream as unary. The server still dispatched correctly
            // from the in-memory MethodInfo, but any client that consumed the
            // manifest -- including the shell and `aster contract gen-client` --
            // would call them as unary and crash on the second response frame.
            const patternStr = mi.pattern === RpcPattern.SERVER_STREAM ? 'server_stream' :
                mi.pattern === RpcPattern.CLIENT_STREAM ? 'client_stream' :
                    mi.pattern === RpcPattern.BIDI_STREAM ? 'bidi_stream' : 'unary';
            const reqType = mi.requestType;
            const respType = mi.responseType;
            // TypeScript erases parameter types at runtime, so the only way to
            // know what request/response classes a method takes is for the user
            // to pass them explicitly via @Rpc({ request: T, response: U }).
            // When a method is decorated as `@Rpc()` (or any options object that
            // doesn't include `request:` / `response:`), the published manifest
            // has empty fields and broken wire tags -- which silently breaks
            // gen-client for cross-language consumers and breaks the shell's
            // method discovery for native consumers. Warn loudly at server start
            // so the failure mode is visible without making the decorator
            // hard-fail (which would break unit tests of decorator metadata
            // collection that don't actually go through the manifest publish
            // path).
            if (!reqType || !respType) {
                const decoratorByPattern = {
                    unary: 'Rpc',
                    server_stream: 'ServerStream',
                    client_stream: 'ClientStream',
                    bidi_stream: 'BidiStream',
                };
                const decorator = decoratorByPattern[patternStr] ?? 'Rpc';
                const missing = [];
                if (!reqType)
                    missing.push('request');
                if (!respType)
                    missing.push('response');
                this.logger.warn(`${info.name}.${methodName}: @${decorator} is missing ` +
                    `${missing.join(' and ')} type(s). The published manifest will ` +
                    `have empty fields, which breaks cross-language gen-client and ` +
                    `the shell's method discovery. Pass the constructors explicitly: ` +
                    `@${decorator}({ request: SomeRequest, response: SomeResponse })`);
            }
            // Prefer pre-derived manifest fields from the generated file
            // (`bunx aster-gen` output, stashed by `registerGenerated`).
            // Falls back to runtime `extractFields` with a warn-once log so
            // server operators notice when the scanner hasn't been wired in.
            const generatedFields = getGeneratedMethodFields(info.name, info.version, methodName);
            let reqFields;
            let resFields;
            if (generatedFields) {
                reqFields = [...generatedFields.requestFields];
                resFields = [...generatedFields.responseFields];
            }
            else {
                const key = `${info.name}/${info.version}/${methodName}`;
                if (!warnedFallback.has(key)) {
                    warnedFallback.add(key);
                    this.logger.warn(`[aster] ${info.name}.${methodName}: manifest fields built via runtime reflection. ` +
                        `Run 'npx aster-gen' to use AST-derived fields — ` +
                        `handles empty arrays, nullable nested types, and non-default-constructible classes.`);
                }
                reqFields = extractFields(reqType);
                resFields = extractFields(respType);
            }
            methods.push({
                name: methodName,
                pattern: patternStr,
                // requestType / responseType carry the human-readable display name
                // for the codegen (matches Python manifest layout). The wire tag
                // travels separately so codegen can register the type with Fory.
                requestType: displayNameOf(reqType),
                responseType: displayNameOf(respType),
                requestWireTag: wireTagOf(reqType),
                responseWireTag: wireTagOf(respType),
                timeout: mi.timeout ?? 0,
                idempotent: mi.idempotent ?? false,
                fields: reqFields,
                responseFields: resFields,
            });
        }
        return {
            service: info.name,
            version: info.version,
            contractId,
            canonicalEncoding: 'fory-xlang/0.15',
            typeCount: 0,
            typeHashes: [],
            methodCount: methods.length,
            methods,
            // The TypeScript binding speaks Fory XLANG on the wire.
            serializationModes: ['xlang'],
            scoped: (info.scoped === RpcScope.SESSION || info.scoped === 'stream') ? RpcScope.SESSION : RpcScope.SHARED,
            deprecated: false,
        };
    }
    /**
     * Start accepting connections. Blocks until close() is called.
     */
    async serve() {
        if (!this._node || !this._rpcServer) {
            throw new Error('AsterServer.serve() called before start()');
        }
        // Install signal handlers for graceful shutdown
        this._installSignalHandlers();
        // Rust serves from start(); this resolves once close() stops it.
        this._servePromise = this._rpcServer.waitUntilStopped();
        try {
            await this._servePromise;
        }
        catch (e) {
            if (!this._closed)
                throw e;
        }
    }
    /**
     * Gracefully drain, then close (Rust `AsterServer::drain`): readiness
     * flips to not-ready, new connections and calls are refused (clients see
     * {@link RpcError.isDraining}), idle connections close, in-flight calls and
     * calls on live sessions get up to `graceMs` to finish, and what still runs
     * at the deadline is cancelled. Resolves with what the drain did once the
     * server is closed.
     *
     * ```ts
     * process.once('SIGTERM', async () => {
     *   const report = await server.drain(30_000);
     *   console.log(`completed ${report.callsCompleted}, cancelled ${report.callsCancelled}`);
     * });
     * ```
     */
    async drain(graceMs) {
        if (!Number.isFinite(graceMs) || graceMs < 0)
            throw new RangeError('graceMs must be a non-negative number');
        await this._starting?.catch(() => { });
        if (this._closed || !this._rpcServer)
            throw new Error('server is not serving');
        this._health?.setReady(false);
        try {
            return await this._rpcServer.drain(graceMs);
        }
        finally {
            await this.close();
        }
    }
    /** Whether {@link drain} has started. */
    get isDraining() {
        return this._rpcServer?.isDraining ?? false;
    }
    /**
     * The peers connected now and a stream of every connect and disconnect
     * after them, taken together so a peer connecting during the call is in the
     * snapshot or in the stream, never both and never neither (Rust
     * `AsterServer::peer_events`).
     *
     * Events are per peer: `connected` on a peer's first admitted `aster/1`
     * connection (past the node's gates, so a peer enrollment or a drain
     * refuses never appears), `disconnected` (with a `reason`) when its last
     * one ends. Whether the peer serves what you need is answered by reading
     * its `aster.services` NodeInfo attribute on `connected`. A consumer that
     * falls behind the bounded queue gets `lagged`; its recovery is to call
     * this again. Close `events` when done.
     *
     * ```ts
     * const { snapshot, events } = await server.peerEvents();
     * for await (const ev of events) {
     *   if (ev.kind === 'connected') console.log('peer up', ev.peer);
     * }
     * ```
     */
    async peerEvents() {
        await this._starting?.catch(() => { });
        if (this._closed || !this._rpcServer)
            throw new Error('server is not serving');
        return this._rpcServer.peerEvents();
    }
    /**
     * Stop accepting connections and close the node.
     */
    close() {
        if (this._closing)
            return this._closing;
        this._closed = true;
        this._closing = this._close();
        return this._closing;
    }
    async _close() {
        // A lazy start may still be publishing its node/server. Wait for it before taking ownership
        // of cleanup, so a listener request racing close cannot leave a late node behind.
        await this._starting?.catch(() => { });
        this._running = false;
        // Remove signal handlers
        for (const cleanup of this._signalHandlers)
            cleanup();
        this._signalHandlers = [];
        await this._health?.stop();
        this._health = null;
        // The Rust `AsterServer` owns the node: closing it stops renewal and
        // Enrollment and shuts the node down.
        if (this._rpcServer) {
            await this._rpcServer.close();
        }
        this.logger.info('AsterServer stopped');
    }
    /**
     * The `/healthz` `/readyz` `/metrics` listener (Rust), when the config
     * enables it (`healthPort`, `healthEnabled`; `ASTER_HEALTH_*`). Use it to
     * add readiness checks: `server.health?.check('db').set(true)`.
     */
    get health() {
        return this._health;
    }
    async _startHealth() {
        const c = this.config;
        if (!(c.healthEnabled ?? (c.healthPort ?? 0) !== 0))
            return;
        if (!this._node)
            return;
        const health = await this._node.startHealth({ host: c.healthHost, port: c.healthPort ?? 0 });
        health.setServices(this._serviceSummaries.length);
        health.setReady(true);
        this._health = health;
    }
    /** The aster1... connection address for clients. */
    get address() {
        if (!this._node)
            throw new Error('Server not started');
        try {
            const native = tryLoadNative();
            if (native) {
                // Carry the direct addresses: a ticket with none is only dialable via
                // relay/discovery, so a relay-less (LAN / loopback) client hangs.
                const info = {
                    endpointId: this._node.id,
                    relayAddr: undefined,
                    directAddrs: this._node.directAddresses(),
                };
                return native.asterTicketToString(info);
            }
        }
        catch { /* fallback */ }
        return this._node.id;
    }
    /** Hex endpoint ID of this server's node. */
    get endpointId() {
        if (!this._node)
            throw new Error('Server not started');
        return this._node.id;
    }
    /** The node this server runs on (blobs, docs, gossip). `close()` the server, not the node. */
    get node() {
        if (!this._node)
            throw new Error('Server not started');
        return this._node;
    }
    /** Whether the server is running. */
    get running() { return this._running; }
    /** List of services hosted by this server. */
    get services() { return [...this._serviceSummaries]; }
    /** Registry doc namespace the server's contracts are published in (after start). */
    get registryNamespace() { return this._registryNamespace || undefined; }
    /** Create a local in-process transport for testing. */
    localTransport() {
        return new LocalTransport(this.registry);
    }
    // ── Signal handling ─────────────────────────────────────────────────────
    _installSignalHandlers() {
        if (typeof process === 'undefined')
            return;
        const shutdown = async () => {
            this.logger.info('Server shutting down...');
            await this.close();
        };
        const handler = () => { shutdown(); };
        process.on('SIGTERM', handler);
        process.on('SIGINT', handler);
        this._signalHandlers.push(() => { process.off('SIGTERM', handler); }, () => { process.off('SIGINT', handler); });
    }
    // ── Banner ──────────────────────────────────────────────────────────────
    _printBanner() {
        if (typeof process !== 'undefined' && !process.stderr?.isTTY)
            return;
        const C = '\x1b[36m';
        const B = '\x1b[1m';
        const D = '\x1b[2m';
        const G = '\x1b[32m';
        const Y = '\x1b[33m';
        const W = '\x1b[37m';
        const R = '\x1b[0m';
        const w = (s) => process.stderr.write(s);
        w(`\n${C}${B}`);
        w(`        _    ____ _____ _____ ____\n`);
        w(`       / \\  / ___|_   _| ____|  _ \\\n`);
        w(`      / _ \\ \\___ \\ | | |  _| | |_) |\n`);
        w(`     / ___ \\ ___) || | | |___|  _ <\n`);
        w(`    /_/   \\_\\____/ |_| |_____|_| \\_\\\n`);
        w(`${R}\n`);
        w(`    ${D}RPC after hostnames.${R}\n\n`);
        // Services table
        if (this._serviceSummaries.length > 0) {
            const maxName = Math.max(...this._serviceSummaries.map(s => s.name.length));
            for (const s of this._serviceSummaries) {
                const name = s.name.padEnd(maxName);
                w(`    ${G}●${R} ${B}${name}${R}  ${D}v${s.version}${R}\n`);
            }
            w('\n');
        }
        // Endpoint
        try {
            const nodeId = this._node?.id;
            if (nodeId) {
                const short = nodeId.slice(0, 16) + '…';
                w(`    ${D}node id:${R}   ${W}${short}${R}  ${D}(this node's keypair fingerprint)${R}\n`);
            }
            w(`    ${D}endpoint:${R}  ${this.address}\n`);
        }
        catch { /* not started yet */ }
        // Mode
        const mode = this.enrolled ? `${G}enrollment${R}` : `${Y}open${R}`;
        w(`    ${D}mode:${R}      ${mode}\n`);
        // Log
        const logFormat = this.config.logFormat || 'text';
        const logLevel = this.config.logLevel || 'info';
        w(`    ${D}log:${R}       ASTER_LOG_FORMAT=${W}${logFormat}${R}  ASTER_LOG_LEVEL=${W}${logLevel}${R}\n`);
        // Runtime
        w(`    ${D}runtime:${R}   aster-rpc (typescript)  iroh 0.97\n`);
        // Copyright
        w(`\n    ${D}Copyright © 2026 Emrul Islam. All rights reserved.${R}\n\n`);
    }
}
/**
 * High-level Aster RPC client.
 *
 * Runs on the Rust `AsterClient`: it starts a node from the resolved
 * {@link AsterConfig} and, when enrollment is configured, presents this
 * node's credential, enrolls with the server over the reciprocal handshake,
 * synchronizes the fleet namespace and renews the credential, before the RPC
 * connection opens. Any misconfiguration or refusal rejects `connect()` with
 * an error naming the problem; a node without a credential cannot connect to
 * an enrolled server.
 *
 * @group Server and Client
 */
export class AsterClientWrapper {
    transport;
    _interceptors;
    config;
    backoff;
    _connected = false;
    _address;
    _native = null;
    _node = null;
    _services = [];
    _servicesLoaded = false;
    _servicesPromise = null;
    _registryNamespace = '';
    _discoveryError = '';
    /** `[node] secret_key` (hex) from the `.aster-identity` file. */
    _identitySecretKey = null;
    _generated;
    // Populated lazily on the first dynamic-proxy / session call. Typed
    // clients don't need the registry doc, so we avoid the join cost at
    // connect() time and pay it only when someone actually calls proxy().
    _registryDoc = null;
    _registryJoinPromise = null;
    _manifestCache = new Map();
    // Decoded canonical TypeDef graph per contractId. Keyed by hex hash
    // and by `{package}/{name}` tag for O(1) lookup from either side.
    // Populated lazily by `ensureTypeDefs` on the first proxy() call for
    // a given contract — the blob collection fetch is then re-used.
    _typeDefCache = new Map();
    // Remote endpoint id (hex) captured during connect() so the dynamic
    // proxy path can join the producer's registry doc via
    // docsClient.joinAndSubscribeNamespace(namespace, peer).
    _remoteEndpointId = '';
    // The codec picked in connect() — held here so the dynamic proxy /
    // session path can register manifest-derived types against the same
    // Fory instance the underlying IrohTransport is already using.
    _codec = null;
    // Wire-tags already registered with the codec via DynamicTypeFactory,
    // so concurrent proxy() / session() calls don't double-register.
    _dynamicRegisteredTags = new Set();
    constructor(opts) {
        this.config = mergeConfig(AsterConfig.fromEnv(), opts.config);
        if (opts.identity) {
            this.config.identityFile = opts.identity;
        }
        this._address = opts.address ?? opts.endpointAddr ?? this.config.endpointAddr;
        this.backoff = opts.retryBackoff ?? DEFAULT_BACKOFF;
        this._generated = opts.generated;
        this._interceptors = opts.interceptors ?? [];
        // A `.aster-identity` file pins the node key (`[node] secret_key`).
        const identity = loadIdentity(this.config.identityFile, opts.peer, undefined);
        if (identity?.secretKey) {
            this._identitySecretKey = identity.secretKey;
        }
        if (opts.transport) {
            this.transport = opts.transport;
            this._connected = true;
        }
    }
    /** Whether the client is connected. */
    get connected() {
        return this._connected;
    }
    /** Whether calls pick a node each time (`[connect]` peer selection). */
    get selecting() {
        return this._native?.selecting ?? false;
    }
    /**
     * What peer selection would do for `service` (optionally narrowed by
     * `selector`): every candidate and why it is or is not eligible. Calls
     * nothing. The text holds node ids: log it locally, never return it to a
     * caller. Rejects without `[connect]`.
     */
    async explainSelection(service, selector) {
        return this._requireNative().explainSelection(service, selector ?? null);
    }
    /** Whether the client enrolled with the server (enrollment configured). */
    get enrolled() {
        return this._native?.enrolled ?? false;
    }
    /** This client's node (after `connect()`); closed by `close()`. */
    get node() {
        return this._node;
    }
    /** Whether this client renews its enrollment credential. */
    async isRenewing() {
        return (await this._native?.isRenewing()) ?? false;
    }
    /** The enrollment credential chain this client currently presents (it changes when renewal succeeds). */
    async credential() {
        return (await this._native?.credential()) ?? null;
    }
    /**
     * The server's foreign admission of this client (granted `external.*` roles,
     * the ids of the contracts it may use, expiry), when the server is a
     * `foreign.servers` entry (C ABI 9.5); `null` otherwise.
     */
    async foreignAdmission() {
        const json = await this._native?.foreignAdmission();
        return json ? JSON.parse(json) : null;
    }
    /**
     * Services the server offers, as discovered by {@link listServices} (empty
     * until then; `connect()` discovers them when the server announces a
     * contract registry).
     */
    get services() { return [...this._services]; }
    /** Registry namespace ID the server announced (after connect). */
    get registryNamespace() { return this._registryNamespace || undefined; }
    /**
     * Connect to the server and open an RPC transport.
     *
     * If the client was created with a transport, this is a no-op. With
     * enrollment configured, the Rust client enrolls with the server first.
     * Then the server's `aster.ops.NodeInfo` is read for its contract registry
     * and the offered services are discovered.
     */
    async connect() {
        if (this._connected)
            return;
        if (!this._address && !this.config.connect) {
            throw new Error('AsterClient requires an address, [connect] peer selection or a transport. ' +
                'Pass address="aster1..." (or set ASTER_ENDPOINT_ADDR), configure `connect` ' +
                '(ASTER_CONNECT_*), or pass transport=new IrohTransport(conn).');
        }
        const native = loadNative();
        // Wire the native contract binding for this process. `AsterServer`
        // does this inside `start()`; clients need it too as soon as the
        // dynamic-proxy path starts decoding canonical TypeDef bytes via
        // `decodeTypeDefBytes`. Re-setting is idempotent.
        const { setNativeContract } = await import('./contract/identity.js');
        setNativeContract(native);
        const { setNativeTrustConfigPrimitives } = await import('./trust/config-primitives.js');
        setNativeTrustConfigPrimitives(native);
        await ensureObservability();
        const config = {
            ...this.config,
            ...(this._identitySecretKey && !this.config.secretKey ? { secretKey: this._identitySecretKey } : {}),
        };
        // The Rust client: node start, enrollment (when configured) and the
        // `aster/1` connection.
        const client = await native.AsterClient.connect(toNativeConfig(config), this._address ?? null);
        this._native = client;
        this._node = Node.fromNative(client.node());
        this._remoteEndpointId = client.serverId ?? '';
        // Payload codec: Fory XLANG (JSON mode 3 is retired, Aster-SPEC §5.1).
        const codec = createXlangCodec();
        this._codec = codec;
        // Register generated wire types so the client can encode requests
        // without "Failed to detect Fory type" errors.
        if (this._generated?.buildAllTypes) {
            const { fory, Type } = getXlangForyAndType();
            this._generated.buildAllTypes(fory, Type, codec);
        }
        // With `[connect]` and no server address every call picks a node (a
        // channel); otherwise calls ride the one server connection.
        // Either way calls go through the client's policy channel (`[connect]`
        // retry, breaker and deadline, in Rust); a one-server client keeps its
        // connection for sessions and forwarded-identity notices.
        const transport = client.selecting
            ? IrohTransport.forChannel(client.channel(), codec)
            : new IrohTransport(client.rpcConnection(), codec, { rpc: client.channel() });
        const rpcConnection = transport.conn;
        this.transport = transport;
        this._connected = true;
        // With `[identity.publisher]`, every token this client forwards is
        // noticed, so a rotated provider key is published at once.
        if (await client.hasIdentityPublisher()) {
            setOnBehalfOfNotice(rpcConnection, (token) => { void client.noticeToken(token); });
        }
        // Service discovery: the server announces its contract registry in
        // `aster.ops.NodeInfo`. Best-effort: a server without the baseline
        // service or a registry still serves typed clients.
        try {
            const identity = await client.describeServer();
            this._registryNamespace = identity.attributes[REGISTRY_NAMESPACE_ATTRIBUTE] ?? '';
            this._discoveryError = '';
        }
        catch (e) {
            this._registryNamespace = '';
            this._discoveryError = e instanceof Error ? e.message : String(e);
        }
        if (this._registryNamespace) {
            try {
                await this.listServices();
            }
            catch {
                /* surfaced again by proxy() */
            }
        }
    }
    /**
     * Discover the services the server offers from its contract registry
     * (cached after the first success).
     */
    async listServices() {
        if (this._servicesLoaded)
            return [...this._services];
        if (!this._servicesPromise) {
            this._servicesPromise = (async () => {
                const doc = await this.ensureRegistryDoc();
                if (!doc)
                    return [];
                const { manifestFromJson } = await import('./contract/manifest.js');
                const entries = await doc.queryKeyPrefix('manifests/');
                // A synced entry's value downloads after the entry itself arrives, so
                // a value that is not local yet is pending, not absent: wait for it.
                const values = await readWhenComplete(doc, entries.map((entry) => entry.contentHash), MANIFEST_CONTENT_WAIT_MS);
                const services = [];
                for (const bytes of values) {
                    if (!bytes)
                        continue;
                    try {
                        const m = manifestFromJson(new TextDecoder().decode(bytes));
                        services.push({
                            name: m.service,
                            version: m.version,
                            contractId: m.contractId,
                            pattern: m.scoped ?? 'shared',
                            methods: (m.methods ?? []).map((method) => method.name),
                            serializationModes: m.serializationModes,
                        });
                        this._manifestCache.set(`${m.service}/v${m.version}`, m);
                    }
                    catch {
                        /* skip a malformed entry */
                    }
                }
                this._services = services;
                // Cache only a complete answer; one missing a pending value is
                // retried by the next call.
                this._servicesLoaded = entries.length > 0 && values.every((bytes) => bytes);
                return services;
            })().finally(() => { this._servicesPromise = null; });
        }
        return [...(await this._servicesPromise)];
    }
    /**
     * Mint an edge token for a user (gateway identity; Rust
     * `AsterClient::user_token_issuer` + `Issuer::mint_user_token`), signed with
     * this node's key and bounded by the issuer delegation
     * (`aster.identity.issuable_roles`) in the credential this client
     * presents now. Send it as a call's `onBehalfOf`; this node needs
     * `aster.gateway`. `amr` says how the user signed in (at least one, e.g.
     * `AMR_WEBAUTHN`); `ttlSecs` 1–300. A role outside the delegation rejects.
     */
    async mintUserToken(sub, roles, amr, ttlSecs) {
        const native = this._requireNative();
        try {
            return await native.mintUserToken(sub, [...roles], [...amr], ttlSecs);
        }
        catch (e) {
            throw new RpcError(StatusCode.INVALID_ARGUMENT, e instanceof Error ? e.message : String(e));
        }
    }
    /**
     * Tell this client's issuer-key publisher (`[identity.publisher]`) that a
     * token for `iss` carried `kid`: an unpublished kid refreshes that issuer
     * at once (at most every `minRefreshSecs`). Calls sent `onBehalfOf` are
     * noticed automatically. Returns whether this client runs a publisher.
     */
    async noticeKid(iss, kid) {
        return this._requireNative().noticeKid(iss, kid);
    }
    /** As {@link noticeKid}, reading `iss` and `kid` from a JWT (a token that does not parse is ignored). */
    async noticeToken(token) {
        return this._requireNative().noticeToken(token);
    }
    /** What the issuer-key publisher last published, per issuer; `null` without `[identity.publisher]`. */
    async identityPublisherStatus() {
        return (await this._requireNative().identityPublisherStatus()) ?? null;
    }
    /**
     * An `aster.ops.NodeConfig` admin client for the server this client is
     * connected to. This node needs `aster.config-admin` in its credential.
     */
    nodeConfig() {
        return new NodeConfigClient(this._requireNative().rpcConnection());
    }
    _requireNative() {
        if (!this._native)
            throw new Error('AsterClient is not connected');
        return this._native;
    }
    /** Create a typed client proxy for a service class. */
    async client(serviceClass) {
        return createClient(serviceClass, this.transport, { interceptors: this._interceptors });
    }
    /** Create a typed client proxy for a service class. */
    service(serviceClass) {
        return createClient(serviceClass, this.transport, { interceptors: this._interceptors });
    }
    /**
     * Create a dynamic proxy client for a service.
     *
     * On the first call per service, fetches the producer's published
     * manifest from the registry doc, synthesises request/response types
     * via {@link DynamicTypeFactory}, and registers them with the Fory
     * codec so proxy calls speak the same wire as the typed client.
     * Subsequent `proxy(sameName)` calls reuse the cached registration.
     *
     * @example
     * ```ts
     * const mc = await client.proxy("MissionControl");
     * const result = await mc.getStatus({ agentId: "edge-1" });
     * console.log(result.status);
     * ```
     */
    async proxy(serviceName) {
        const summary = (await this.listServices()).find(s => s.name === serviceName);
        if (!summary) {
            const why = this._discoveryError
                ? `the server could not be described (${this._discoveryError}); an enrolled server ` +
                    `refuses nodes without a valid credential`
                : this._registryNamespace
                    ? `its contract registry does not list it`
                    : `the server announced no contract registry`;
            throw new Error(`proxy('${serviceName}'): service not found: ${why}`);
        }
        const hintTypes = await this._registerDynamicTypesForService(summary);
        if (!hintTypes || hintTypes.size === 0) {
            // Without synthesised Fory types the proxy used to fall back to JSON
            // (mode 3), which is retired. Untyped calls need manifest-driven
            // Fory encode/decode in Rust core (plan D5).
            throw new Error(`proxy('${serviceName}'): dynamic Fory pending (plan D5) -- no Fory types could be ` +
                `synthesised for this service from its published contract, and JSON mode is retired. ` +
                `Use a typed client (client.client(ServiceClass)) instead.`);
        }
        if (summary && (summary.pattern === 'session' || summary.pattern === 'stream')) {
            return new SessionProxyClient(serviceName, this._node, this.transport, this._codec, hintTypes, summary.version ?? 1);
        }
        return new ProxyClient(serviceName, this.transport, hintTypes, summary?.version ?? 1);
    }
    /**
     * Join the producer's registry doc lazily on first dynamic call.
     * Typed clients (generated from the contract) don't need it, so we
     * avoid the cost at connect() time.
     */
    async ensureRegistryDoc() {
        if (this._registryDoc)
            return this._registryDoc;
        if (!this._registryNamespace || !this._node)
            return null;
        if (!this._remoteEndpointId)
            return null;
        if (this._registryJoinPromise)
            return this._registryJoinPromise;
        this._registryJoinPromise = (async () => {
            try {
                const dc = this._node.docs();
                const result = await dc.joinAndSubscribeNamespace(this._registryNamespace, this._remoteEndpointId);
                const doc = result.takeDoc();
                const events = result.takeEvents();
                // Best-effort sync wait. Short total deadline because the producer
                // writes these synchronously on startup so the initial pull is
                // usually quick.
                await waitForInitialSync(doc, events, 6000);
                this._registryDoc = doc;
                return doc;
            }
            catch (e) {
                this._registryJoinPromise = null;
                throw e;
            }
        })();
        return this._registryJoinPromise;
    }
    /**
     * Fetch and cache a contract manifest for ``(serviceName, version)``.
     * Tries the ``manifests/{contractId}`` shortcut first, falls back to the
     * blob collection via ``fetchContract`` when the shortcut is missing.
     */
    async ensureManifest(serviceName, version) {
        const key = `${serviceName}/v${version}`;
        const cached = this._manifestCache.get(key);
        if (cached)
            return cached;
        const summary = this._services.find(s => s.name === serviceName && s.version === version);
        if (!summary || !summary.contractId)
            return null;
        const doc = await this.ensureRegistryDoc();
        if (!doc)
            return null;
        const { manifestFromJson } = await import('./contract/manifest.js');
        const { contractKey, manifestKey } = await import('./registry/keys.js');
        let manifest = null;
        // Fast path: inline shortcut.
        try {
            const entries = await doc.queryKeyExact(manifestKey(summary.contractId));
            if (entries.length) {
                const contentHash = entries[0].contentHash;
                const bytes = await doc.readEntryContent(contentHash);
                manifest = manifestFromJson(new TextDecoder().decode(bytes));
            }
        }
        catch {
            /* fall through to slow path */
        }
        // Slow path: read ArtifactRef → fetch collection from blobs.
        if (!manifest) {
            try {
                const entries = await doc.queryKeyExact(contractKey(summary.contractId));
                if (entries.length) {
                    const contentHash = entries[0].contentHash;
                    const bytes = await doc.readEntryContent(contentHash);
                    const artifactRef = JSON.parse(new TextDecoder().decode(bytes));
                    const collectionHash = artifactRef.collection_hash;
                    if (collectionHash) {
                        const { fetchContract } = await import('./contract/publication.js');
                        const blobs = this._node.blobs();
                        manifest = await fetchContract(blobs, collectionHash);
                    }
                }
            }
            catch {
                /* surface as "no manifest available" */
            }
        }
        if (manifest)
            this._manifestCache.set(key, manifest);
        return manifest;
    }
    /**
     * Fetch + decode the canonical TypeDef graph for ``contractId``.
     * Returns two lookup views (by tag and by hex hash) sharing the same
     * underlying CanonicalTypeDef objects. Cached per contract.
     *
     * When the publisher didn't emit `types/{hash}.bin` blobs (legacy TS
     * pre-§11.4 parity, or third-party bindings that don't yet match),
     * the resulting maps are empty — callers then fall back to the flat
     * manifest-field proxy path.
     */
    async ensureTypeDefs(contractId) {
        const cached = this._typeDefCache.get(contractId);
        if (cached)
            return cached;
        const empty = {
            byTag: new Map(),
            byHash: new Map(),
        };
        const doc = await this.ensureRegistryDoc();
        if (!doc) {
            // eslint-disable-next-line no-console
            console.error(`[ASTER-DEBUG] ensureTypeDefs: ensureRegistryDoc returned null`);
            return empty;
        }
        try {
            const { contractKey } = await import('./registry/keys.js');
            const entries = await doc.queryKeyExact(contractKey(contractId));
            if (!entries.length)
                return empty;
            const contentHash = entries[0].contentHash;
            const bytes = await doc.readEntryContent(contentHash);
            const artifactRef = JSON.parse(new TextDecoder().decode(bytes));
            const collectionHash = artifactRef.collection_hash;
            if (!collectionHash)
                return empty;
            const blobs = this._node.blobs();
            // The contract collection was produced on the remote peer; its
            // HashSeq + child blobs aren't yet in our local store. Pull the
            // whole collection via the ticket stored alongside the ArtifactRef
            // before listing/reading. This mirrors the `fetchContract` flow a
            // manifest-only consumer would take on the slow path.
            // The contract collection was authored on the remote peer, so we
            // need to pull the HashSeq + all child blobs into the local store
            // before listing / reading them. downloadCollectionHash sets
            // BlobFormat::HashSeq explicitly so child blobs come down in the
            // same round trip (ticket-based downloadCollection misses this and
            // fails with "hash not found" on read). Mirrors Python's flow at
            // runtime.py:1841.
            if (this._remoteEndpointId) {
                try {
                    await blobs.downloadCollectionHash(collectionHash, this._remoteEndpointId);
                }
                catch {
                    // Silently retry via direct reads below — covers the case
                    // where the collection is already present locally (e.g. same-
                    // process in-memory tests).
                }
            }
            const { fetchContractTypeDefBytes } = await import('./contract/publication.js');
            const { decodeTypeDefBytes } = await import('./contract/identity.js');
            const rawByHash = await fetchContractTypeDefBytes(blobs, collectionHash);
            const byTag = new Map();
            const byHash = new Map();
            for (const [hashHex, rawBytes] of rawByHash) {
                try {
                    const td = decodeTypeDefBytes(rawBytes);
                    byHash.set(hashHex, td);
                    byTag.set(`${td.package}/${td.name}`, td);
                }
                catch {
                    // Skip individual malformed blobs so a single bad entry
                    // doesn't block the rest of the graph.
                }
            }
            const out = { byTag, byHash };
            this._typeDefCache.set(contractId, out);
            return out;
        }
        catch {
            return empty;
        }
    }
    /**
     * Register request/response types for a service against the live Fory
     * codec, so dynamic proxy / session calls encode as Fory XLANG instead
     * of failing with "Failed to detect Fory type" on a plain object.
     * Returns `undefined` when the service does not advertise xlang or no
     * types could be synthesised (the caller then refuses: plan D5).
     */
    async _registerDynamicTypesForService(summary) {
        if (!summary)
            return undefined;
        if (!this._codec || typeof this._codec.registerType !== 'function')
            return undefined;
        const modes = summary.serializationModes;
        if (modes && modes.length > 0 && !modes.includes('xlang'))
            return undefined;
        const manifest = await this.ensureManifest(summary.name, summary.version);
        if (!manifest || !manifest.methods?.length)
            return undefined;
        const methods = manifest.methods;
        try {
            const { DynamicTypeFactory } = await import('./dynamic.js');
            const { fory, Type } = getXlangForyAndType();
            const factory = new DynamicTypeFactory();
            // Only run the Fory registration the first time we see each wire
            // tag — factory.registerWithFory is idempotent but the codec
            // dedupes by typename, so doing it once per tag is cheaper.
            const needsRegister = methods.some(m => (m.requestWireTag && !this._dynamicRegisteredTags.has(m.requestWireTag))
                || (m.responseWireTag && !this._dynamicRegisteredTags.has(m.responseWireTag)));
            if (needsRegister) {
                // Hybrid path: prefer canonical TypeDef registration when the
                // publisher emitted per-type blobs — that gives us the full
                // type graph including nested refs, which the flat manifest
                // alone can't express. Fall back to manifest-field registration
                // for any root wire tag the TypeDef graph didn't resolve (e.g.
                // legacy publishers or methods without inferable wire tags).
                const typeDefs = summary.contractId
                    ? await this.ensureTypeDefs(summary.contractId)
                    : { byTag: new Map(), byHash: new Map() };
                let resolved = new Set();
                if (typeDefs.byTag.size > 0) {
                    const roots = [];
                    for (const m of methods) {
                        if (m.requestWireTag)
                            roots.push(m.requestWireTag);
                        if (m.responseWireTag)
                            roots.push(m.responseWireTag);
                    }
                    resolved = factory.registerFromTypeDefs(roots, typeDefs, Type, this._codec);
                }
                // Flat-manifest fallback for any method whose root types
                // weren't covered by the TypeDef graph. Keeps backward compat
                // with legacy publishers and handles @ClientStream methods
                // without inferable request types (tracked in 260421_aster-backlog.md).
                const manifestFallback = methods.filter(m => {
                    const reqOk = !m.requestWireTag || resolved.has(m.requestWireTag);
                    const resOk = !m.responseWireTag || resolved.has(m.responseWireTag);
                    return !(reqOk && resOk);
                });
                if (manifestFallback.length > 0) {
                    factory.registerWithFory(manifestFallback, fory, Type, this._codec);
                }
                for (const m of methods) {
                    if (m.requestWireTag)
                        this._dynamicRegisteredTags.add(m.requestWireTag);
                    if (m.responseWireTag)
                        this._dynamicRegisteredTags.add(m.responseWireTag);
                }
            }
            else {
                // Need class handles even on the cached path; populate factory
                // types without re-registering with Fory.
                for (const m of methods) {
                    if (m.requestWireTag)
                        factory.synthesizeForMethod(m);
                    if (m.responseWireTag)
                        factory.synthesizeForMethod(m);
                }
            }
            // Build {methodName → request ctor} so the ProxyClient can thread
            // the class as Fory `hintType` at call time. Without this, Fory's
            // encode(plainObject) fails with "Failed to detect the Fory type".
            const hintTypes = new Map();
            for (const m of methods) {
                if (!m.requestWireTag)
                    continue;
                const cls = factory.get(m.requestWireTag);
                if (cls)
                    hintTypes.set(m.name, cls);
            }
            return hintTypes;
        }
        catch {
            // Swallow and let the call fail at encode time with a clearer
            // error — better than a partially-registered codec state.
            return undefined;
        }
    }
    /** Reconnect with exponential backoff. */
    async reconnect(connectFn, maxAttempts = 5) {
        let delay = this.backoff.initialMs;
        for (let attempt = 1; attempt <= maxAttempts; attempt++) {
            try {
                this.transport = await connectFn();
                this._connected = true;
                return;
            }
            catch (e) {
                if (attempt === maxAttempts)
                    throw e;
                const jitter = delay * this.backoff.jitter * (Math.random() * 2 - 1);
                const waitMs = Math.min(delay + jitter, this.backoff.maxMs);
                await new Promise(r => setTimeout(r, waitMs));
                delay = Math.min(delay * this.backoff.multiplier, this.backoff.maxMs);
            }
        }
    }
    /** Close the client, its transport and its node (stops credential renewal). */
    async close() {
        this._connected = false;
        if (this.transport)
            await this.transport.close();
        this._node = null;
        if (this._native) {
            const client = this._native;
            this._native = null;
            try {
                await client.close();
            }
            catch { /* ignore */ }
        }
    }
}
// ── ProxyClient ──────────────────────────────────────────────────────────────
/**
 * Dynamic proxy client -- invokes RPC methods without local type definitions.
 *
 * Created via `AsterClientWrapper.proxy("ServiceName")`. Supports all four
 * RPC patterns, each taking optional {@link CallOptions} (deadline,
 * metadata, signal, ...) last:
 *
 * ```ts
 * const mc = client.proxy("MissionControl");
 *
 * // Unary
 * const status = await mc.getStatus({ agent_id: "edge-7" }, { deadlineSecs: 5 });
 *
 * // Client streaming — pass an async iterable
 * const result = await mc.ingestMetrics(asyncGenerator());
 *
 * // Server streaming — use .stream()
 * for await (const entry of mc.tailLogs.stream({ level: "info" })) { ... }
 *
 * // Bidi streaming — use .bidi()
 * const ch = mc.runCommand.bidi({ metadata: { "x-trace": "t1" } });
 * await ch.open();
 * await ch.send({ command: "ls" });
 * for await (const r of ch) { ... }
 *
 * // Options on every call of a copy
 * const timed = mc.withOptions({ deadlineSecs: 2 });
 * ```
 *
 * @group Server and Client
 */
export class ProxyClient {
    serviceName;
    transport;
    _hintTypes;
    _version;
    _options;
    constructor(serviceName, transport, 
    // Optional: per-method request class used as Fory `hintType`. When
    // present, a plain-dict payload is wrapped into a typed instance
    // inside the codec so Fory can detect the wire tag. Populated by
    // `AsterClientWrapper.proxy()` from manifest-synthesised types.
    _hintTypes, _version = 1, _options) {
        this.serviceName = serviceName;
        this.transport = transport;
        this._hintTypes = _hintTypes;
        this._version = _version;
        this._options = _options;
        return new Proxy(this, {
            get(target, prop) {
                if (prop in target || typeof prop === 'symbol') {
                    return target[prop];
                }
                // `await client.proxy(name)` returns a Promise<ProxyClient>; when it
                // resolves, the Promise machinery sniffs `.then` on the result to
                // check if it's a thenable and chain. Our Proxy's default behaviour
                // synthesises a fn for any string prop — so `.then` would look like
                // a fn, the runtime would call `.then(resolve, reject)`, and our
                // _proxyMethod would treat `resolve` as the RPC payload. Explicitly
                // short-circuit Promise-chain property names to `undefined` so the
                // resolved value is treated as a plain object.
                if (prop === 'then' || prop === 'catch' || prop === 'finally') {
                    return undefined;
                }
                const hintType = target._hintTypes?.get(prop);
                return _proxyMethod(target.serviceName, prop, target.transport, hintType, target._version, target._options);
            },
        });
    }
    /**
     * A copy of this proxy whose calls (every method, every pattern) carry
     * `options`. Replaces options set by an earlier `withOptions`; a call's own
     * options merge over these (metadata key by key).
     */
    withOptions(options) {
        return new ProxyClient(this.serviceName, this.transport, this._hintTypes, this._version, options);
    }
}
/** A bound proxy method supporting all RPC patterns. */
function _proxyMethod(serviceName, methodName, transport, hintType, version = 1, defaults) {
    const optsFor = (call, withHint = true) => {
        const o = mergeCallOptions(defaults, call);
        o.version = version;
        if (withHint)
            o.hintType = hintType;
        return o;
    };
    // The callable: detects async iterables for client streaming, else unary
    const fn = async (payload, opts) => {
        // Detect client streaming: payload is an async iterable (but not a plain object)
        if (payload != null && typeof payload === 'object' && Symbol.asyncIterator in payload) {
            const wrapped = hintType
                ? _wrapAsyncIterable(payload, hintType)
                : payload;
            return transport.clientStream(serviceName, methodName, wrapped, optsFor(opts, false));
        }
        // Default: unary. If the user accidentally calls a server-streaming
        // method via `await proxy.method(...)`, the underlying transport will
        // see a second response frame and throw with "multiple response
        // frames". Catch that and re-raise with an actionable hint pointing
        // at `proxy.method.stream(...)` / `.bidi()`.
        try {
            return await transport.unary(serviceName, methodName, payload ?? {}, optsFor(opts));
        }
        catch (err) {
            const msg = err instanceof Error ? err.message : String(err);
            if (msg.includes('multiple response frames')) {
                throw new Error(`'${serviceName}.${methodName}' is a streaming RPC and cannot be ` +
                    `called as a unary 'await proxy.${methodName}(...)'.\n` +
                    `  - For server-streaming methods, iterate the result of ` +
                    `'proxy.${methodName}.stream(...)':\n` +
                    `      for await (const item of proxy.${methodName}.stream({...})) { ... }\n` +
                    `  - For bidi-streaming methods, use 'proxy.${methodName}.bidi()'.`);
            }
            throw err;
        }
    };
    // .stream() — server streaming
    fn.stream = (payload, opts) => {
        return transport.serverStream(serviceName, methodName, payload ?? {}, optsFor(opts));
    };
    // .bidi() — bidirectional streaming. Returns a lazy wrapper so callers
    // can do `const ch = m.bidi(); await ch.open(); await ch.send(...)` —
    // mirrors Python's _ProxyBidiChannel behaviour. Opening eagerly here
    // would force every call site to handle the connect failure synchronously.
    fn.bidi = (opts) => {
        return new ProxyBidiChannel(serviceName, methodName, transport, hintType, version, optsFor(opts, false));
    };
    return fn;
}
async function* _wrapAsyncIterable(source, ctor) {
    for await (const item of source) {
        if (item && typeof item === 'object' && !Array.isArray(item) && !(item instanceof ctor)) {
            yield new ctor(item);
        }
        else {
            yield item;
        }
    }
}
/**
 * Lazy bidi-stream wrapper used by ProxyClient. Opens the underlying
 * transport channel on first .open() / .send() / iteration.
 */
export class ProxyBidiChannel {
    serviceName;
    methodName;
    transport;
    _hintType;
    _version;
    _options;
    _channel = null;
    constructor(serviceName, methodName, transport, _hintType, _version = 1, _options) {
        this.serviceName = serviceName;
        this.methodName = methodName;
        this.transport = transport;
        this._hintType = _hintType;
        this._version = _version;
        this._options = _options;
    }
    _openOptions() {
        return { ...this._options, version: this._version };
    }
    async open() {
        if (this._channel)
            return;
        this._channel = this.transport.bidiStream(this.serviceName, this.methodName, this._openOptions());
    }
    async send(payload) {
        if (!this._channel)
            await this.open();
        const wired = this._hintType
            && payload && typeof payload === 'object' && !Array.isArray(payload)
            && !(payload instanceof this._hintType)
            ? new this._hintType(payload)
            : payload;
        await this._channel.send(wired);
    }
    async close() {
        if (this._channel)
            await this._channel.close();
    }
    [Symbol.asyncIterator]() {
        if (!this._channel) {
            // Open on the fly so `for await` after `await ch.send()` (which
            // already opened) and `for await` without an explicit open both work.
            this._channel = this.transport.bidiStream(this.serviceName, this.methodName, this._openOptions());
        }
        return this._channel[Symbol.asyncIterator]();
    }
}
// ── SessionProxyClient ──────────────────────────────────────────────────────
/**
 * Dynamic proxy client for session-scoped services (new multiplexed-streams
 * protocol, spec §6 / §7.5).
 *
 * Allocates a stable `sessionId` on construction and routes every proxy
 * method call through an `IrohTransport` wired with that id. The transport
 * writes each call's `StreamHeader` with `sessionId=N` and `method=<name>`
 * so the server lands every call on the same per-connection session
 * instance. The pre-migration implementation sent `StreamHeader(method="")`
 * plus `FLAG_CALL`-wrapped CallHeaders on a single bidi stream — that
 * protocol is dead and cross-binding matrices against any new-protocol
 * server fail with `UNIMPLEMENTED: Method '<service>.'`.
 *
 * Each proxy instance uses a fresh sessionId (not shared across proxies)
 * so that creating two proxies in the same process yields two independent
 * server-side instances — matching the old behaviour.
 */
class SessionProxyClient {
    serviceName;
    _version;
    _sessionTransport;
    _closed = false;
    _hintTypes;
    constructor(serviceName, _node, transport, codec, hintTypes, _version = 1) {
        this.serviceName = serviceName;
        this._version = _version;
        this._hintTypes = hintTypes;
        // A transport on the same connection pinned to a fresh session id from
        // the connection's shared counter (core), so ids never collide with
        // other clients on it; every call carries `StreamHeader.sessionId=N`.
        if (!(transport instanceof IrohTransport)) {
            throw new RpcError(StatusCode.UNAVAILABLE, 'SessionProxyClient: needs an IrohTransport');
        }
        const activeCodec = codec ?? transport.codec ?? createXlangCodec();
        this._sessionTransport = new IrohTransport(transport.conn, activeCodec, {
            sessionId: transport.native.nextSessionId(),
            rpc: transport.native,
        });
        return new Proxy(this, {
            get(target, prop) {
                if (prop in target || typeof prop === 'symbol') {
                    return target[prop];
                }
                // Same thenable guard as ProxyClient — see the comment there.
                if (prop === 'then' || prop === 'catch' || prop === 'finally') {
                    return undefined;
                }
                return target._sessionMethod(prop);
            },
        });
    }
    _sessionMethod(methodName) {
        const self = this;
        const hintType = self._hintTypes?.get(methodName);
        // Per-call options, minus `sessionId`: the session pins it.
        const optsFor = (opts, withHint = true) => {
            const o = mergeCallOptions(undefined, opts);
            delete o.sessionId;
            o.version = self._version;
            if (withHint)
                o.hintType = hintType;
            return o;
        };
        const fn = async (payload, opts) => {
            self._ensureOpen();
            return self._sessionTransport.unary(self.serviceName, methodName, payload ?? {}, optsFor(opts));
        };
        fn.stream = (payload, opts) => {
            self._ensureOpen();
            return self._sessionTransport.serverStream(self.serviceName, methodName, payload ?? {}, optsFor(opts));
        };
        fn.bidi = (opts) => {
            self._ensureOpen();
            return new ProxyBidiChannel(self.serviceName, methodName, self._sessionTransport, hintType, self._version, optsFor(opts, false));
        };
        return fn;
    }
    _ensureOpen() {
        if (this._closed) {
            throw new RpcError(StatusCode.NOT_FOUND, `session ${this._sessionTransport.sessionId} is closed`);
        }
    }
    /**
     * End the session: the server drops its instance (running the service's
     * `close()` / `onSessionClose()` hook) and the session's pooled stream is
     * released. Idempotent. Marks the proxy closed so subsequent method calls
     * fail fast. Does NOT close the underlying QUIC connection (shared with
     * other proxies / sessions): `IrohTransport.close()` tears that down, and
     * the connection is owned by the parent `AsterClientWrapper`.
     *
     * Rejects with `PERMISSION_DENIED` if the session belongs to another
     * principal, or `UNAVAILABLE` if the server cannot be reached within a few
     * seconds; the proxy is closed locally either way.
     *
     * Must be a real method (not synthesised by the JS Proxy) so that
     * `proxy.close()` calls this implementation instead of routing
     * "close" through the session protocol as a remote method name.
     */
    async close() {
        if (this._closed)
            return;
        this._closed = true;
        await this._sessionTransport.closeSession();
    }
    /** `await using proxy = ...` ends the session. */
    async [Symbol.asyncDispose]() {
        await this.close();
    }
}
//# sourceMappingURL=runtime.js.map