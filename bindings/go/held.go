//go:build cgo

package aster

/*
#include <stdint.h>
#include <stdbool.h>
#include <stddef.h>

#include "aster_ffi.h"
*/
import "C"

import (
	"errors"
	"fmt"
)

// The reserved aster.lease.* strings of holder routing (ABI 9.3; Rust
// aster::rpc; _internal/docs/aster-rpc/specs/260401_Aster-SPEC.md §6.4.1).
const (
	// LeaseResourceMetadata is the call metadata naming the resource a
	// holder-routed call is for.
	LeaseResourceMetadata = "aster.lease.resource"
	// LeaseEpochMetadata is the call metadata carrying the epoch (decimal)
	// the client's authority gave for it.
	LeaseEpochMetadata = "aster.lease.epoch"
	// LeaseNotHolderDetailKey is the status detail ("true") saying the node
	// does not hold the resource.
	LeaseNotHolderDetailKey = "aster.lease.not_holder"
	// LeaseEpochDetailKey is the status detail with the epoch the node holds
	// ("0" when none); informational.
	LeaseEpochDetailKey = "aster.lease.epoch"
)

// HeldResources is the server's held-resources table (ABI 9.3,
// aster_server_held_*; Rust aster::rpc::HeldResources). With it on, a call
// carrying LeaseResourceMetadata is refused before dispatch
// (FAILED_PRECONDITION with LeaseNotHolderDetailKey "true", LeaseEpochDetailKey
// and aster.not_dispatched) unless the table holds the resource at the call's
// LeaseEpochMetadata or newer. Calls without the metadata are unaffected.
type HeldResources struct {
	ds *dispatchServer
}

// HeldResources turns the server's pre-dispatch holder check on (empty table)
// and returns the table (Rust Server::held_resources). Idempotent: every call
// returns a view of the same table. ErrNotFound once the server is closed.
func (s *AsterServer) HeldResources() (*HeldResources, error) {
	h := &HeldResources{ds: s.ds}
	if err := wrapCall("aster_server_held_enable", func() C.int32_t {
		return C.aster_server_held_enable(s.ds.rt, s.ds.handle)
	}); err != nil {
		return nil, err
	}
	return h, nil
}

// Set records resource (non-empty) at epoch, held or not. A newer Set or
// Track of the same resource replaces it.
func (h *HeldResources) Set(resource string, epoch uint64, held bool) error {
	var a cArena
	defer a.free()
	return wrapCall("aster_server_held_set", func() C.int32_t {
		return C.aster_server_held_set(h.ds.rt, h.ds.handle, a.str(resource), C.uint64_t(epoch), C.bool(held))
	})
}

// Remove forgets resource: calls for it are refused. nil whether or not it
// was in the table.
func (h *HeldResources) Remove(resource string) error {
	var a cArena
	defer a.free()
	return wrapCall("aster_server_held_remove", func() C.int32_t {
		return C.aster_server_held_remove(h.ds.rt, h.ds.handle, a.str(resource))
	})
}

// Get is resource's entry; found is false when it is not in the table.
func (h *HeldResources) Get(resource string) (epoch uint64, held, found bool, err error) {
	var a cArena
	defer a.free()
	var e C.uint64_t
	var hd C.bool
	err = ffiStatus(func() C.int32_t {
		return C.aster_server_held_get(h.ds.rt, h.ds.handle, a.str(resource), &e, &hd)
	})
	if errors.Is(err, ErrNotFound) {
		return 0, false, false, nil
	}
	if err != nil {
		return 0, false, false, fmt.Errorf("aster_server_held_get: %w", err)
	}
	return uint64(e), bool(hd), true, nil
}

// Track follows a grantor lease (LeaseSerializerHandle.Acquire, on the
// server's runtime): held at its resource and epoch now, not held once it is
// released, fenced, lost or freed (Close). ErrNotFound for a freed lease,
// ErrAlreadyClosed for a released one.
func (h *HeldResources) Track(lease *Lease) error {
	if lease == nil {
		return fmt.Errorf("aster_server_held_track: nil lease: %w", ErrInvalidArgument)
	}
	return wrapCall("aster_server_held_track", func() C.int32_t {
		return C.aster_server_held_track(h.ds.rt, h.ds.handle, C.aster_lease_t(lease.handle))
	})
}

// TrackCoordination follows a coordination lease under its key read as
// UTF-8, the resource a coordination: target routes by. ErrNotFound for a
// freed lease, ErrAlreadyClosed once released or its client closed.
func (h *HeldResources) TrackCoordination(lease *CoordinationLease) error {
	if lease == nil {
		return fmt.Errorf("aster_server_held_track_coordination: nil lease: %w", ErrInvalidArgument)
	}
	return wrapCall("aster_server_held_track_coordination", func() C.int32_t {
		return C.aster_server_held_track_coordination(h.ds.rt, h.ds.handle, C.aster_coordination_lease_t(lease.handle))
	})
}

// NotHolder is a handler's answer when it finds it does not hold resource
// (Rust aster::rpc::not_holder): an *RpcError with FAILED_PRECONDITION,
// LeaseNotHolderDetailKey "true" and LeaseEpochDetailKey heldEpoch (0 when
// none). The client re-asks its authority and retries only an idempotent
// method. An empty resource is ErrInvalidArgument (INTERNAL on the wire).
func NotHolder(resource string, heldEpoch uint64) error {
	var a cArena
	defer a.free()
	var out C.struct_aster_bytes_t
	if err := ffiStatus(func() C.int32_t {
		return C.aster_rpc_status_not_holder(a.str(resource), C.uint64_t(heldEpoch), &out)
	}); err != nil {
		return fmt.Errorf("aster_rpc_status_not_holder: %w", err)
	}
	st, err := DecodeRpcStatus(takeRustBytes(out))
	if err != nil {
		return err
	}
	re := &RpcError{Code: st.Code, Message: st.Message, Details: make(map[string]string, len(st.Details))}
	for _, d := range st.Details {
		re.Details[d.Key] = d.Value
	}
	return re
}

// IsNotHolder reports whether err is a holder refusal (LeaseNotHolderDetailKey
// "true"), from the server's pre-dispatch check or a handler's NotHolder.
func IsNotHolder(err error) bool {
	var re *RpcError
	return errors.As(err, &re) && re.Code == StatusFailedPrecondition && re.Details[LeaseNotHolderDetailKey] == "true"
}

// UseCoordinationReads resolves the coordination: holder authorities of this
// selected channel (AsterClient.Selected, AsterServer.Channel) through client
// (an open coordination client on the group the targets name, with READ on
// the resources) instead of a client built from each target's HolderSeeds
// (ABI 9.3, aster_channel_use_coordination_reads; Rust
// Selection::use_coordination_reads). ErrInvalidArgument on a channel over
// one connection.
func (rc *RpcConnection) UseCoordinationReads(client *CoordinationClient) error {
	if rc.chanErr != nil {
		return rc.chanErr
	}
	if client == nil {
		return fmt.Errorf("aster_channel_use_coordination_reads: nil client: %w", ErrInvalidArgument)
	}
	return wrapCall("aster_channel_use_coordination_reads", func() C.int32_t {
		return C.aster_channel_use_coordination_reads(rc.rt(), rc.channel, C.aster_coordination_client_t(client.handle))
	})
}

// leaseKeysFromHeader pairs each Go constant with its aster_ffi.h #define,
// for the ABI contract test.
func leaseKeysFromHeader() [][2]string {
	return [][2]string{
		{LeaseResourceMetadata, C.ASTER_LEASE_RESOURCE_METADATA},
		{LeaseEpochMetadata, C.ASTER_LEASE_EPOCH_METADATA},
		{LeaseNotHolderDetailKey, C.ASTER_LEASE_NOT_HOLDER_DETAIL_KEY},
		{LeaseEpochDetailKey, C.ASTER_LEASE_EPOCH_DETAIL_KEY},
	}
}
