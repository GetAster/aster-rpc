//go:build cgo

package aster

/*
#include <stdint.h>
#include <stddef.h>

#include "aster_ffi.h"
*/
import "C"

import "fmt"

// Channel is the server's outbound channel (ABI 9.1, aster_channel_from_server;
// Rust AsterServer::channel): peer selection from the server's own node under
// its *live* [connect] (Config.Connect / Config.EndpointAddr, or [connect] in
// the TOML or env). With aster.ops.NodeConfig on, an admin's connect override
// applies to the next selection on this same channel; calls in flight, open
// streams and sessions stay on their node. On an enrolled server each
// candidate is admitted through its Enrollment, and every admitted node
// becomes a delivery target of its issuer-key publisher. The server's own
// node is never a candidate.
//
// It is the same *RpcConnection type a client's Connect and Selected return,
// so Call, generated clients and every CallOption work on it. The first call
// starts the selection (blocking while a [connect] registry doc is joined);
// later calls return the same channel. The server owns it: Close frees it.
// ErrInvalidArgument when the [connect] in force is invalid for selection or
// the registry cannot be joined (the next call tries again).
func (s *AsterServer) Channel() (*RpcConnection, error) {
	s.chanMu.Lock()
	defer s.chanMu.Unlock()
	if s.closing.Load() {
		return nil, fmt.Errorf("server channel: %w", ErrAlreadyClosed)
	}
	if s.outbound != nil {
		return s.outbound, nil
	}
	rt := s.node.runtime
	var ch C.aster_channel_t
	if err := ffiStatus(func() C.int32_t {
		return C.aster_channel_from_server(s.ds.rt, s.ds.handle, &ch)
	}); err != nil {
		return nil, fmt.Errorf("aster_channel_from_server: %w", err)
	}
	// A client view of the server's node (not owning it) carries
	// RegisterOutboundService's idempotent marks.
	s.outbound = &RpcConnection{runtime: rt, channel: ch, codec: s.codec, client: s.outClient()}
	return s.outbound, nil
}

// ExplainSelection says what the server's channel would do for service,
// narrowed by selector ("" = none): each candidate and why it is or is not
// eligible (aster_channel_explain). Log it, never return it to a remote
// caller.
func (s *AsterServer) ExplainSelection(service, selector string) (string, error) {
	ch, err := s.Channel()
	if err != nil {
		return "", err
	}
	return ch.ExplainSelection(service, selector)
}

// RegisterOutboundService registers svc's types with the server's codec and
// its methods' Idempotent flags for calls on Channel (as
// AsterClient.RegisterService does for a client).
func (s *AsterServer) RegisterOutboundService(svc *Service) error {
	s.chanMu.Lock()
	c := s.outClient()
	s.chanMu.Unlock()
	return c.RegisterService(svc)
}

// outClient is the lazily made client view; chanMu held.
func (s *AsterServer) outClient() *AsterClient {
	if s.outView == nil {
		s.outView = newClient(s.node, s.codec, nil)
	}
	return s.outView
}

// closeChannel frees the outbound channel (Close, before the dispatch
// server is destroyed).
func (s *AsterServer) closeChannel() {
	s.chanMu.Lock()
	ch := s.outbound
	s.outbound = nil
	s.chanMu.Unlock()
	if ch != nil {
		_ = ch.Close()
	}
}
