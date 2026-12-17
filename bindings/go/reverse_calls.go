//go:build cgo

package aster

/*
#include "aster_ffi.h"
*/
import "C"

// Caller returns an owned RPC client over the exact inbound connection.
// It never dials or inherits incoming credentials or deadlines. HTTP returns
// nil. Close the returned client to release its handle; the server's physical
// connection stays open. Acquire it while the call is live.
func (ci *CallInfo) Caller() (*RpcConnection, error) {
	if ci == nil || ci.server == nil {
		return nil, nil
	}
	s := ci.server
	var channel C.aster_channel_t
	if err := ffiStatus(func() C.int32_t {
		return C.aster_dispatch_caller(C.aster_runtime_t(s.node.runtime.handle), C.aster_server_t(s.ds.handle), C.uint64_t(ci.CallID), &channel)
	}); err != nil {
		return nil, err
	}
	if channel == 0 {
		return nil, nil
	}
	var connection C.aster_connection_t
	if err := ffiStatus(func() C.int32_t {
		return C.aster_channel_connection(C.aster_runtime_t(s.node.runtime.handle), channel, &connection)
	}); err != nil {
		C.aster_channel_free(C.aster_runtime_t(s.node.runtime.handle), channel)
		return nil, err
	}
	return &RpcConnection{conn: &Connection{runtime: s.node.runtime, handle: uint64(connection)}, releaseConnectionOnly: true, runtime: s.node.runtime, channel: channel, codec: s.codec}, nil
}
