//go:build cgo

package aster

/*
#include <stdint.h>
#include <stdlib.h>

#include "aster_ffi.h"
*/
import "C"

import (
	"context"
	"errors"
	"fmt"
	"iter"
	"log/slog"
	"sort"
	"strconv"
	"strings"
	"sync"
	"sync/atomic"
	"time"
	"unsafe"
)

// ServerOptions configure StartServer.
type ServerOptions struct {
	// Config is the node configuration (zero value = Rust defaults). With
	// enrollment configured (Config.IsEnrollmentEnabled: [trust] and
	// [enrollment], ASTER_ENROLLMENT_*), the server admits only nodes
	// holding a credential from Config's root, and each peer's verified
	// claims become the roles Requires checks, on every call (design §15).
	// Without it the node is open: there is no "allow all" switch.
	Config AsterConfig
	// Services to serve.
	Services []*Service
	// Codec for payloads (default: a ForyCodec; service types are registered on it).
	Codec Codec
	// Gate is an explicit Gate-0 policy (an escape hatch; Rust's Gate0).
	// Default: none, so an unenrolled server is open and an enrolled one is
	// guarded by Enrollment. Setting it with enrollment configured is an
	// error.
	Gate *Gate
	// StrictAdmissionGate enforces outbound admission in the transport core
	// (C ABI 9.36): the server's dials to peers the gate does not admit are
	// refused before any packet is sent, on every ALPN except the admission
	// ALPNs, independently of the admission hook loop. When Gate is also set
	// it must be the same Gate, so one admitted-peer store feeds both.
	// Setting it with enrollment configured is an error (enrollment decides
	// admission).
	StrictAdmissionGate *Gate
	// EnrollmentPolicy overrides Config.Enrollment.Policy, and
	// EnrollmentRoles Config.Enrollment.Roles (Rust
	// AsterServerBuilder::enrollment_policy / enrollment_roles). Enablement
	// still comes from Config.
	EnrollmentPolicy *Policy
	EnrollmentRoles  *RoleMapping
	// LeaseGrantor, if set, serves aster.lease.Grantor (Rust
	// aster::rpc::lease::LeaseGrantor): the designated serialization point
	// other nodes acquire leases through (AsterClient.LeaseGrantor).
	LeaseGrantor *LeaseGrantor
	// Interceptors run OnRequest (with the raw first request payload) before
	// every handler; an error rejects the call (an *RpcError keeps its code).
	// Gate 3 (Requires) already ran in Rust.
	Interceptors []Interceptor
	// RingCapacity sizes the dispatch event ring (default 256).
	RingCapacity uint32
	// HandlerTimeout caps every call (Rust ends it with DEADLINE_EXCEEDED).
	// 0 = Rust's default (300 s); negative = no cap.
	HandlerTimeout time.Duration
	// MaxSessionsPerConnection caps session-scoped sessions per connection
	// (default 1024; enforced in Rust: RESOURCE_EXHAUSTED).
	MaxSessionsPerConnection int
	// ResponseBufferBytes caps the encoded response bytes one served call may
	// hold queued or in flight in the transport writer, overriding
	// Config.ResponseBufferBytes (Rust AsterServerBuilder::
	// response_buffer_bytes). 0 = the Config value, else the built-in 128 MiB.
	// A method's ResponseBufferBytes option may tighten it; the tighter wins.
	ResponseBufferBytes uint64
	// DisableNodeInfo stops serving the baseline aster.ops.NodeInfo service.
	DisableNodeInfo bool
	// Topology explicitly serves the baseline aster.net.Topology service.
	// Config.EnableMonitoring must be true. Default false reveals no topology RPC.
	Topology bool
	// TopologyRequirement is enforced natively before topology RPC handlers.
	TopologyRequirement *Requirement
	// OnConnectionClosed, if set, runs on the poll goroutine when a peer
	// connection closes (drop per-connection state). Must not block.
	OnConnectionClosed func(connectionID uint64, peerID string)
	// OnNonRPC, if set, receives (on its own goroutine) every accepted
	// connection on an ALPN of Config.ALPNs other than aster/1 that Rust does
	// not serve itself; the handler owns conn and must Close it. Default:
	// closed.
	OnNonRPC func(alpn string, conn *Connection)
	// Logger receives the server's own messages, such as response failures
	// (default: the logger set with SetLogger, else slog.Default()). Rust log
	// records go to SetLogger's logger.
	Logger *slog.Logger
	// AcceptOnBehalfOf, if set, overrides Config.Identity.AcceptOnBehalfOf
	// (Rust AsterServerBuilder::accept_on_behalf_of): accept calls an edge
	// holding GatewayRole makes on behalf of a user. aster.ops.NodeConfig
	// can still override it remotely unless Config.RemoteConfig locks
	// "identity".
	AcceptOnBehalfOf *bool
	// AuditOutbox, if set, durably records every aster.ops.NodeConfig set
	// and clear (Rust AsterServerBuilder::audit_outbox). The caller keeps
	// owning it; close it after the server.
	AuditOutbox *AuditOutbox
	// Health, if set, starts an ops listener (/healthz, /readyz, /metrics)
	// for the server's node and ties its readiness to the server: ready once
	// the server serves, not ready first on Close. Reach it with
	// AsterServer.Health. Nil = the listener Config asks for (HealthPort /
	// HealthEnabled, i.e. ASTER_HEALTH_* or [health]), if any.
	Health *HealthConfig
	// Expose, if set, serves an Expose registry on its ALPN from the
	// server's accept loop (ABI 9.3, aster_server_set_expose; Rust
	// AsterServerBuilder::with_expose). See ServerExpose.
	Expose *ServerExpose
}

// ServerExpose serves an Expose registry on a non-RPC ALPN from the server:
// the ALPN is added to the node's ALPNs and its connections are fed to the
// registry in Rust (they never reach OnNonRPC), and the registry's node-wide
// targets are advertised as the pseudo-services "http:<id>": listed in
// NodeInfo aster.services and, with Config.Connect.Registry set, leased
// there (contract id "http", version 0, this ALPN), following expose and
// unexpose live. Being listed grants nothing: each target's authorizer still
// checks every tunnel. Reach the registry with AsterServer.Expose; the
// server closes it.
type ServerExpose struct {
	// ALPN the registry is served on (required; not aster/1).
	ALPN string
	// Setup, if set, runs on the new registry before the server starts
	// (ExposeHTTP, ExposeSocket, ...). Targets can also be added later.
	Setup func(*Expose) error
}

// AsterServer serves Services over aster/1 through Rust's aster::rpc::Server
// (ABI 3.5 dynamic dispatch): Rust decodes headers, routes, enforces Gate 3
// (Requires), sessions, deadlines and frame limits, and serves NodeInfo; Go
// runs the handlers. Every call ends with exactly one AEv1 RpcStatus: a
// handler error becomes its *RpcError code, a context deadline
// DEADLINE_EXCEEDED, anything else INTERNAL.
//
//	srv, err := aster.StartServer(ctx, aster.ServerOptions{Config: cfg, Services: []*aster.Service{svc}})
//	defer srv.Close()
//	ticket, err := srv.Ticket(ctx)
type AsterServer struct {
	node     *Node
	gate     *Gate
	ds       *dispatchServer
	codec    Codec
	byIndex  []*Service // service_idx -> service
	icpts    []Interceptor
	onClosed func(uint64, string)
	onNonRPC func(string, *Connection)
	logger   *slog.Logger
	health   *HealthServer
	expose   *Expose
	issuer   *EnrollmentIssuer
	grantor  *grantorBackend
	props    nodeProps

	ctx     context.Context
	cancel  context.CancelFunc
	pollWG  sync.WaitGroup
	calls   sync.WaitGroup
	closing atomic.Bool
	closeMu sync.Mutex

	// mu guards cancels and sessions.
	mu sync.Mutex
	// cancels: each live call's context cancel, fired on CANCELLED.
	cancels map[uint64]callCancel
	// sessions: Rust session_key -> instance record (created on the poll
	// goroutine ahead of the session's SESSION_CLOSED).
	sessions map[uint64]*sessionRecord
	// peers caches the peer id per connection (poll goroutine only).
	peers map[uint64]string

	// chanMu guards the outbound channel (Channel) and its client view.
	chanMu   sync.Mutex
	outbound *RpcConnection
	outView  *AsterClient
}

const pollBatch = 64

// StartServer starts a node and serves opts.Services on it.
func StartServer(ctx context.Context, opts ServerOptions) (*AsterServer, error) {
	seen := make(map[string]bool, len(opts.Services))
	jsons := make([]string, 0, len(opts.Services))
	for _, s := range opts.Services {
		key := s.Name + "@" + strconv.Itoa(int(s.Version))
		if seen[key] {
			return nil, fmt.Errorf("service %s v%d registered twice: %w", s.Name, s.Version, ErrInvalidArgument)
		}
		seen[key] = true
		if s.Scope == ScopeSession && s.newSession == nil {
			return nil, fmt.Errorf("service %s: session-scoped services need a factory (NewSessionService): %w", s.Name, ErrInvalidArgument)
		}
		s.lower()
		if s.contractEr != nil {
			return nil, fmt.Errorf("service %s: %w", s.Name, s.contractEr)
		}
		jsons = append(jsons, s.dynJSON)
	}
	codec := opts.Codec
	if codec == nil {
		codec = NewForyCodec()
	}
	if fc, ok := codec.(*ForyCodec); ok {
		for _, s := range opts.Services {
			if err := s.RegisterTypes(fc); err != nil {
				return nil, err
			}
		}
	}

	cfg := opts.Config
	if opts.EnrollmentPolicy != nil {
		cfg.Enrollment.Policy = opts.EnrollmentPolicy
	}
	if opts.EnrollmentRoles != nil {
		cfg.Enrollment.Roles = *opts.EnrollmentRoles
	}
	gate := opts.Gate
	fail := func(err error) (*AsterServer, error) { return nil, err }
	alpns := []string{AsterALPN}
	if opts.Expose != nil {
		if opts.Expose.ALPN == "" || opts.Expose.ALPN == AsterALPN {
			return fail(fmt.Errorf("ServerExpose.ALPN must be a non-RPC ALPN: %w", ErrInvalidArgument))
		}
		alpns = append(alpns, opts.Expose.ALPN)
	}
	node, err := startNode(ctx, cfg, NodeOptions{Gate: gate, StrictAdmissionGate: opts.StrictAdmissionGate, ExtraALPNs: alpns}, enrollmentSideServer)
	if err != nil {
		return fail(err)
	}
	var issuer *EnrollmentIssuer
	if e := node.Enrollment(); e != nil {
		st, err := e.Status()
		if err != nil {
			_ = node.Close()
			return fail(err)
		}
		if st.Issuer != "" {
			issuer = &EnrollmentIssuer{e: e}
		}
	}
	var grantor *grantorBackend
	if opts.LeaseGrantor != nil {
		if grantor, err = opts.LeaseGrantor.backend(node.Runtime()); err != nil {
			_ = node.Close()
			return fail(err)
		}
	}
	var expose *Expose
	// After this point a failure releases the grantor's table and the
	// expose registry before the node (and the node's runtime).
	fail = func(err error) (*AsterServer, error) {
		if grantor != nil {
			grantor.close()
		}
		if expose != nil {
			_ = expose.Close()
		}
		_ = node.Close()
		return nil, err
	}
	if opts.Expose != nil {
		if expose, err = NewExpose(node); err != nil {
			return fail(err)
		}
		if opts.Expose.Setup != nil {
			if err := opts.Expose.Setup(expose); err != nil {
				return fail(err)
			}
		}
	}
	EnsureObservability()
	var health *HealthServer
	healthCfg := opts.Health
	if healthCfg == nil && opts.Config.IsHealthEnabled() {
		healthCfg = &HealthConfig{Host: opts.Config.HealthHost, Port: opts.Config.HealthPort}
	}
	if healthCfg != nil {
		if health, err = StartHealth(node, healthCfg); err != nil {
			return fail(err)
		}
	}
	settings := serverSettings{
		health:              health,
		disableNodeInfo:     opts.DisableNodeInfo,
		topology:            opts.Topology,
		topologyRequirement: opts.TopologyRequirement,
		ringCapacity:        opts.RingCapacity,
		leaseGrantor:        opts.LeaseGrantor,
		grantor:             grantor,
		acceptOnBehalfOf:    opts.AcceptOnBehalfOf,
		responseBufferBytes: opts.ResponseBufferBytes,
		auditOutbox:         opts.AuditOutbox,
		expose:              expose,
	}
	if opts.Expose != nil {
		settings.exposeALPN = opts.Expose.ALPN
	}
	if opts.MaxSessionsPerConnection > 0 {
		settings.maxSessionsPerConnection = uint64(opts.MaxSessionsPerConnection)
	}
	switch {
	case opts.HandlerTimeout < 0:
		settings.setHandlerTimeout, settings.handlerTimeoutMs = true, 0
	case opts.HandlerTimeout > 0:
		settings.setHandlerTimeout = true
		settings.handlerTimeoutMs = uint64(max(opts.HandlerTimeout.Milliseconds(), 1))
	}
	ds, err := startDispatchServer(node, jsons, settings)
	if err != nil {
		if health != nil {
			_ = health.Stop()
		}
		return fail(err)
	}
	logger := opts.Logger
	if logger == nil {
		logger = currentLogger()
	}
	sctx, cancel := context.WithCancel(context.Background())
	s := &AsterServer{
		node: node, gate: gate, ds: ds, codec: codec, issuer: issuer, grantor: grantor,
		byIndex: append([]*Service(nil), opts.Services...), icpts: opts.Interceptors,
		onClosed: opts.OnConnectionClosed, onNonRPC: opts.OnNonRPC,
		logger: logger, health: health, expose: expose, ctx: sctx, cancel: cancel,
		cancels: map[uint64]callCancel{}, sessions: map[uint64]*sessionRecord{},
		peers: map[uint64]string{},
	}
	s.pollWG.Add(1)
	go s.pollLoop()
	return s, nil
}

// Expose is the registry ServerOptions.Expose serves (nil if none). Targets
// exposed or unexposed on it are listed and leased as "http:<id>" live.
func (s *AsterServer) Expose() *Expose { return s.expose }

// Health is the ops listener started from ServerOptions.Health (nil if none).
func (s *AsterServer) Health() *HealthServer { return s.health }

// Node is the server's node.
func (s *AsterServer) Node() *Node { return s.node }

// Gate is the explicit Gate-0 policy (ServerOptions.Gate), or nil.
func (s *AsterServer) Gate() *Gate { return s.gate }

// Enrollment is the Enrollment installed from Config (nil when enrollment
// is off). Roles and revocations need nothing from it; it is for audit,
// checks and revocation events.
func (s *AsterServer) Enrollment() *Enrollment { return s.node.Enrollment() }

// Issuer is the delegated issuer the server runs when
// Config.Enrollment.IssuerDelegationFile is set (nil otherwise). It already
// serves renewals; use Issue to enroll new nodes.
func (s *AsterServer) Issuer() *EnrollmentIssuer { return s.issuer }

// LeaseSerializer is the serialization point behind ServerOptions.LeaseGrantor
// (nil without one): the grantor's own rows, for snapshots and for
// co-located holders on this node.
func (s *AsterServer) LeaseSerializer() *LeaseSerializerHandle {
	if s.grantor == nil {
		return nil
	}
	return s.grantor.serializer
}

// NodeID is the server's node id (64 hex).
func (s *AsterServer) NodeID() (string, error) { return s.node.NodeID() }

// Ticket returns an aster1 ticket for the server (waits up to 5 s for direct
// addresses).
func (s *AsterServer) Ticket(ctx context.Context) (string, error) {
	return s.node.Ticket(ctx, 5*time.Second)
}

// SetPeerAttributes sets the attributes Gate 3 checks Requires against for
// calls from peer (64-hex node id), and that handlers see in
// CallInfo.Attributes. Empty or nil clears them.
//
// With enrollment configured, the credential sets the maximum and runtime
// settings can only restrict: a peer with a live enrollment session takes
// its roles from its credential ([enrollment.roles]), so setting aster.role
// for it fails with INVALID_ARGUMENT (narrow it with RestrictPeerRoles);
// other keys apply, and the credential's attributes win on a clash. For a
// peer without a session (no enrollment, or a custom gate) these attributes,
// aster.role included, apply as given.
func (s *AsterServer) SetPeerAttributes(peer string, attributes map[string]string) error {
	entries := make([]MetadataEntry, 0, len(attributes))
	for k, v := range attributes {
		entries = append(entries, MetadataEntry{k, v})
	}
	sort.Slice(entries, func(i, j int) bool { return entries[i].Key < entries[j].Key })
	return s.ds.setPeerAttributes(peer, encodeKV(entries))
}

// RestrictPeerRoles narrows an enrolled peer's roles to roles intersected
// with its credential roles, from its next call (calls in flight are not
// interrupted). A role the credential lacks is never granted; an empty
// roles list refuses every role-gated call. It replaces an earlier
// restriction, survives renewals of the same credential subject, and ends
// with the peer's enrollment session (revocation, eviction, expiry). Fails
// with NOT_FOUND when peer has no live enrollment session.
func (s *AsterServer) RestrictPeerRoles(peer string, roles []string) error {
	return s.ds.restrictPeerRoles(peer, strings.Join(roles, ","))
}

// ClearPeerRestriction removes peer's role restriction; its credential
// roles apply again from its next call.
func (s *AsterServer) ClearPeerRestriction(peer string) error {
	return s.ds.clearPeerRestriction(peer)
}

// LiveCalls is the number of calls in Rust's call table (diagnostics).
func (s *AsterServer) LiveCalls() uint64 { return s.ds.liveCalls() }

// QueueFullHits counts responses that hit a full response queue and waited
// for capacity.
func (s *AsterServer) QueueFullHits() uint64 { return s.ds.queueFullHits.Load() }

// Close stops dispatching, cancels in-flight handlers (their contexts end),
// waits for them, then destroys the dispatch server and closes the node and
// owned gate. Session instances still open are closed.
func (s *AsterServer) Close() error {
	s.closeMu.Lock()
	defer s.closeMu.Unlock()
	if s.closing.Swap(true) {
		return nil
	}
	s.cancel()
	s.pollWG.Wait()
	// A client-stream / bidi handler blocked on its next request returns
	// once the connection closes, so bound the wait before tearing down.
	callsDone := make(chan struct{})
	go func() { s.calls.Wait(); close(callsDone) }()
	select {
	case <-callsDone:
	case <-time.After(2 * time.Second):
	}
	s.closeChannel()
	err := s.ds.destroy() // clears the attached listener's ready flag first
	if s.health != nil {
		err = errors.Join(err, s.health.Stop())
	}
	s.mu.Lock()
	sessions := s.sessions
	s.sessions = map[uint64]*sessionRecord{}
	s.mu.Unlock()
	for _, rec := range sessions {
		rec.close()
	}
	if s.grantor != nil {
		s.grantor.close()
	}
	if s.expose != nil {
		err = errors.Join(err, s.expose.Close())
	}
	err = errors.Join(err, s.node.Close())
	select { // the closed connections end any remaining request waits
	case <-callsDone:
	case <-time.After(2 * time.Second):
	}
	return err
}

func (s *AsterServer) pollLoop() {
	defer s.pollWG.Done()
	buf := (*C.aster_dispatch_event_t)(C.calloc(pollBatch, C.size_t(unsafe.Sizeof(C.aster_dispatch_event_t{}))))
	if buf == nil {
		panic("aster: calloc failed")
	}
	defer C.free(unsafe.Pointer(buf))
	for !s.closing.Load() {
		for _, ev := range s.ds.poll(buf, pollBatch, 100) {
			s.onEvent(&ev)
		}
	}
}

func (s *AsterServer) onEvent(ev *C.aster_dispatch_event_t) {
	switch ev.kind {
	case dispatchEventCall:
		s.onCall(ev)
	case dispatchEventResponseWritable:
		s.ds.capacityEvent(uint64(ev.call_id), true)
	case dispatchEventResponseClosed:
		s.ds.capacityEvent(uint64(ev.call_id), false)
	case dispatchEventCancelled:
		// Peer cancel (no trailer), deadline / corrupt request (Rust already
		// answered): end the handler's context.
		s.mu.Lock()
		cc, ok := s.cancels[uint64(ev.call_id)]
		s.mu.Unlock()
		if !ok {
			break
		}
		if ev.reason == C.ASTER_CANCEL_REASON_DEADLINE && !cc.deadline.IsZero() {
			// The handler's context carries the same deadline: let it end
			// that way (ctx.Err() == DeadlineExceeded, not Canceled), with
			// a backstop should the local clock lag Rust's.
			time.AfterFunc(time.Until(cc.deadline)+deadlineCancelGrace, cc.cancel)
			break
		}
		cc.cancel()
	case dispatchEventSessionClosed:
		s.mu.Lock()
		rec := s.sessions[uint64(ev.session_key)]
		delete(s.sessions, uint64(ev.session_key))
		s.mu.Unlock()
		if rec != nil {
			go rec.close()
		}
	case dispatchEventConnectionClosed:
		connID := uint64(ev.connection_id)
		peer := s.peers[connID]
		if peer == "" {
			peer = cString(ev.peer_ptr, ev.peer_len)
		}
		delete(s.peers, connID)
		s.ds.releaseBuffer(ev.buffer)
		if s.onClosed != nil {
			s.onClosed(connID, peer)
		}
	case dispatchEventNonRPC:
		alpn := cString(ev.request_ptr, ev.request_len)
		s.ds.releaseBuffer(ev.buffer)
		conn := &Connection{handle: uint64(ev.connection_handle), runtime: s.node.runtime}
		if s.onNonRPC == nil {
			_ = conn.Close("")
			return
		}
		go s.onNonRPC(alpn, conn)
	default:
		// A newer minor ABI's event kind: release what it carries.
		s.ds.releaseBuffer(ev.buffer)
	}
}

func cString(p *C.uint8_t, n C.uint32_t) string {
	if p == nil || n == 0 {
		return ""
	}
	return C.GoStringN((*C.char)(unsafe.Pointer(p)), C.int(n))
}

// inbound is one CALL event, copied out on the poll goroutine.
type inbound struct {
	callID     uint64
	svc        *Service
	method     *Method
	flags      uint32
	connID     uint64
	sessionID  int32
	deadline   time.Time
	request    []byte
	peer       string // transport peer id
	principal  string // Authenticator principal, else peer
	session    *sessionRecord
	ctx        context.Context // cancelled by the call's CANCELLED event
	cancel     context.CancelFunc
	firstIsEnd bool
}

func (s *AsterServer) onCall(ev *C.aster_dispatch_event_t) {
	in := inbound{
		callID:    uint64(ev.call_id),
		flags:     uint32(ev.flags),
		connID:    uint64(ev.connection_id),
		sessionID: int32(ev.session_id),
	}
	in.firstIsEnd = in.flags&dispatchFlagFirstIsEnd != 0
	if ev.request_len > 0 {
		in.request = C.GoBytes(unsafe.Pointer(ev.request_ptr), C.int(ev.request_len))
	}
	// peer_ptr is the principal: the Authenticator's when HAS_PRINCIPAL is
	// set (the transport peer then comes from aster_dispatch_identity), else
	// the transport peer itself.
	principal := cString(ev.peer_ptr, ev.peer_len)
	hasPrincipal := in.flags&dispatchFlagHasPrincipal != 0
	// HTTP/WT calls have connection ID zero and resolve a principal per call.
	// Only authenticated Iroh peers share a per-connection transport id cache.
	iroh := in.flags&dispatchFlagIrohAuthenticated != 0
	peer, cached := "", false
	if iroh {
		peer, cached = s.peers[in.connID]
	}
	if !cached {
		var live bool
		peer, live = resolveTransportPeer(principal, hasPrincipal, func() (string, bool) {
			return s.ds.transportPeer(in.callID)
		})
		if !live {
			// NOT_FOUND: the call left Rust's table (cancelled or past its
			// deadline) before this read, and Rust already answered it.
			// Nothing runs for it.
			s.ds.releaseBuffer(ev.buffer)
			return
		}
		if iroh {
			s.peers[in.connID] = peer
		}
	}
	if !hasPrincipal {
		principal = peer
	}
	in.peer, in.principal = peer, principal
	s.ds.releaseBuffer(ev.buffer)
	if d := int64(ev.deadline_unix_ms); d > 0 {
		in.deadline = time.UnixMilli(d)
	}

	svcIdx, methodIdx := int(ev.service_idx), int(ev.method_idx)
	if svcIdx >= len(s.byIndex) || methodIdx >= len(s.byIndex[svcIdx].order) {
		st, _ := EncodeRpcStatus(RpcStatus{Code: StatusUnimplemented, Message: fmt.Sprintf("no handler for service %d method %d", svcIdx, methodIdx)})
		_ = s.ds.respond(s.ctx, in.callID, nil, st)
		return
	}
	in.svc = s.byIndex[svcIdx]
	in.method = in.svc.order[methodIdx]
	if key := uint64(ev.session_key); key != 0 {
		s.mu.Lock()
		rec := s.sessions[key]
		if rec == nil {
			rec = &sessionRecord{factory: in.svc.newSession, info: SessionInfo{
				Service: in.svc.Name, PeerID: peer, Principal: principal, ConnectionID: in.connID, SessionID: in.sessionID,
			}}
			s.sessions[key] = rec
		}
		s.mu.Unlock()
		in.session = rec
	}
	// Every pattern, unary included: Rust delivers a client's cancel of a
	// unary call as CANCELLED{PEER} too. Registered here, ahead of the call's
	// CANCELLED event.
	in.ctx, in.cancel = context.WithCancel(s.ctx)
	if !in.deadline.IsZero() {
		cctx, ccancel := in.ctx, in.cancel
		dctx, dcancel := context.WithDeadline(cctx, in.deadline)
		in.ctx, in.cancel = dctx, func() { dcancel(); ccancel() }
	}
	s.mu.Lock()
	s.cancels[in.callID] = callCancel{cancel: in.cancel, deadline: in.deadline}
	s.mu.Unlock()
	s.calls.Add(1)
	go s.serve(in)
}

// resolveTransportPeer is a call's transport peer: the event's peer
// (principal) without HAS_PRINCIPAL, else the one aster_dispatch_identity
// reads. live is false when that read finds the call over (NOT_FOUND): the
// call is then dropped rather than reporting the principal (the user, on a
// forwarded call) as the transport peer and the actor.
func resolveTransportPeer(principal string, hasPrincipal bool, read func() (string, bool)) (peer string, live bool) {
	if !hasPrincipal {
		return principal, true
	}
	return read()
}

// callCancel ends one live call's handler context.
type callCancel struct {
	cancel   context.CancelFunc
	deadline time.Time
}

// deadlineCancelGrace: how long after its deadline a call cancelled by Rust
// for DEADLINE waits for its own context deadline before being cancelled.
const deadlineCancelGrace = 250 * time.Millisecond

func (s *AsterServer) serve(in inbound) {
	defer s.calls.Done()
	ctx := in.ctx
	if ctx == nil {
		ctx = s.ctx
	} else {
		defer func() {
			s.mu.Lock()
			delete(s.cancels, in.callID)
			s.mu.Unlock()
			in.cancel()
		}()
	}
	info := &CallInfo{
		Service: in.svc.Name, Method: in.method.Name, Pattern: in.method.Pattern,
		PeerID: in.peer, Principal: in.principal, ConnectionID: in.connID, SessionID: in.sessionID, CallID: in.callID,
		Deadline: in.deadline, IrohAuthenticated: in.flags&dispatchFlagIrohAuthenticated != 0,
		server: s,
	}
	if in.flags&dispatchFlagOnBehalfOf != 0 {
		// The gateway is the transport peer; the user is the principal. The
		// actor is the transport peer unless the library (ABI 9.18) reports
		// the forwarded actor, which differs for a caller-bound token.
		info.Actor = in.peer
		if f := s.ds.onBehalfOf(in.callID); f != nil {
			if f.Actor != "" {
				info.Actor = f.Actor
			}
			info.OnBehalfOf, info.AuthMethods, info.TokenClaims = f, f.AuthMethods, f.Claims
		}
	}
	if in.flags&dispatchFlagHasMetadata != 0 {
		info.Metadata = s.ds.kvOut(in.callID, false)
	}
	if in.flags&dispatchFlagHasAttributes != 0 {
		info.Attributes = s.ds.kvOut(in.callID, true)
	}
	if !in.deadline.IsZero() {
		var dcancel context.CancelFunc
		ctx, dcancel = context.WithDeadline(ctx, in.deadline)
		defer dcancel()
	}
	ctx = context.WithValue(ctx, callInfoKey{}, info)
	// The server span's context and the inbound baggage ride in ctx: spans and
	// logs started from a handler nest under the call, and outbound calls
	// continue the trace.
	ctx = s.ds.callTraceContext(ctx, in.callID, in.flags, info.Metadata)

	call := &serverCall{
		ds: s.ds, callID: in.callID, first: in.request, firstIsEnd: in.firstIsEnd,
		streaming: in.method.Pattern == PatternServerStream || in.method.Pattern == PatternBidiStream,
		codec:     s.codec, base: s.ctx,
	}
	err := s.intercept(info, in.method, call)
	if err == nil {
		err = invokeRecover(ctx, in.method, in.session, call)
	}
	if err == nil {
		return // the method completed the call
	}
	st := StatusFromError(err)
	if errors.Is(ctx.Err(), context.DeadlineExceeded) && s.ctx.Err() == nil {
		st = RpcStatus{Code: StatusDeadlineExceeded, Message: "deadline exceeded"}
	} else if s.ctx.Err() != nil && st.Code == StatusCancelled {
		st = RpcStatus{Code: StatusUnavailable, Message: "server shutting down"}
	}
	if err := call.complete(st); err != nil && !errors.Is(err, errCallGone) {
		s.logger.LogAttrs(ctx, slog.LevelWarn, "aster: trailer failed",
			slog.Uint64("call_id", in.callID), slog.String("service", in.svc.Name),
			slog.String("method", in.method.Name), slog.Any("error", err))
	}
}

func (s *AsterServer) intercept(info *CallInfo, m *Method, call *serverCall) error {
	if len(s.icpts) == 0 {
		return nil
	}
	md := make(map[string]string, len(info.Metadata))
	for _, e := range info.Metadata {
		md[e.Key] = e.Value
	}
	attrs := make(map[string]string, len(info.Attributes))
	for _, e := range info.Attributes {
		attrs[e.Key] = e.Value
	}
	cc := &CallContext{
		Service: info.Service, Method: info.Method, CallID: strconv.FormatUint(info.CallID, 10),
		Peer: info.Principal, Metadata: md, Attributes: attrs, IsStreaming: m.Pattern != PatternUnary,
		Pattern: m.Pattern.String(), Idempotent: m.Idempotent,
	}
	if info.SessionID != 0 {
		cc.SessionID = strconv.Itoa(int(info.SessionID))
	}
	if !info.Deadline.IsZero() {
		d := info.Deadline
		cc.Deadline = &d
	}
	_, err := ApplyRequestInterceptors(s.icpts, cc, call.first)
	return err
}

// sessionRecord holds one session's instance; the factory runs on the
// session's first call (on that call's goroutine).
type sessionRecord struct {
	mu      sync.Mutex
	factory func(SessionInfo) any
	info    SessionInfo
	inst    any
	made    bool
	closed  bool
}

func (r *sessionRecord) get() (any, error) {
	r.mu.Lock()
	defer r.mu.Unlock()
	if r.closed {
		return nil, &RpcError{Code: StatusNotFound, Message: "session closed"}
	}
	if !r.made {
		r.made = true // a panicking factory is not retried
		r.inst = r.factory(r.info)
	}
	return r.inst, nil
}

func (r *sessionRecord) close() {
	r.mu.Lock()
	r.closed = true
	inst, made := r.inst, r.made
	r.inst = nil
	r.mu.Unlock()
	if made && inst != nil {
		closeInstance(inst)
	}
}

// serverCall is one inbound call: the first request payload (already
// decompressed by Rust) and the response side. Every exit path ends it with
// exactly one RpcStatus.
type serverCall struct {
	ds         *dispatchServer
	callID     uint64
	first      []byte
	firstIsEnd bool
	streaming  bool // server-stream / bidi: the trailer is a finish
	codec      Codec
	// base is the server context: QUEUE_FULL waits end when the server stops.
	base      context.Context
	completed atomic.Bool
}

func (c *serverCall) decodeFirst(dest any) error {
	if err := c.codec.Decode(c.first, dest); err != nil {
		return &RpcError{Code: StatusInvalidArgument, Message: "decode request: " + err.Error()}
	}
	return nil
}

// requests yields every request payload of a client-stream / bidi call: the
// first (from the CALL event), then payloads pulled from Rust until the end
// of the request stream. An empty first payload (a client that sent no
// messages) is skipped.
func (c *serverCall) requests(ctx context.Context) iter.Seq2[[]byte, error] {
	return func(yield func([]byte, error) bool) {
		if len(c.first) > 0 {
			if !yield(c.first, nil) {
				return
			}
		}
		if c.firstIsEnd {
			return
		}
		for {
			if err := ctx.Err(); err != nil {
				yield(nil, err)
				return
			}
			// Bounded wait: a payload, the end of the request stream, the
			// call / connection being over, or TIMEOUT -- then ctx (cancelled
			// on a peer cancel / deadline, or by the server stopping) and the
			// call's state are checked before waiting again.
			st, payload, err := c.ds.recv(c.callID, recvSliceMs)
			if err != nil {
				yield(nil, &RpcError{Code: StatusInternal, Message: err.Error()})
				return
			}
			switch st {
			case recvEnd:
				// Rust also ends the request stream when the peer cancels
				// (FLAG_CANCEL / reset): that is not a clean end.
				if ctx.Err() != nil {
					yield(nil, ctx.Err())
				} else if c.ds.isCancelled(c.callID) {
					yield(nil, errCallGone)
				}
				return
			case recvTimeout:
				if c.ds.isCancelled(c.callID) {
					yield(nil, errCallGone)
					return
				}
				continue
			case recvGone:
				yield(nil, errCallGone)
				return
			}
			if !yield(payload, nil) {
				return
			}
		}
	}
}

func (c *serverCall) send(ctx context.Context, v any) error {
	if err := ctx.Err(); err != nil {
		return err
	}
	payload, err := c.codec.Encode(v)
	if err != nil {
		return fmt.Errorf("encode response: %w", err)
	}
	if len(payload) == 0 {
		return fmt.Errorf("encode response: empty payload: %w", ErrInvalidArgument)
	}
	return c.ds.send(c.base, c.callID, payload)
}

// respond sends the single response with an OK status (unary / client-stream).
func (c *serverCall) respond(v any) error {
	if c.completed.Swap(true) {
		return fmt.Errorf("call %d already completed", c.callID)
	}
	payload, err := c.codec.Encode(v)
	if err != nil {
		c.completed.Store(false)
		return fmt.Errorf("encode response: %w", err)
	}
	if err := c.ds.respond(c.base, c.callID, payload, nil); err != nil && !errors.Is(err, errCallGone) {
		return err
	}
	return nil
}

// complete ends the call with st (no-op once completed).
func (c *serverCall) complete(st RpcStatus) error {
	if c.completed.Swap(true) {
		return nil
	}
	var status []byte
	if st.Code != StatusOK {
		var err error
		if status, err = EncodeRpcStatus(st); err != nil {
			c.ds.abandon(c.callID)
			return err
		}
	}
	if c.streaming {
		return c.ds.finish(c.base, c.callID, status)
	}
	return c.ds.respond(c.base, c.callID, nil, status)
}

// invokeRecover resolves the session instance and runs the handler, turning
// a panic into an INTERNAL error.
func invokeRecover(ctx context.Context, m *Method, session *sessionRecord, call *serverCall) (err error) {
	defer func() {
		if r := recover(); r != nil {
			err = &RpcError{Code: StatusInternal, Message: fmt.Sprintf("handler panic: %v", r)}
		}
	}()
	if session != nil {
		inst, err := session.get()
		if err != nil {
			return err
		}
		ctx = context.WithValue(ctx, sessionKey{}, inst)
	}
	return m.invoke(ctx, call)
}
