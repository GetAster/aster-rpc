//go:build cgo

package aster

/*
#include <stdint.h>
#include <string.h>

#include "aster_ffi.h"
*/
import "C"

import "fmt"

// setRegistryNative copies the [registry] endpoint-lease timing into n's library
// storage (aster_config_set_registry, C ABI 9.10). The caller releases n. Values
// are passed through; the server refuses to start on an invalid pair.
func (c *AsterConfig) setRegistryNative(n *C.aster_config_t) error {
	if c.EndpointLeaseRefreshMs == nil && c.EndpointLeaseTtlMs == nil {
		return nil
	}
	var s C.aster_registry_config_t
	s.struct_size = C.uint32_t(C.sizeof_aster_registry_config_t)
	if c.EndpointLeaseRefreshMs != nil {
		s.set |= C.ASTER_REGISTRY_ENDPOINT_LEASE_REFRESH_MS
		s.endpoint_lease_refresh_ms = C.uint64_t(*c.EndpointLeaseRefreshMs)
	}
	if c.EndpointLeaseTtlMs != nil {
		s.set |= C.ASTER_REGISTRY_ENDPOINT_LEASE_TTL_MS
		s.endpoint_lease_ttl_ms = C.uint64_t(*c.EndpointLeaseTtlMs)
	}
	if err := ffiStatus(func() C.int32_t { return C.aster_config_set_registry(n, &s) }); err != nil {
		return fmt.Errorf("aster_config_set_registry: %w", err)
	}
	return nil
}

// registryFromNative reads the [registry] endpoint-lease timing of n (aster_config_registry).
func (c *AsterConfig) registryFromNative(n *C.aster_config_t) {
	c.EndpointLeaseRefreshMs, c.EndpointLeaseTtlMs = nil, nil
	var s C.aster_registry_config_t
	s.struct_size = C.uint32_t(C.sizeof_aster_registry_config_t)
	if C.aster_config_registry(n, &s) != C.ASTER_STATUS_OK {
		return
	}
	if s.set&C.ASTER_REGISTRY_ENDPOINT_LEASE_REFRESH_MS != 0 {
		v := uint64(s.endpoint_lease_refresh_ms)
		c.EndpointLeaseRefreshMs = &v
	}
	if s.set&C.ASTER_REGISTRY_ENDPOINT_LEASE_TTL_MS != 0 {
		v := uint64(s.endpoint_lease_ttl_ms)
		c.EndpointLeaseTtlMs = &v
	}
}
