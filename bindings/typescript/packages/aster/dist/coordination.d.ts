/**
 * Aster coordination client (Rust `aster::coordination::client`, wrapped —
 * never ported; plan D7 / T8).
 *
 * A durable, journaled client for a coordination group: fenced leases over
 * small registers, exact ACLs, and linearizable reads. Journaling, leader
 * redirects, retries and reply validation all run in Rust.
 *
 * ```ts
 * const client = await CoordinationClient.connect(node, groupId, {
 *   seedTickets,                           // routing hints only
 *   journalDir: './state/coordination',    // persist with the node identity
 * });
 *
 * // On startup, before any mutation: redeliver what a previous run resolved.
 * const pending = (await client.unacknowledged()) ?? (await client.resume());
 * if (pending) { await handle(pending.reply); await pending.acknowledge(); }
 *
 * const resolved = await client.acquire({ namespace: 'app.head', key: 'w-1' }, 30_000);
 * // fsynced before it returned; acknowledge once *you* durably handled it
 * await resolved.acknowledge();
 * ```
 *
 * The delivery contract: every mutation returns a {@link ResolvedMutation}
 * that was fsynced before the promise resolved. Until it is acknowledged no
 * new mutation is permitted — across calls and across restarts — and
 * {@link CoordinationClient.unacknowledged} / {@link CoordinationClient.resume}
 * redeliver it. A typed rejection (`outcome === 'rejected'`) is still a
 * resolved result and must be acknowledged too.
 *
 * Placement: the pure planner is {@link placementPlan}; the §7.7.3 manager
 * is {@link PlacementManager}, whose policy source, provisioner and
 * (optionally) topology source are JavaScript objects driven by Rust over
 * upcalls.
 */
import type { CoordinationClient as NativeClient, CoordinationLease as NativeLease, CoordinationReadClient as NativeReadClient, CoordinationResolvedMutation as NativeResolved } from '@aster-rpc/transport';
import type { Node, NodeId } from './node.js';
import type { DenyReason, LeaseOptions, LeaseSnapshot, LeaseStatus } from './lease.js';
import { Topology, type ClusterView, type TopologySnapshot } from './topology.js';
import { type UpcallContext, type Upcalls } from './upcalls.js';
/** §5.2 outcome codes. @group Coordination */
export declare const COORDINATION_OUTCOMES: Readonly<{
    readonly 1: "granted";
    readonly 2: "renewed";
    readonly 3: "mutated";
    readonly 4: "released";
    readonly 5: "revoked";
    readonly 6: "grant_updated";
    readonly 7: "admin_updated";
    readonly 8: "membership_accepted";
    readonly 9: "client_retired";
    readonly 10: "membership_cancelled";
    readonly 100: "rejected";
}>;
/** A §5.2 outcome. @group Coordination */
export type CoordinationOutcome = (typeof COORDINATION_OUTCOMES)[keyof typeof COORDINATION_OUTCOMES];
/** §5.2 reason codes (`0` is none). @group Coordination */
export declare const COORDINATION_REASONS: Readonly<{
    readonly 0: "none";
    readonly 1: "held_by_other";
    readonly 2: "not_held";
    readonly 3: "not_holder";
    readonly 4: "epoch_mismatch";
    readonly 5: "value_revision_mismatch";
    readonly 6: "acl_revision_mismatch";
    readonly 7: "admin_revision_mismatch";
    readonly 8: "sequence_too_old";
    readonly 9: "sequence_gap";
    readonly 10: "sequence_conflict";
    readonly 11: "client_retired";
    readonly 12: "permission_changed";
    readonly 13: "membership_revision_mismatch";
    readonly 14: "membership_intent_active";
    readonly 15: "counter_exhausted";
    readonly 16: "membership_cannot_cancel";
    readonly 17: "operation_id_conflict";
    readonly 18: "retained_session_cap_reached";
    readonly 19: "state_budget_exhausted";
    readonly 20: "intent_slots_exhausted";
    readonly 21: "active_client_cap";
    readonly 22: "resource_slots_exhausted";
    readonly 23: "acl_slots_exhausted";
    readonly 24: "last_administrator";
    readonly 25: "membership_learner_envelope";
    readonly 26: "root_authority_immutable";
}>;
/** A §5.2 reason. @group Coordination */
export type CoordinationReason = (typeof COORDINATION_REASONS)[keyof typeof COORDINATION_REASONS];
/** §8.1 rights bits — exact, no wildcards or inheritance. @group Coordination */
export declare const CoordinationRights: Readonly<{
    readonly READ: 1;
    readonly ACQUIRE: 2;
    readonly RENEW: 4;
    readonly MUTATE: 8;
    readonly RELEASE: 16;
    readonly REVOKE: 32;
    /** READ | ACQUIRE | RENEW | MUTATE | RELEASE — a register holder's set. */
    readonly HOLDER: 31;
}>;
/** What a {@link CoordinationError} reports. @group Coordination */
export type CoordinationErrorKind = 
/** A resolved result awaits acknowledgement; take `unacknowledged()` first. */
'awaiting_ack'
/** Another request is unresolved on this journal; `resume()` first. */
 | 'unresolved'
/** The journal is fatal (§10 reason 18); no further mutation is possible. */
 | 'journal_fatal'
/** Another process (or an unclosed client) holds this journal's lock. */
 | 'journal_locked'
/** A bad argument, or a request the client refused to journal. */
 | 'invalid'
/** The group answered with a non-OK RPC status (`code`). */
 | 'rpc'
/** No member answered, or the outcome is ambiguous — safe to retry. */
 | 'unavailable'
/** The client (or this handle) is closed / already consumed. */
 | 'closed'
/** A resolved typed rejection (outcome 100), surfaced as an error. */
 | 'rejected' | 'other';
/** Base class of every coordination failure. @group Coordination */
export declare class CoordinationError extends Error {
    readonly kind: CoordinationErrorKind;
    readonly name: string;
    constructor(kind: CoordinationErrorKind, message: string);
}
/** A result awaits acknowledgement before any new mutation. @group Coordination */
export declare class CoordinationAwaitingAckError extends CoordinationError {
    readonly name = "CoordinationAwaitingAckError";
}
/** Another request is unresolved; call `resume()`. @group Coordination */
export declare class CoordinationUnresolvedError extends CoordinationError {
    readonly name = "CoordinationUnresolvedError";
}
/** The journal is fatal; no further mutation is possible. @group Coordination */
export declare class CoordinationJournalFatalError extends CoordinationError {
    readonly name = "CoordinationJournalFatalError";
}
/** The journal's lifetime lock is held elsewhere. @group Coordination */
export declare class CoordinationJournalLockedError extends CoordinationError {
    readonly name = "CoordinationJournalLockedError";
}
/** The group answered with a non-OK RPC status. @group Coordination */
export declare class CoordinationRpcError extends CoordinationError {
    readonly code: number;
    readonly name = "CoordinationRpcError";
    constructor(code: number, message: string);
}
/** No member answered (or the outcome was ambiguous). @group Coordination */
export declare class CoordinationUnavailableError extends CoordinationError {
    readonly name = "CoordinationUnavailableError";
}
/** The client or handle is closed / already consumed. @group Coordination */
export declare class CoordinationClosedError extends CoordinationError {
    readonly name = "CoordinationClosedError";
}
/**
 * A committed typed rejection (§5.2 outcome 100). Carries the reason and the
 * full reply (the post-decision snapshot is a back-off / retry hint).
 * @group Coordination
 */
export declare class CoordinationRejectedError extends CoordinationError {
    readonly reply: MutationReply;
    readonly name = "CoordinationRejectedError";
    readonly reason: CoordinationReason | 'unknown';
    readonly reasonCode: number;
    constructor(reply: MutationReply);
}
/** @internal Turn a tagged native error into its typed class. */
export declare function coordinationError(err: unknown): unknown;
/** An exact resource identity. @group Coordination */
export interface ResourceKey {
    namespace: string;
    key: Uint8Array;
}
/** A resource identity as accepted by the API; a string key is UTF-8. @group Coordination */
export interface ResourceKeyInput {
    namespace: string;
    key: Uint8Array | string;
}
/** The `(group, resource, epoch, holder)` fence a mutation carries. @group Coordination */
export interface CoordinationFence {
    groupId: string;
    resource: ResourceKey;
    epoch: number;
    holder: NodeId | string;
}
/** A Raft log id. @group Coordination */
export interface LogId {
    term: number;
    leaderNodeId: string;
    index: number;
}
/** One resource's committed row at the reply's cut. @group Coordination */
export interface ResourceSnapshot {
    groupId: string;
    resource: ResourceKey;
    epoch: number;
    holder?: NodeId;
    held: boolean;
    ttlMs: number;
    leaseRevision: number;
    valueRevision: number;
    aclRevision: number;
    value?: Uint8Array;
    valueRedacted: boolean;
}
/** The exact reply a journaled mutation resolved to. @group Coordination */
export interface MutationReply {
    groupId: string;
    clientId: string;
    sequence: number;
    requestHash: string;
    /** Whether the sequence was consumed (`dispositionCode === 1`). */
    consumed: boolean;
    dispositionCode: number;
    outcome: CoordinationOutcome | 'unknown';
    outcomeCode: number;
    reason: CoordinationReason | 'unknown';
    reasonCode: number;
    snapshot?: ResourceSnapshot;
    aclRevision: number;
    adminRevision: number;
    operationId?: string;
    membershipLogId?: LogId;
}
/** Canonical seed material for a new member. @group Coordination */
export interface MemberSeed {
    nodeId: string;
    ticket: string;
    signedJoinPermit?: Uint8Array;
}
/** A membership change request (usually a {@link PlacementPlan}). @group Coordination */
export interface MembershipChange {
    /** 16 bytes, hex. */
    operationId: string;
    expectedMembershipLogId?: LogId;
    desiredVoters: string[];
    retainedLearners?: string[];
    memberSeeds?: MemberSeed[];
}
import type { CoordinationAclStatus as AclStatus, CoordinationAdminStatus as AdminStatus, CoordinationAuditRecord as AuditRecord, CoordinationClientProbe as ClientProbe, CoordinationExportManifest as ExportManifest, CoordinationGroupStatus as GroupStatus, CoordinationMembershipStatus as MembershipStatus, CoordinationRetireReply as RetireReply, CoordinationSeparationSummary as SeparationSummary } from '@aster-rpc/transport';
export type { AclStatus, AdminStatus, AuditRecord, ClientProbe, ExportManifest, GroupStatus, MembershipStatus, RetireReply, SeparationSummary, };
/**
 * The fence a granted/renewed reply's snapshot names — what `renew`,
 * `compareAndSet`, `release` and `releaseWithValue` carry.
 * @group Coordination
 */
export declare function fenceOf(snapshot: ResourceSnapshot): CoordinationFence;
/**
 * A resolved mutation: fsynced `ResolvedAwaitingAck` before it was returned.
 * {@link acknowledge} once the application has durably handled it. Dropping
 * it unacknowledged is safe — the same reply is redelivered by
 * {@link CoordinationClient.unacknowledged}, including after a restart.
 * @group Coordination
 */
export declare class ResolvedMutation {
    /** @internal */
    readonly native: NativeResolved;
    /** The exact reply the journal holds. */
    readonly reply: MutationReply;
    /** @internal */
    constructor(
    /** @internal */
    native: NativeResolved);
    get outcome(): CoordinationOutcome | 'unknown';
    get reason(): CoordinationReason | 'unknown';
    /** A committed typed rejection (still needs acknowledging). */
    get rejected(): boolean;
    get sequence(): number;
    get snapshot(): ResourceSnapshot | undefined;
    /** `false` once acknowledged (or the client closed). */
    get pending(): boolean;
    /** The rejection as an error (or `null` when the mutation took effect). */
    rejection(): CoordinationRejectedError | null;
    /** Free the journal for the next sequence. */
    acknowledge(): Promise<void>;
}
/** The result of {@link CoordinationClient.acquireLease}. @group Coordination */
export type CoordinationLeaseOutcome = {
    granted: true;
    lease: CoordinationLease;
} | {
    granted: false;
    reason: DenyReason;
    snapshot: LeaseSnapshot;
};
/**
 * A held fenced register lease: renewed in Rust, fence gated by the
 * holder's self-limit. Lease transitions are journaled and acknowledged
 * automatically. `await using` releases on scope exit.
 * @group Coordination
 */
export declare class CoordinationLease implements AsyncDisposable {
    /** @internal */
    readonly native: NativeLease;
    /** @internal */
    constructor(
    /** @internal */
    native: NativeLease);
    get resource(): ResourceKey;
    get status(): LeaseStatus;
    /**
     * The fence for a protected action, or `null` once the holder must stop.
     * Ask immediately before each action; never cache it across awaits.
     */
    fence(): CoordinationFence | null;
    /**
     * `compare_and_set` under the current fence. Throws
     * {@link CoordinationRejectedError} on a typed rejection.
     */
    compareAndSet(expectedValueRevision: number, newValue: Uint8Array | string): Promise<MutationReply>;
    /** Graceful release. Idempotent. */
    release(): Promise<void>;
    /**
     * Atomic final handoff: write `finalValue` and release together, or
     * neither. Throws {@link CoordinationRejectedError} on a typed rejection.
     */
    releaseWithValue(expectedValueRevision: number, finalValue: Uint8Array | string): Promise<MutationReply>;
    [Symbol.asyncDispose](): Promise<void>;
}
/** Options for {@link CoordinationClient.connect}. @group Coordination */
export interface CoordinationClientOptions {
    /**
     * Open member tickets — routing hints only (any address material is
     * registered as a dialling hint; a credential-bearing ticket is refused).
     */
    seedTickets?: string[];
    /** Durable journal directory. Persist it together with the node identity. */
    journalDir: string;
}
/** Options for {@link CoordinationReadClient.connect}. @group Coordination */
export interface CoordinationReadClientOptions {
    seedTickets?: string[];
}
/** Options for {@link CoordinationReadClient.auditStream}. @group Coordination */
export interface AuditStreamOptions {
    /** Start strictly after this log id (default: the oldest retained row). */
    after?: LogId;
    /** Stop after this many rows (default: the end of retained history). */
    limit?: number;
    /** Rows per request, 1..=10 000 (default 1 000). */
    pageSize?: number;
}
/** The §5.2 hard cap on one `audit_stream` request. @group Coordination */
export declare const MAX_AUDIT_PAGE = 10000;
/**
 * Linearizable reads and status — no journal, no mutation.
 * @group Coordination
 */
export declare class CoordinationReadClient {
    /** @internal */
    readonly native: NativeReadClient;
    /** @internal */
    constructor(
    /** @internal */
    native: NativeReadClient);
    /** Open a read-only client for `groupId` (hex) on `node`. */
    static connect(node: Node, groupId: string, options?: CoordinationReadClientOptions): Promise<CoordinationReadClient>;
    /** The committed row at a leader-barriered cut. */
    readLinearizable(resource: ResourceKeyInput): Promise<ResourceSnapshot>;
    /** A resource's committed ACL (administrator). */
    inspectAcl(resource: ResourceKeyInput): Promise<AclStatus>;
    /** The delegated administrator set (administrator). */
    inspectAdmins(): Promise<AdminStatus>;
    /** One membership intent's status, or the active one (administrator). */
    membershipStatus(operationId?: string): Promise<MembershipStatus>;
    /** The S4-STATUS-CUT group status (administrator). */
    groupStatus(): Promise<GroupStatus>;
    /** Client-session diagnostics (never authority to reassign a sequence). */
    probeClient(targetNodeId: NodeId | string, targetClientId: string): Promise<ClientProbe>;
    /** One validated `audit_stream` request: up to `limit` rows after `after`. */
    auditPage(after: LogId | undefined, limit: number): Promise<AuditRecord[]>;
    /**
     * Retained audit rows in ascending log order (administrator), paged.
     * Each page is validated in Rust (envelope, bound, strict ascent).
     */
    auditStream(options?: AuditStreamOptions): AsyncGenerator<AuditRecord, void, undefined>;
    /** The canonical recovery export, verified against its manifest, in memory. */
    recoveryExport(): Promise<{
        manifest: ExportManifest;
        body: Uint8Array;
    }>;
    /** Stream the export into `path` (renamed into place only once verified). */
    recoveryExportToFile(path: string): Promise<ExportManifest>;
}
/**
 * The durable, journaled coordination client — the only way to mutate.
 * Binds the node's identity to one group and owns the journal's lifetime
 * lock until {@link close} (also `await using`).
 * @group Coordination
 */
export declare class CoordinationClient implements AsyncDisposable {
    /** @internal */
    readonly native: NativeClient;
    /** @internal */
    constructor(
    /** @internal */
    native: NativeClient);
    /**
     * Open the durable client for `groupId` (hex) on `node`. Fails with
     * {@link CoordinationJournalLockedError} if the journal is held elsewhere.
     */
    static connect(node: Node, groupId: string, options: CoordinationClientOptions): Promise<CoordinationClient>;
    /** The group this client is bound to (hex). */
    get groupId(): string;
    /** This client's actor identity, as the group authenticates it. */
    get localId(): NodeId;
    get closed(): boolean;
    /** The journal's current client id (hex). Diagnostic only. */
    clientId(): Promise<string>;
    /**
     * The result a previous run resolved and never acknowledged, if any.
     * Call on startup, before any mutation.
     */
    unacknowledged(): Promise<ResolvedMutation | null>;
    /**
     * Drive any half-finished request from a previous run to resolution.
     * `null` means the journal is ready for new mutations.
     */
    resume(): Promise<ResolvedMutation | null>;
    /** `acquire` (§5.2 code 1). */
    acquire(resource: ResourceKeyInput, ttlMs: number): Promise<ResolvedMutation>;
    /** `renew` (§5.2 code 2). */
    renew(fence: CoordinationFence): Promise<ResolvedMutation>;
    /** `compare_and_set` (§5.2 code 3): fence + expected value revision. */
    compareAndSet(fence: CoordinationFence, expectedValueRevision: number, newValue: Uint8Array | string): Promise<ResolvedMutation>;
    /** `release` (§5.2 code 4). */
    release(fence: CoordinationFence): Promise<ResolvedMutation>;
    /** `release_with_value` (§5.2 code 5): the atomic final-value handoff. */
    releaseWithValue(fence: CoordinationFence, expectedValueRevision: number, finalValue: Uint8Array | string): Promise<ResolvedMutation>;
    /** `revoke` (§5.2 code 6); unconditional unless `expectedEpoch` is given. */
    revoke(resource: ResourceKeyInput, options?: {
        expectedEpoch?: number;
    }): Promise<ResolvedMutation>;
    /** `set_grant` (§5.2 code 7): exact {@link CoordinationRights} for one node. */
    setGrant(resource: ResourceKeyInput, targetNodeId: NodeId | string, rights: number, expectedAclRevision: number): Promise<ResolvedMutation>;
    /** `set_admin` (§5.2 code 8). */
    setAdmin(targetNodeId: NodeId | string, enabled: boolean, expectedAdminRevision: number): Promise<ResolvedMutation>;
    /** `change_membership` (§5.2 code 9) — validated against a fresh status cut first. */
    changeMembership(change: MembershipChange): Promise<ResolvedMutation>;
    /** `cancel_membership` (§5.2 code 11). */
    cancelMembership(operationId: string, expectedPhaseCode: number): Promise<ResolvedMutation>;
    /** Retire one of this actor's *other* client ids (operational cleanup). */
    retireOtherClient(targetClientId: string): Promise<RetireReply>;
    /**
     * One committed acquire; on grant, Rust renews in the background and the
     * fence stops at the self-limit (see {@link CoordinationLease}).
     */
    acquireLease(resource: ResourceKeyInput, options?: LeaseOptions): Promise<CoordinationLeaseOutcome>;
    /** The read/status surface, sharing this client's routing. */
    reads(): CoordinationReadClient;
    /**
     * Release the journal lock. Outstanding {@link ResolvedMutation} and
     * {@link CoordinationLease} handles become inert (unacknowledged results
     * stay journaled for the next open). Idempotent.
     */
    close(): void;
    [Symbol.asyncDispose](): Promise<void>;
}
/** One eligible node, optionally with the seed material to join it. @group Coordination */
export interface PlacementCandidate {
    nodeId: string;
    memberSeed?: MemberSeed;
}
/** The application-owned placement policy (§7.7.1). @group Coordination */
export interface PlacementPolicy {
    revision: number;
    /** BLAKE3 of the application's canonical policy record (hex). */
    digest: string;
    authorityPublicKey: string;
    authorityDomain: string;
    targetVoters: number;
    targetRetainedLearners: number;
    eligible: PlacementCandidate[];
    pinnedVoters?: string[];
    excluded?: string[];
    minimumSeparatedVoterPairs?: number;
    replacementGraceMs?: number;
    allowHealthyRebalance?: boolean;
}
/** One planning input (membership facts usually from `groupStatus()`). @group Coordination */
export interface PlacementInput {
    groupId: string;
    genesisHash: string;
    deploymentProfileCode: number;
    membershipLogId?: LogId;
    currentVoters: string[];
    currentLearners?: string[];
    activeMembershipIntent?: boolean;
    graceCrossedMembers?: string[];
    policy: PlacementPolicy;
}
/** A complete desired membership, ready for `changeMembership`. @group Coordination */
export interface PlacementPlan {
    desiredVoters: string[];
    retainedLearners: string[];
    memberSeeds: MemberSeed[];
    expectedMembershipLogId?: LogId;
    separation: SeparationSummary;
}
/** The planner's answer (§7.7.2). @group Coordination */
export type PlacementRecommendation = {
    kind: 'stable';
    separation: SeparationSummary;
} | {
    kind: 'degraded';
    why: string;
    separation: SeparationSummary;
} | {
    kind: 'converging';
} | {
    kind: 'needs_provisioning';
    candidates: string[];
    desiredVoters: string[];
    retainedLearners: string[];
} | {
    kind: 'insufficient_evidence';
    missing: string;
} | {
    kind: 'invalid_policy';
    why: string;
} | {
    kind: 'plan';
    plan: PlacementPlan;
};
/**
 * §7.7.2's pure, deterministic voter placement planner: local advice only.
 * `topology` comes from `node.topology().snapshot()`. Submit a `plan` with
 * {@link CoordinationClient.changeMembership} plus a fresh `operationId`.
 * @group Coordination
 */
export declare function placementPlan(input: PlacementInput, topology: TopologySnapshot): PlacementRecommendation;
/** A fresh random 16-byte membership operation id (hex). @group Coordination */
export declare function newOperationId(): string;
/**
 * The application's verified placement policy record, re-read at every
 * observation (a changed revision / digest between planning and submission
 * discards the plan). Rust reads it synchronously on a worker thread, so
 * answer promptly.
 * @group Coordination
 */
export interface PlacementPolicySource {
    policy(ctx: UpcallContext): Promise<PlacementPolicy> | PlacementPolicy;
}
/** The idempotency tuple of one provisioning call (§7.7.3 step 4). @group Coordination */
export interface ProvisionRequest {
    groupId: string;
    /** Hex. */
    policyDigest: string;
    membershipLogId?: LogId;
    /** The candidate to provision (hex). */
    nodeId: string;
}
/**
 * The application's provisioner: start (or find) a persistent-identity Join
 * candidate for `request.nodeId` and return its seed. The same tuple may
 * arrive again (after a timeout); return the same candidate.
 * @group Coordination
 */
export interface PlacementProvisioner {
    provision(request: ProvisionRequest, ctx: UpcallContext): Promise<MemberSeed> | MemberSeed;
}
/** A serialized shared topology view (what a {@link TopologySource} returns). @group Coordination */
export interface TopologyView {
    clusters: ClusterView[];
    /** Corroborated far pairs (hex ids). */
    farPairs?: Array<[string, string]>;
    /** Separation-coverage rule the view was derived under (default 0). */
    separationCoverage?: number;
}
/** One atomic topology observation per call. @group Coordination */
export interface TopologySource {
    snapshot(ctx: UpcallContext): Promise<TopologyView> | TopologyView;
}
/** What one reconciliation pass did (§7.7.3). @group Coordination */
export interface PlacementReport {
    policyRevision: number;
    /** Hex; all zeros when no policy was read. */
    policyDigest: string;
    membershipLogId?: LogId;
    currentVoters: string[];
    currentLearners: string[];
    selectedVoters: string[];
    selectedLearners: string[];
    graceCrossedMembers: string[];
    separation?: SeparationSummary;
    /** The membership operation this pass submitted or found pending (hex). */
    pendingOperationId?: string;
    reason: string;
}
/** Options for {@link PlacementManager}. @group Coordination */
export interface PlacementManagerOptions {
    policy: PlacementPolicySource;
    provisioner: PlacementProvisioner;
    /** The node's own view (`node.topology()`, after `enableShared`) or a JavaScript source. */
    topology: Topology | TopologySource;
    /** The table to answer on (default: a private one, closed by `close()`). */
    upcalls?: Upcalls;
}
/**
 * §7.7.3's placement manager. Runs **beside an application administrator**
 * (its client needs the administrator predicate to submit): each
 * {@link reconcile} delivers any journalled retry first, reads one
 * linearizable status cut, takes one topology snapshot, plans, provisions
 * missing seeds through your provisioner, then re-observes and submits only
 * if nothing moved. Membership changes only through the client's durable
 * journal. Your providers run over upcalls; one that throws or times out
 * rejects that pass.
 * @group Coordination
 */
export declare class PlacementManager implements Disposable {
    /** @internal */
    readonly native: import('@aster-rpc/transport').CoordinationPlacementManager;
    private readonly table;
    private readonly owned;
    private readonly removers;
    constructor(client: CoordinationClient, options: PlacementManagerOptions);
    /** The table the providers answer on. */
    get upcalls(): Upcalls;
    /** Run one full reconciliation pass (passes are serialized). */
    reconcile(): Promise<PlacementReport>;
    /** Remove the provider handlers (and close a private table). */
    close(): void;
    [Symbol.dispose](): void;
}
//# sourceMappingURL=coordination.d.ts.map