//go:build cgo

package aster

/*
#include <stdint.h>
#include <stddef.h>
#include <stdlib.h>
#include <string.h>

#include "aster_ffi.h"
*/
import "C"

import (
	"context"
	"errors"
	"fmt"
	"io"
	"iter"
	"math"
	"sync"
	"sync/atomic"
	"time"
	"unsafe"
)

// CallOption configures one RPC call (Rust's CallOptions: deadline,
// metadata, session id). The deadline is the earliest of ctx's deadline and
// any WithDeadline / WithTimeout: Rust enforces it client-side
// (DEADLINE_EXCEEDED) and sends it rounded up to whole seconds. Every
// pattern takes them: Call, CallServerStream, CallClientStream,
// CallBidiStream and OpenBidiStream.
type CallOption func(*callOptions)

type callOptions struct {
	metadata     []MetadataEntry
	sessionID    uint32
	sessionDead  func() error // Option's check: non-nil error once the session is closed
	version      int32
	interceptors []Interceptor
	idempotent   *bool
	deadline     time.Time      // zero: none
	timeout      *time.Duration // nil: none; measured from the call's start
	onBehalfOf   string         // WithOnBehalfOf's token (also in metadata)
	selector     string         // WithSelector: narrows the node choice
	report       *CallReport    // WithReport: filled by the call
}

// WithDeadline ends the call at t (DEADLINE_EXCEEDED) unless ctx ends it
// sooner. The earliest of several deadlines applies.
func WithDeadline(t time.Time) CallOption {
	return func(o *callOptions) {
		if o.deadline.IsZero() || t.Before(o.deadline) {
			o.deadline = t
		}
	}
}

// WithTimeout ends the call d after it starts (DEADLINE_EXCEEDED) unless ctx
// ends it sooner. The smallest of several timeouts applies.
func WithTimeout(d time.Duration) CallOption {
	return func(o *callOptions) {
		if o.timeout == nil || d < *o.timeout {
			o.timeout = &d
		}
	}
}

// callContext derives the call's context from ctx and the options'
// deadline / timeout. The cancel func is never nil.
func (o *callOptions) callContext(ctx context.Context) (context.Context, context.CancelFunc) {
	d := o.deadline
	if o.timeout != nil {
		if t := time.Now().Add(*o.timeout); d.IsZero() || t.Before(d) {
			d = t
		}
	}
	if d.IsZero() {
		return ctx, func() {}
	}
	return context.WithDeadline(ctx, d)
}

// WithMetadata adds a request-metadata pair to the stream header.
func WithMetadata(key, value string) CallOption {
	return func(o *callOptions) { o.metadata = append(o.metadata, MetadataEntry{key, value}) }
}

// WithSession targets a session of a session-scoped service: id comes from
// RpcConnection.NewSessionID (0 = shared). The server creates the session on
// the first call carrying it.
func WithSession(id uint32) CallOption {
	return func(o *callOptions) { o.sessionID = id }
}

// WithSessionID is WithSession with the wire's int32 type.
func WithSessionID(id int32) CallOption {
	return func(o *callOptions) { o.sessionID = uint32(id) }
}

// WithVersion sets the service version (default 1).
func WithVersion(v int32) CallOption {
	return func(o *callOptions) { o.version = v }
}

func buildOptions(opts []CallOption) *callOptions {
	o := &callOptions{version: 1}
	for _, f := range opts {
		f(o)
	}
	return o
}

// WithInterceptors adds interceptors to this call, after the client's own
// (see WithClientInterceptors for the semantics).
func WithInterceptors(ics ...Interceptor) CallOption {
	return func(o *callOptions) { o.interceptors = append(o.interceptors, ics...) }
}

// WithIdempotent overrides whether the call is idempotent (and so may be
// retried by the core). The default is the Idempotent flag of the
// method in a Service registered with AsterClient.RegisterService, else false.
func WithIdempotent(idempotent bool) CallOption {
	return func(o *callOptions) { o.idempotent = &idempotent }
}

// WithSelector narrows the choice of node for this call, ANDed with the
// target's own selector (aster_call_options_t.selector). It applies
// to a selected channel (AsterClient.Selected); on a channel over one
// connection it is ignored.
func WithSelector(selector string) CallOption {
	return func(o *callOptions) { o.selector = selector }
}

// WithReport records which node served the call and each attempt into r
// (Rust CallOptions::report). Each call clears r first, so a report reused
// across calls holds the latest. A call on a single connection leaves it
// empty. r must stay open until the call returns.
func WithReport(r *CallReport) CallOption {
	return func(o *callOptions) { o.report = r }
}

// ClientOption configures an AsterClient or RpcConnection.
type ClientOption func(*clientOptions)

type clientOptions struct {
	interceptors        []Interceptor
	enrollmentPolicy    *Policy
	policy              *ConnectConfig
	strictAdmissionGate *Gate
}

// WithConnectPolicy sets the call policy (deadline, retry, breaker, from
// [connect]) of the channels a client or NewRpcConnection builds over one
// connection. StartClient takes it from the config's Connect already; use
// this with NewClient or NewRpcConnection. Without a policy a connection
// gets the one-node defaults: refusal and idempotent retries, no attempt
// timeout, no breaker.
func WithConnectPolicy(c ConnectConfig) ClientOption {
	return func(o *clientOptions) { o.policy = &c }
}

// WithEnrollmentPolicy judges servers' enrollment evidence with p instead of
// the configured Enrollment.Policy (Rust AsterClientBuilder::enrollment_policy).
func WithEnrollmentPolicy(p *Policy) ClientOption {
	return func(o *clientOptions) { o.enrollmentPolicy = p }
}

// WithStrictAdmissionGate enforces outbound admission in the transport core
// (C ABI 9.36): the client's dials to peers the gate does not admit are
// refused before any packet is sent, on every ALPN except the admission
// ALPNs, independently of the admission hook loop. Admit the servers the
// client connects to before the first dial. With enrollment configured this
// is an error (enrollment decides admission).
func WithStrictAdmissionGate(g *Gate) ClientOption {
	return func(o *clientOptions) { o.strictAdmissionGate = g }
}

// WithClientInterceptors sets the interceptors applied to every call of the
// client (see client_interceptors.go for the semantics: OnRequest in order,
// OnResponse in order, OnError in reverse; once per logical call).
func WithClientInterceptors(ics ...Interceptor) ClientOption {
	return func(o *clientOptions) { o.interceptors = append(o.interceptors, ics...) }
}

func buildClientOptions(opts []ClientOption) *clientOptions {
	o := &clientOptions{}
	for _, f := range opts {
		f(o)
	}
	return o
}

// AsterClient is an RPC client: a node, a codec and a cache of RpcConnections.
//
//	client, err := aster.StartClient(ctx, cfg) // cfg from ConfigFromEnv / ConfigFromTOML
//	defer client.Close()
//	conn, err := client.ConnectTicket(ctx, ticket)
//	reply, err := aster.Call[EchoRequest, EchoReply](ctx, conn, "InteropEcho", "echo", &req)
//
// With enrollment configured (cfg.IsEnrollmentEnabled) the client presents
// its credential: before its first connection to a server it enrolls over
// the reciprocal handshake (the server verifies this node, this node
// verifies the server), synchronizes the fleet namespace the server offers,
// and renews its credential from that server when the server signed it (or
// from Enrollment.RenewFrom). Its roles on the server are the ones in its
// credential (design §15.7).
type AsterClient struct {
	node         *Node
	ownsNode     bool
	codec        Codec
	interceptors []Interceptor
	enrollment   *Enrollment

	mu       sync.Mutex
	conns    map[string]*RpcConnection
	services map[string]*Service

	// selected is the peer-selection channel, set when the config has [connect].
	selected *RpcConnection

	// policy is the call policy of the channels over one connection.
	policy *ConnectConfig
}

// StartClient starts a client node from cfg (adding aster/1 to its ALPNs)
// and, when cfg enables enrollment, installs Enrollment from it: a missing
// or malformed setting fails here, naming the setting (a credential is
// required; issuer settings are refused).
func StartClient(ctx context.Context, cfg AsterConfig, opts ...ClientOption) (*AsterClient, error) {
	built := buildClientOptions(opts)
	if p := built.enrollmentPolicy; p != nil {
		cfg.Enrollment.Policy = p
	}
	node, err := startNode(ctx, cfg, NodeOptions{StrictAdmissionGate: built.strictAdmissionGate, ExtraALPNs: []string{AsterALPN}}, enrollmentSideClient)
	if err != nil {
		return nil, err
	}
	c := newClient(node, NewForyCodec(), opts)
	c.ownsNode = true
	c.enrollment = node.Enrollment()
	if cfg.Connect.isSet() {
		pol := cfg.Connect
		c.policy = &pol
	}
	if cfg.Connect.IsConfigured() {
		sel, err := c.selectChannel(cfg)
		if err != nil {
			_ = node.Close()
			return nil, err
		}
		c.selected = sel
	}
	return c, nil
}

// selectChannel opens the peer-selection channel (aster_channel_select) for
// cfg's [connect] on the client's node. The node's Enrollment, if any, admits
// each candidate on its first dial. It blocks while a configured registry
// doc is joined.
func (c *AsterClient) selectChannel(cfg AsterConfig) (*RpcConnection, error) {
	var a cArena
	defer a.free()
	native, err := cfg.toNative(&a, nil)
	defer C.aster_config_release(&native)
	if err != nil {
		return nil, err
	}
	rt := c.node.runtime
	var ch C.aster_channel_t
	if err := ffiStatus(func() C.int32_t {
		return C.aster_channel_select(C.uint64_t(rt.handle), C.uint64_t(c.node.handle), &native, &ch)
	}); err != nil {
		return nil, fmt.Errorf("aster_channel_select: %w", err)
	}
	return &RpcConnection{runtime: rt, channel: ch, codec: c.codec, interceptors: c.interceptors, client: c}, nil
}

// Selected is the client's peer-selection channel: calls made on it pick a
// node for their service from [connect] (failing over, and retrying elsewhere
// for idempotent methods), with no fixed server address. It is the same
// *RpcConnection type that Connect returns, so Call, CallServerStream,
// generated clients and every CallOption work on it. It is nil when the
// config had no [connect]. The client owns it; Close frees it.
//
//	client, _ := aster.StartClient(ctx, cfg) // cfg.Connect.EndpointAddrs = [...]
//	rc := client.Selected()
//	report, _ := aster.NewCallReport()
//	defer report.Close()
//	reply, err := aster.Call[Req, Resp](ctx, rc, "Svc", "m", &req, aster.WithReport(report))
func (c *AsterClient) Selected() *RpcConnection { return c.selected }

// ExplainSelection says what selection would do for service, narrowed by
// selector ("" = none): each candidate and why it is or is not eligible. It
// dials candidates whose records the selector needs and calls nothing. The
// text holds node ids and published fields: log it, never return it to a
// remote caller. ErrInvalidArgument when the client has no [connect].
func (c *AsterClient) ExplainSelection(service, selector string) (string, error) {
	if c.selected == nil {
		return "", fmt.Errorf("explain selection: the config has no [connect]: %w", ErrInvalidArgument)
	}
	return c.selected.ExplainSelection(service, selector)
}

func newClient(node *Node, codec Codec, opts []ClientOption) *AsterClient {
	co := buildClientOptions(opts)
	return &AsterClient{
		node: node, codec: codec, interceptors: co.interceptors, policy: co.policy,
		conns: map[string]*RpcConnection{}, services: map[string]*Service{},
	}
}

// NewClient is a client on an existing node, which the caller keeps owning.
// A nil codec means a new ForyCodec.
func NewClient(node *Node, codec Codec, opts ...ClientOption) *AsterClient {
	if codec == nil {
		codec = NewForyCodec()
	}
	return newClient(node, codec, opts)
}

// Node is the client's node.
func (c *AsterClient) Node() *Node { return c.node }

// ID is this client's node id (64 hex): the identity servers see, and the
// holder for leases acquired through a grantor.
func (c *AsterClient) ID() (string, error) { return c.node.NodeID() }

// Enrollment is the Enrollment installed from the config (nil when
// enrollment is off).
func (c *AsterClient) Enrollment() *Enrollment { return c.enrollment }

// IsRenewing reports whether this client renews its credential (Rust
// AsterClient::is_renewing).
func (c *AsterClient) IsRenewing() bool {
	if c.enrollment == nil {
		return false
	}
	st, err := c.enrollment.Status()
	return err == nil && st.Renewing
}

// Codec is the client's payload codec.
func (c *AsterClient) Codec() Codec { return c.codec }

// RegisterService registers the request/response types of svc with the
// client's ForyCodec (WireTyped types are also registered on first use). It
// also tells the client each method's Idempotent flag, which decides whether
// the core may retry a call (override per call with WithIdempotent).
func (c *AsterClient) RegisterService(svc *Service) error {
	c.mu.Lock()
	c.services[svc.Name] = svc
	c.mu.Unlock()
	if fc, ok := c.codec.(*ForyCodec); ok {
		return svc.RegisterTypes(fc)
	}
	return nil
}

// Connect returns a (cached) RPC connection to addr, enrolling with it first
// when enrollment is configured. Drop a connection the server closed with
// Reconnect.
func (c *AsterClient) Connect(ctx context.Context, addr *NodeAddr) (*RpcConnection, error) {
	if addr == nil {
		return nil, fmt.Errorf("connect: nil address: %w", ErrInvalidArgument)
	}
	c.mu.Lock()
	if rc, ok := c.conns[addr.EndpointID]; ok {
		c.mu.Unlock()
		return rc, nil
	}
	c.mu.Unlock()
	if c.enrollment != nil {
		if err := c.enrollment.enroll(ctx, addr); err != nil {
			return nil, fmt.Errorf("enroll with %s: %w", addr.EndpointID, err)
		}
	}
	conn, err := c.node.Connect(ctx, addr, AsterALPN)
	if err != nil {
		return nil, err
	}
	rc, err := newConnRpc(conn, c.codec, c.interceptors, c.policy)
	if err != nil {
		_ = conn.Close("channel")
		return nil, err
	}
	rc.client = c
	c.mu.Lock()
	defer c.mu.Unlock()
	rc.client = c
	if prev, ok := c.conns[addr.EndpointID]; ok {
		_ = rc.Close()
		return prev, nil
	}
	c.conns[addr.EndpointID] = rc
	return rc, nil
}

// Reconnect drops the cached connection to addr and opens a new one (Rust
// AsterClient::reconnect).
func (c *AsterClient) Reconnect(ctx context.Context, addr *NodeAddr) (*RpcConnection, error) {
	c.mu.Lock()
	rc, ok := c.conns[addr.EndpointID]
	delete(c.conns, addr.EndpointID)
	c.mu.Unlock()
	if ok {
		_ = rc.Close()
	}
	return c.Connect(ctx, addr)
}

// ConnectTicket connects to the peer named by an aster1 ticket.
func (c *AsterClient) ConnectTicket(ctx context.Context, ticket string) (*RpcConnection, error) {
	addr, err := NodeAddrFromTicket(ticket)
	if err != nil {
		return nil, err
	}
	return c.Connect(ctx, addr)
}

// Close closes every cached connection and, if the client started it, the node.
func (c *AsterClient) Close() error {
	c.mu.Lock()
	conns := c.conns
	c.conns = map[string]*RpcConnection{}
	c.mu.Unlock()
	var err error
	for _, rc := range conns {
		_ = rc.Close()
	}
	if c.selected != nil {
		_ = c.selected.Close()
	}
	if c.ownsNode {
		err = c.node.Close()
	}
	return err
}

// RpcConnection carries RPC calls through an aster_channel_t (ABI 9.0): over
// one QUIC connection (Rust's pooled aster::rpc::RpcConnection: unary calls
// share the connection's pooled streams, streaming calls get their own), or,
// for AsterClient.Selected, over peer selection on [connect]. Safe for
// concurrent calls.
type RpcConnection struct {
	releaseConnectionOnly bool
	conn                  *Connection // nil for a selected channel
	runtime               *Runtime
	channel               C.aster_channel_t
	chanErr               error // channel creation failed (NewRpcConnection)
	closeOnce             sync.Once
	codec                 Codec
	interceptors          []Interceptor
	client                *AsterClient // idempotency lookup; nil for NewRpcConnection
}

// newConnRpc wraps conn and creates its channel once
// (aster_channel_from_connection, ABI 9.0). The channel carries the call
// policy from policy's [connect] keys (nil: the one-node defaults); its
// breaker state lives in the channel, so one channel serves every call on
// the connection.
func newConnRpc(conn *Connection, codec Codec, interceptors []Interceptor, policy *ConnectConfig) (*RpcConnection, error) {
	rc := &RpcConnection{conn: conn, runtime: conn.runtime, codec: codec, interceptors: interceptors}
	rt, h := C.uint64_t(conn.runtime.handle), C.aster_connection_t(conn.handle)
	var a cArena
	defer a.free()
	var native C.aster_config_t
	var cfgPtr *C.aster_config_t
	if policy != nil {
		cfg := AsterConfig{Connect: *policy}
		var err error
		native, err = cfg.toNative(&a, nil)
		defer C.aster_config_release(&native)
		if err != nil {
			return nil, err
		}
		cfgPtr = &native
	}
	if err := ffiStatus(func() C.int32_t { return C.aster_channel_from_connection(rt, h, cfgPtr, &rc.channel) }); err != nil {
		return nil, fmt.Errorf("aster_channel_from_connection: %w", err)
	}
	return rc, nil
}

// NewRpcConnection wraps an aster/1 connection. If its channel cannot be
// created, every call on the result fails with that error.
func NewRpcConnection(conn *Connection, codec Codec, opts ...ClientOption) *RpcConnection {
	if codec == nil {
		codec = NewForyCodec()
	}
	co := buildClientOptions(opts)
	rc, err := newConnRpc(conn, codec, co.interceptors, co.policy)
	if err != nil {
		return &RpcConnection{conn: conn, runtime: conn.runtime, chanErr: err, codec: codec, interceptors: co.interceptors}
	}
	return rc
}

// Connection is the underlying QUIC connection; nil for a selected channel.
func (rc *RpcConnection) Connection() *Connection { return rc.conn }

// Close frees the channel and closes the connection (a selected channel has
// none; AsterClient.Close frees it). Calls already running finish.
func (rc *RpcConnection) Close() error {
	rc.closeOnce.Do(func() {
		if rc.channel != 0 {
			C.aster_channel_free(rc.rt(), rc.channel)
		}
		if rc.releaseConnectionOnly && rc.conn != nil {
			C.aster_connection_free(rc.rt(), C.aster_connection_t(rc.conn.handle))
		}
	})
	if rc.releaseConnectionOnly {
		return nil
	}
	if rc.conn == nil {
		return nil
	}
	return rc.conn.Close("")
}

// ExplainSelection is AsterClient.ExplainSelection on this channel;
// ErrInvalidArgument on a channel over one connection.
func (rc *RpcConnection) ExplainSelection(service, selector string) (string, error) {
	if rc.chanErr != nil {
		return "", rc.chanErr
	}
	var a cArena
	defer a.free()
	var p *C.uint8_t
	var n C.uint32_t
	var buf C.aster_buffer_t
	if err := ffiStatus(func() C.int32_t {
		return C.aster_channel_explain(rc.rt(), rc.channel, a.bytes([]byte(service)), a.bytes([]byte(selector)), &p, &n, &buf)
	}); err != nil {
		return "", fmt.Errorf("aster_channel_explain: %w", err)
	}
	defer rc.releaseBuffer(C.uint64_t(buf))
	if n == 0 {
		return "", nil
	}
	return string(C.GoBytes(unsafe.Pointer(p), C.int(n))), nil
}

func (rc *RpcConnection) rt() C.uint64_t    { return C.uint64_t(rc.runtime.handle) }
func (rc *RpcConnection) chanH() C.uint64_t { return C.uint64_t(rc.channel) }

// NewSessionID returns a fresh session id from the connection's shared
// counter (aster_connection_next_session_id: Rust and binding clients on the
// connection never collide). Pass it with WithSession.
func (rc *RpcConnection) NewSessionID() (uint32, error) {
	if rc.conn == nil {
		return 0, fmt.Errorf("session ids need a connection, not a selected channel: %w", ErrUnsupported)
	}
	var id C.uint32_t
	if err := ffiStatus(func() C.int32_t { return C.aster_connection_next_session_id(rc.rt(), C.uint64_t(rc.conn.handle), &id) }); err != nil {
		return 0, fmt.Errorf("aster_connection_next_session_id: %w", err)
	}
	return uint32(id), nil
}

// CloseSession ends session id on the server and releases its pooled stream
// (aster_connection_close_session): the server drops the instance and runs its
// close hook. Idempotent; closing a session the server never saw succeeds. It
// waits at most a few seconds for the server (the native call cannot be
// cancelled, so ctx is only checked first). A session of another principal
// fails with ErrRpcPermissionDenied, an unreachable server with
// ErrRpcUnavailable; the stream is released either way. Calls made with
// WithSession(id) afterwards reach the server, which answers NOT_FOUND.
func (rc *RpcConnection) CloseSession(ctx context.Context, id uint32) error {
	if rc.conn == nil {
		return fmt.Errorf("sessions need a connection, not a selected channel: %w", ErrUnsupported)
	}
	if err := ctx.Err(); err != nil {
		return ctxFailure(ctx)
	}
	var statusPtr *C.uint8_t
	var statusLen C.uint32_t
	var statusBuf C.uint64_t
	var code C.int32_t
	r, msg := ffiCall(func() C.int32_t {
		return C.aster_connection_close_session(rc.rt(), C.uint64_t(rc.conn.handle), C.uint32_t(id), 0,
			&code, &statusPtr, &statusLen, &statusBuf)
	})
	if r != C.ASTER_STATUS_OK {
		return fmt.Errorf("aster_connection_close_session: %w", statusErrorMsg(r, msg))
	}
	var st []byte
	if statusLen > 0 {
		st = C.GoBytes(unsafe.Pointer(statusPtr), C.int(statusLen))
	}
	rc.releaseBuffer(statusBuf)
	if code == 0 {
		return nil
	}
	return statusFromBytes(ctx, int32(code), st)
}

// ClientSession is one session of a session-scoped service on a connection: an id
// from the connection's counter and the means to end it. The server keeps the
// session's instance, and the connection one stream, until it ends; Close ends
// it. A connection that opens sessions for the lifetime of the process must
// close them, or it runs out of streams.
type ClientSession struct {
	rc     *RpcConnection
	id     uint32
	closed atomic.Bool
}

// OpenSession opens a session on the connection. Pass Option() to calls on
// the session.
func (rc *RpcConnection) OpenSession() (*ClientSession, error) {
	id, err := rc.NewSessionID()
	if err != nil {
		return nil, err
	}
	return &ClientSession{rc: rc, id: id}, nil
}

// ID is the session id (non-zero).
func (s *ClientSession) ID() uint32 { return s.id }

// Option is the call option that sends a call on this session.
//
// A call made with it after Close fails locally with NOT_FOUND ("session N is
// closed") without touching the wire, in every call pattern.
func (s *ClientSession) Option() CallOption {
	return func(o *callOptions) {
		o.sessionID = s.id
		o.sessionDead = func() error {
			if s.closed.Load() {
				return &RpcError{Code: StatusNotFound, Message: fmt.Sprintf("session %d is closed", s.id)}
			}
			return nil
		}
	}
}

// Close ends the session on the server and releases its stream (see
// RpcConnection.CloseSession). Idempotent: later calls return nil.
func (s *ClientSession) Close() error {
	if !s.closed.CompareAndSwap(false, true) {
		return nil
	}
	return s.rc.CloseSession(context.Background(), s.id)
}

// nativeOptions is an aster_call_options_t plus its strings in one C
// allocation (the struct holds pointers, so it cannot live in Go memory).
type nativeOptions struct {
	p unsafe.Pointer
}

func (n nativeOptions) ptr() *C.aster_call_options_t { return (*C.aster_call_options_t)(n.p) }
func (n nativeOptions) free()                        { C.free(n.p) }

// lowerOptions builds the native options; the deadline is the time left on
// ctx (rounded up to whole ms), and an expired ctx fails here.
func lowerOptions(ctx context.Context, service, method string, o *callOptions) (nativeOptions, error) {
	if o.sessionDead != nil {
		if err := o.sessionDead(); err != nil {
			return nativeOptions{}, err
		}
	}
	var deadlineMs uint32
	if d, ok := ctx.Deadline(); ok {
		left := time.Until(d)
		if left <= 0 {
			return nativeOptions{}, ctxError(ctx, &RpcError{Code: StatusDeadlineExceeded, Message: "deadline exceeded before the call"})
		}
		ms := math.Ceil(float64(left) / float64(time.Millisecond))
		deadlineMs = uint32(min(ms, math.MaxUint32-1))
	}
	md := encodeKV(injectTrace(ctx, o.metadata))
	size := unsafe.Sizeof(C.aster_call_options_t{})
	total := size + uintptr(len(service)+len(method)+len(md)+len(o.selector))
	p := C.calloc(1, C.size_t(total))
	if p == nil {
		panic("aster: calloc failed")
	}
	opts := (*C.aster_call_options_t)(p)
	opts.struct_size = C.uint32_t(size)
	opts.version = C.int32_t(o.version)
	opts.session_id = C.uint32_t(o.sessionID)
	opts.deadline_ms = C.uint32_t(deadlineMs)
	off := size
	put := func(b []byte) C.struct_aster_bytes_t {
		if len(b) == 0 {
			return C.struct_aster_bytes_t{}
		}
		dst := unsafe.Add(p, off)
		C.memcpy(dst, unsafe.Pointer(&b[0]), C.size_t(len(b)))
		off += uintptr(len(b))
		return C.struct_aster_bytes_t{ptr: (*C.uint8_t)(dst), len: C.uintptr_t(len(b))}
	}
	opts.service = put([]byte(service))
	opts.method = put([]byte(method))
	opts.metadata = put(md)
	opts.selector = put([]byte(o.selector))
	if o.idempotent != nil && *o.idempotent {
		opts.idempotent = 1
	}
	if o.report != nil {
		h := o.report.handle()
		if h == 0 {
			C.free(p)
			return nativeOptions{}, fmt.Errorf("WithReport: the report is closed: %w", ErrInvalidArgument)
		}
		opts.report = C.aster_call_report_t(h)
	}
	return nativeOptions{p}, nil
}

// ctxError joins a CANCELLED / DEADLINE_EXCEEDED status with ctx's error
// when ctx ended, so errors.Is matches both (ErrRpcDeadlineExceeded and
// context.DeadlineExceeded).
func ctxError(ctx context.Context, err *RpcError) error {
	if ce := ctx.Err(); ce != nil && (err.Code == StatusCancelled || err.Code == StatusDeadlineExceeded) {
		return fmt.Errorf("%w: %w", err, ce)
	}
	// The native timer (armed from ctx's deadline, rounded up to ms) can
	// fire before Go's own context timer has marked ctx done.
	if d, ok := ctx.Deadline(); ok && err.Code == StatusDeadlineExceeded && !time.Now().Before(d) {
		return fmt.Errorf("%w: %w", err, context.DeadlineExceeded)
	}
	return err
}

// statusFromBytes decodes an AEv1 RpcStatus; code 0 is nil.
func statusFromBytes(ctx context.Context, code int32, b []byte) error {
	if code == 0 && len(b) == 0 {
		return nil
	}
	st, err := DecodeRpcStatus(b)
	if err != nil {
		if code == 0 {
			return &RpcError{Code: StatusInternal, Message: "malformed trailer: " + err.Error()}
		}
		st = RpcStatus{Code: StatusCode(code), Message: "malformed status: " + err.Error()}
	}
	if st.Code == StatusOK {
		return nil
	}
	return ctxError(ctx, st.Err().(*RpcError))
}

// withIdempotent is o with the method's idempotent mark filled in when the
// call did not override it (the Idempotent flag of a RegisterService'd
// method), so lowerOptions passes it to the channel.
func (rc *RpcConnection) withIdempotent(service, method string, o *callOptions) *callOptions {
	if o.idempotent != nil {
		return o
	}
	v := rc.methodIdempotent(service, method)
	if !v {
		return o
	}
	oc := *o
	oc.idempotent = &v
	return &oc
}

func (rc *RpcConnection) releaseBuffer(b C.uint64_t) {
	if b != 0 {
		C.aster_call_buffer_release(rc.rt(), b)
	}
}

// unary runs one pooled unary call (blocking) and returns the response
// payload or the call's failure. A ctx that can end (ctx.Done() != nil) gets a
// cancel token (aster_rpc_unary_cancellable, ABI 4.5): ctx ending cancels it,
// which aborts the native call like dropping the Rust future -- the pooled
// stream is discarded with FLAG_CANCEL + reset, so the server sees the
// cancel -- while the call keeps the single-write fast path.
func (rc *RpcConnection) unary(ctx context.Context, opts nativeOptions, req []byte) ([]byte, error) {
	if rc.chanErr != nil {
		return nil, rc.chanErr
	}
	p, n := cBytesArg(req)
	var respPtr, statusPtr *C.uint8_t
	var respLen, statusLen C.uint32_t
	var respBuf, statusBuf C.uint64_t
	var code C.int32_t
	var r C.int32_t
	var rMsg string
	if ctx.Done() == nil {
		r, rMsg = ffiCall(func() C.int32_t {
			return C.aster_rpc_unary(rc.rt(), rc.chanH(), opts.ptr(), p, n,
				&respPtr, &respLen, &respBuf, &code, &statusPtr, &statusLen, &statusBuf)
		})
	} else {
		if ctx.Err() != nil {
			return nil, ctxFailure(ctx)
		}
		rt := rc.rt()
		var token C.aster_cancel_token_t
		if err := ffiStatus(func() C.int32_t { return C.aster_cancel_token_new(rt, &token) }); err != nil {
			return nil, fmt.Errorf("aster_cancel_token_new: %w", err)
		}
		// Never blocks; a no-op (NOT_FOUND) once the call has returned.
		stop := context.AfterFunc(ctx, func() { C.aster_cancel_token_cancel(rt, token) })
		r, rMsg = ffiCall(func() C.int32_t {
			return C.aster_rpc_unary_cancellable(rt, rc.chanH(), opts.ptr(), token, p, n,
				&respPtr, &respLen, &respBuf, &code, &statusPtr, &statusLen, &statusBuf)
		})
		stop()
	}
	if r != C.ASTER_STATUS_OK {
		if r == C.ASTER_STATUS_NOT_FOUND {
			return nil, &RpcError{Code: StatusUnavailable, Message: "connection closed"}
		}
		return nil, fmt.Errorf("aster_rpc_unary: %w", statusErrorMsg(r, rMsg))
	}
	if code != 0 {
		var st []byte
		if statusLen > 0 {
			st = C.GoBytes(unsafe.Pointer(statusPtr), C.int(statusLen))
		}
		rc.releaseBuffer(statusBuf)
		rc.releaseBuffer(respBuf)
		err := statusFromBytes(ctx, int32(code), st)
		// A ctx deadline also fires the cancel (AfterFunc); when that wins
		// the race with the native deadline timer the status says CANCELLED
		// -- report the deadline.
		if errors.Is(err, ErrRpcCancelled) && errors.Is(ctx.Err(), context.DeadlineExceeded) {
			return nil, ctxFailure(ctx)
		}
		return nil, err
	}
	resp := []byte{}
	if respLen > 0 {
		resp = C.GoBytes(unsafe.Pointer(respPtr), C.int(respLen))
	}
	rc.releaseBuffer(respBuf)
	rc.releaseBuffer(statusBuf)
	return resp, nil
}

// Call makes a unary call on the connection's pooled streams (one blocking
// native call: header + request in one write). Cancelling ctx cancels the
// native call and the server sees the cancel (a cancel token, ABI 4.5); the
// context's deadline is enforced natively.
func Call[Req, Resp any](ctx context.Context, rc *RpcConnection, service, method string, req *Req, opts ...CallOption) (*Resp, error) {
	o := buildOptions(opts)
	ctx, cancel := o.callContext(ctx)
	defer cancel()
	if ch := rc.chain(o); ch != nil {
		return callUnaryIntercepted[Req, Resp](ctx, rc, ch, service, method, req, o)
	}
	return callUnary[Req, Resp](ctx, rc, service, method, req, o)
}

// callUnary is one unary attempt, without interceptors.
func callUnary[Req, Resp any](ctx context.Context, rc *RpcConnection, service, method string, req *Req, o *callOptions) (*Resp, error) {
	payload, err := rc.codec.Encode(req)
	if err != nil {
		return nil, fmt.Errorf("encode request: %w", err)
	}
	rc.noticeOnBehalfOf(o)
	nopts, err := lowerOptions(ctx, service, method, rc.withIdempotent(service, method, o))
	if err != nil {
		return nil, err
	}
	resp, err := rc.unary(ctx, nopts, payload)
	nopts.free()
	if err != nil {
		return nil, err
	}
	return decodeResponse[Resp](rc.codec, resp)
}

func decodeResponse[Resp any](codec Codec, payload []byte) (*Resp, error) {
	resp := new(Resp)
	if err := codec.Decode(payload, resp); err != nil {
		return nil, &RpcError{Code: StatusInternal, Message: "decode response: " + err.Error()}
	}
	return resp, nil
}

// ─── Streaming ──────────────────────────────────────────────────────────────

// errCallClosed: the call is over; its trailer says why.
var errCallClosed = errors.New("aster: call is over")

// rpcCall is one aster_rpc_open call. Cancelling its context cancels it
// natively (aster_call_cancel: FLAG_CANCEL + stream reset), which also wakes
// a blocked recv.
type rpcCall struct {
	rc       *RpcConnection
	ctx      context.Context
	h        C.aster_call_t
	stop     func() bool
	once     sync.Once
	opMu     sync.Mutex
	released bool
	active   sync.WaitGroup
}

func openCall(ctx context.Context, rc *RpcConnection, pattern MethodPattern, service, method string, o *callOptions) (*rpcCall, error) {
	if rc.chanErr != nil {
		return nil, rc.chanErr
	}
	o = rc.withIdempotent(service, method, o)
	rc.noticeOnBehalfOf(o)
	nopts, err := lowerOptions(ctx, service, method, o)
	if err != nil {
		return nil, err
	}
	defer nopts.free()
	var h C.aster_call_t
	if err := ffiStatus(func() C.int32_t { return C.aster_rpc_open(rc.rt(), rc.chanH(), C.uint8_t(pattern), nopts.ptr(), &h) }); err != nil {
		if errors.Is(err, ErrNotFound) {
			return nil, &RpcError{Code: StatusUnavailable, Message: "connection closed"}
		}
		return nil, fmt.Errorf("aster_rpc_open: %w", err)
	}
	c := &rpcCall{rc: rc, ctx: ctx, h: h}
	c.stop = context.AfterFunc(ctx, c.cancel)
	return c, nil
}

// ctxFailure is the error for a call whose context ended.
func ctxFailure(ctx context.Context) error {
	code := StatusCancelled
	if errors.Is(ctx.Err(), context.DeadlineExceeded) {
		code = StatusDeadlineExceeded
	}
	return ctxError(ctx, &RpcError{Code: code, Message: ctx.Err().Error()})
}

// readSingle reads the one response of a unary / client-stream call.
func (c *rpcCall) readSingle(kind string) ([]byte, error) {
	var last []byte
	count := 0
	for {
		b, err := c.recv()
		if err == io.EOF {
			break
		}
		if err != nil {
			return nil, err
		}
		last, count = b, count+1
	}
	if count != 1 {
		return nil, &RpcError{Code: StatusInternal, Message: fmt.Sprintf("%s call received %d response frames", kind, count)}
	}
	return last, nil
}

// beginOperation leases the handle without holding a lock across native IO.
func (c *rpcCall) beginOperation() bool {
	c.opMu.Lock()
	defer c.opMu.Unlock()
	if c.released {
		return false
	}
	c.active.Add(1)
	return true
}
func (c *rpcCall) cancel() {
	if !c.beginOperation() {
		return
	}
	defer c.active.Done()
	C.aster_call_cancel(c.rc.rt(), c.h)
}

// release stops new operations, wakes any flow-controlled send, drains operations,
// then frees the native handle. Cancellation never waits behind a blocked send.
func (c *rpcCall) release() {
	c.once.Do(func() {
		c.stop()
		c.opMu.Lock()
		c.released = true
		c.opMu.Unlock()
		C.aster_call_cancel(c.rc.rt(), c.h)
		c.active.Wait()
		C.aster_call_release(c.rc.rt(), c.h)
	})
}
func (c *rpcCall) send(payload []byte, end bool) error {
	if !c.beginOperation() {
		return errCallClosed
	}
	defer c.active.Done()
	p, n := cBytesArg(payload)
	var e C.uint8_t
	if end {
		e = 1
	}
	switch r, rMsg := ffiCall(func() C.int32_t { return C.aster_call_send_payload(c.rc.rt(), c.h, p, n, e) }); r {
	case C.ASTER_STATUS_OK:
		return nil
	case C.ASTER_STATUS_ALREADY_CLOSED, C.ASTER_STATUS_NOT_FOUND:
		return errCallClosed
	default:
		return fmt.Errorf("aster_call_send_payload: %w", statusErrorMsg(r, rMsg))
	}
}

// recv returns the next response payload, or (nil, io.EOF) at an OK
// trailer, or the trailer's error. Each native wait is bounded
// (recvSliceMs); between slices the call's context is checked, so a recv
// returns once ctx ends even if the native cancel has not woken it.
func (c *rpcCall) recv() ([]byte, error) {
	if !c.beginOperation() {
		return nil, &RpcError{Code: StatusCancelled, Message: "call already released"}
	}
	defer c.active.Done()
	var ptr *C.uint8_t
	var n C.uint32_t
	var buf C.uint64_t
	var trailer C.uint8_t
	for {
		r, rMsg := ffiCall(func() C.int32_t {
			return C.aster_call_recv_payload(c.rc.rt(), c.h, recvSliceMs, &ptr, &n, &buf, &trailer)
		})
		if r == C.ASTER_STATUS_TIMEOUT {
			if c.ctx.Err() != nil {
				c.cancel()
				return nil, ctxFailure(c.ctx)
			}
			continue
		}
		switch r {
		case C.ASTER_STATUS_OK:
		case C.ASTER_STATUS_ALREADY_CLOSED:
			// The trailer was already handed out.
			return nil, io.EOF
		case C.ASTER_STATUS_NOT_FOUND:
			// An unknown call or runtime handle: the stream did not end
			// cleanly (a closed runtime reports a CANCELLED trailer instead).
			return nil, &RpcError{Code: StatusCancelled, Message: "call or runtime closed"}
		case C.ASTER_STATUS_CANCELLED:
			if c.ctx.Err() != nil {
				return nil, ctxFailure(c.ctx)
			}
			return nil, &RpcError{Code: StatusCancelled, Message: "call cancelled"}
		default:
			return nil, fmt.Errorf("aster_call_recv_payload: %w", statusErrorMsg(r, rMsg))
		}
		break
	}
	var b []byte
	if n > 0 {
		b = C.GoBytes(unsafe.Pointer(ptr), C.int(n))
	}
	c.rc.releaseBuffer(buf)
	if trailer != 0 {
		if err := statusFromBytes(c.ctx, 0, b); err != nil {
			// A ctx deadline also fires the native cancel (AfterFunc); when
			// that wins the race with the native deadline timer the trailer
			// says CANCELLED -- report the deadline.
			if errors.Is(err, ErrRpcCancelled) && errors.Is(c.ctx.Err(), context.DeadlineExceeded) {
				return nil, ctxFailure(c.ctx)
			}
			return nil, err
		}
		return nil, io.EOF
	}
	if b == nil {
		b = []byte{}
	}
	return b, nil
}

// CallServerStream makes a server-streaming call; range over the result. An
// error (transport, decode, or a non-OK trailer as *RpcError) is the last
// element. Breaking out early cancels the call.
func CallServerStream[Req, Resp any](ctx context.Context, rc *RpcConnection, service, method string, req *Req, opts ...CallOption) iter.Seq2[*Resp, error] {
	o := buildOptions(opts)
	return func(yield func(*Resp, error) bool) {
		// A WithTimeout runs from the start of the iteration.
		ctx, cancel := o.callContext(ctx)
		defer cancel()
		if ch := rc.chain(o); ch != nil {
			callServerStreamIntercepted[Req, Resp](ctx, rc, ch, service, method, req, o)(yield)
			return
		}
		callServerStream[Req, Resp](ctx, rc, service, method, req, o)(yield)
	}
}

// callServerStream is a server-streaming call without interceptors.
func callServerStream[Req, Resp any](ctx context.Context, rc *RpcConnection, service, method string, req *Req, o *callOptions) iter.Seq2[*Resp, error] {
	return func(yield func(*Resp, error) bool) {
		payload, err := rc.codec.Encode(req)
		if err != nil {
			yield(nil, fmt.Errorf("encode request: %w", err))
			return
		}
		c, err := openCall(ctx, rc, PatternServerStream, service, method, o)
		if err != nil {
			yield(nil, err)
			return
		}
		defer c.release()
		if err := c.send(payload, true); err != nil && !errors.Is(err, errCallClosed) {
			yield(nil, err)
			return
		}
		for {
			b, err := c.recv()
			if err == io.EOF {
				return
			}
			if err != nil {
				yield(nil, err)
				return
			}
			resp, err := decodeResponse[Resp](rc.codec, b)
			if !yield(resp, err) || err != nil {
				return
			}
		}
	}
}

// CallClientStream makes a client-streaming call: every request from reqs
// (each sent as it is produced), then one response. Requests run on a sender
// goroutine concurrently with receiving the response, so an early server reply
// ends the RPC even when the source is blocked. An arbitrary blocked iter.Seq
// cannot be stopped by the SDK: sources must observe ctx or release their own
// waits/resources after the call returns. Later yields are refused. A source
// that finishes without yielding a request returns ErrRpcInvalidArgument.
func CallClientStream[Req, Resp any](ctx context.Context, rc *RpcConnection, service, method string, reqs iter.Seq[*Req], opts ...CallOption) (*Resp, error) {
	o := buildOptions(opts)
	ctx, cancel := o.callContext(ctx)
	defer cancel()
	if ch := rc.chain(o); ch != nil {
		return callClientStreamIntercepted[Req, Resp](ctx, rc, ch, service, method, reqs, o)
	}
	return callClientStream[Req, Resp](ctx, rc, service, method, reqs, o)
}

// callClientStream is one client-streaming attempt, without interceptors.
func callClientStream[Req, Resp any](ctx context.Context, rc *RpcConnection, service, method string, reqs iter.Seq[*Req], o *callOptions) (*Resp, error) {
	c, err := openCall(ctx, rc, PatternClientStream, service, method, o)
	if err != nil {
		return nil, err
	}
	defer c.release()
	var terminal atomic.Bool
	defer terminal.Store(true)
	type sendResult struct {
		err        error
		panicValue any
	}
	sent := make(chan sendResult, 1)
	productionEnded := make(chan struct{})
	var endProduction sync.Once
	end := func() { endProduction.Do(func() { close(productionEnded) }) }
	go func() {
		result := sendResult{}
		producedAny := false
		defer func() {
			result.panicValue = recover()
			end()
			sent <- result
			if !terminal.Load() && (result.err != nil || result.panicValue != nil) {
				c.cancel()
			}
		}()
		for r := range reqs {
			producedAny = true
			if terminal.Load() {
				return
			}
			payload, err := rc.codec.Encode(r)
			if err != nil {
				result.err = fmt.Errorf("encode request: %w", err)
				return
			}
			if terminal.Load() {
				return
			}
			if err := c.send(payload, false); err != nil {
				if !errors.Is(err, errCallClosed) {
					result.err = err
				}
				return
			}
		}
		end() // No user producer remains; the final native send may be joined safely.
		if terminal.Load() {
			return
		}
		if ctx.Err() != nil {
			result.err = ctxFailure(ctx)
			return
		}
		if !producedAny {
			// Match the Rust facade's empty-stream validation before native
			// finish cancels the response half and can hide this error.
			result.err = &RpcError{Code: StatusInvalidArgument, Message: "client-streaming requires at least one request"}
			return
		}
		if err := c.send(nil, true); err != nil && !errors.Is(err, errCallClosed) {
			result.err = err
		}
	}()

	last, err := c.readSingle("client-stream")
	terminal.Store(true)
	var result sendResult
	select {
	case <-productionEnded:
		result = <-sent
	default:
		select {
		case result = <-sent:
		default:
		}
	}
	// Preserve a source panic on the invoking goroutine. A source still
	// parked after terminal completion must cooperate before its worker
	// exits; that worker cannot send again.
	if result.panicValue != nil {
		panic(result.panicValue)
	}
	if result.err != nil {
		return nil, result.err
	}

	if err != nil {
		return nil, err
	}
	return decodeResponse[Resp](rc.codec, last)
}

// BidiCall is an open bidi-streaming call: Send and Recv may run on
// different goroutines (one sender, one receiver). Close it when done
// (an unfinished call is cancelled).
type BidiCall[Req, Resp any] struct {
	c      *rpcCall
	codec  Codec
	ic     *bidiIntercept // nil without interceptors
	cancel context.CancelFunc
}

// OpenBidiStream opens a bidi-streaming call. Cancelling ctx cancels it; a
// WithDeadline / WithTimeout ends it with DEADLINE_EXCEEDED.
func OpenBidiStream[Req, Resp any](ctx context.Context, rc *RpcConnection, service, method string, opts ...CallOption) (*BidiCall[Req, Resp], error) {
	o := buildOptions(opts)
	ctx, cancel := o.callContext(ctx)
	c, err := openCall(ctx, rc, PatternBidiStream, service, method, o)
	if err != nil {
		cancel()
		return nil, err
	}
	b := &BidiCall[Req, Resp]{c: c, codec: rc.codec, cancel: cancel}
	if ch := rc.chain(o); ch != nil {
		b.ic = ch.newBidi(ctx, rc, service, method, o)
	}
	return b, nil
}

// Send sends one request immediately. After the call is over it returns an
// error matching io.ErrClosedPipe; Recv then returns the trailer's outcome.
func (b *BidiCall[Req, Resp]) Send(req *Req) error {
	if b.ic != nil {
		var err error
		if req, err = interceptRequest(b.ic, req); err != nil {
			return err
		}
	}
	payload, err := b.codec.Encode(req)
	if err != nil {
		return fmt.Errorf("encode request: %w", err)
	}
	if err := b.c.send(payload, false); err != nil {
		if errors.Is(err, errCallClosed) {
			return io.ErrClosedPipe
		}
		return err
	}
	return nil
}

// CloseSend ends the request stream.
func (b *BidiCall[Req, Resp]) CloseSend() error {
	if err := b.c.send(nil, true); err != nil && !errors.Is(err, errCallClosed) {
		return err
	}
	return nil
}

// Recv returns the next response; io.EOF once the call ended OK, else the
// trailer's error (*RpcError).
func (b *BidiCall[Req, Resp]) Recv() (*Resp, error) {
	p, err := b.c.recv()
	if err != nil {
		if b.ic != nil && err != io.EOF {
			return nil, b.ic.failed(err)
		}
		return nil, err
	}
	resp, err := decodeResponse[Resp](b.codec, p)
	if b.ic != nil {
		return interceptResponse(b.ic, resp, err)
	}
	return resp, err
}

// Cancel cancels the call (FLAG_CANCEL + stream reset).
func (b *BidiCall[Req, Resp]) Cancel() { b.c.cancel() }

// Close releases the call, cancelling it if unfinished.
func (b *BidiCall[Req, Resp]) Close() {
	b.c.release()
	b.cancel()
}

// CallBidiStream makes a bidi-streaming call: each request from reqs is
// sent as soon as the iterator yields it (on its own goroutine) while
// responses are yielded, so ping-pong protocols work. A send failure ends
// the request side; the trailer reports the outcome. Breaking out early
// cancels the call. A blocked source must observe ctx or release its own waits;
// cancellation cannot interrupt arbitrary source code.
func CallBidiStream[Req, Resp any](ctx context.Context, rc *RpcConnection, service, method string, reqs iter.Seq[*Req], opts ...CallOption) iter.Seq2[*Resp, error] {
	return func(yield func(*Resp, error) bool) {
		b, err := OpenBidiStream[Req, Resp](ctx, rc, service, method, opts...)
		if err != nil {
			yield(nil, err)
			return
		}
		sendErr := make(chan error, 1)
		go func() {
			for r := range reqs {
				if err := b.Send(r); err != nil {
					if errors.Is(err, io.ErrClosedPipe) {
						err = nil
					}
					sendErr <- err
					return
				}
			}
			if b.c.ctx.Err() != nil { // ended while producing: cancel, don't half-close
				b.Cancel()
				sendErr <- nil
				return
			}
			sendErr <- b.CloseSend()
		}()
		// Release cancels an unfinished call, which fails a pending Send.
		defer b.Close()
		for {
			resp, err := b.Recv()
			if err == io.EOF {
				return
			}
			if err != nil {
				select {
				case serr := <-sendErr:
					if serr != nil {
						err = errors.Join(err, serr)
					}
				default:
				}
				yield(nil, err)
				return
			}
			if !yield(resp, nil) {
				return
			}
		}
	}
}
