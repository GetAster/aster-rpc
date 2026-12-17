//go:build cgo

package aster

/*
#include <stdint.h>

#include "aster_ffi.h"
*/
import "C"

import "fmt"

// setResponseBufferNative copies ResponseBufferBytes into n's library storage
// (aster_config_set_response_buffer_bytes). The caller releases n. A pointer to
// a value the library refuses (0, past the maximum) fails here with its error.
func (c *AsterConfig) setResponseBufferNative(n *C.aster_config_t) error {
	if c.ResponseBufferBytes == nil {
		return nil
	}
	v := *c.ResponseBufferBytes
	if err := ffiStatus(func() C.int32_t {
		return C.aster_config_set_response_buffer_bytes(n, C.uint64_t(v))
	}); err != nil {
		return fmt.Errorf("aster_config_set_response_buffer_bytes: %w", err)
	}
	return nil
}

// responseBufferFromNative reads ResponseBufferBytes of n (0 = unset).
func (c *AsterConfig) responseBufferFromNative(n *C.aster_config_t) {
	c.ResponseBufferBytes = nil
	var v C.uint64_t
	if C.aster_config_response_buffer_bytes(n, &v) == C.ASTER_STATUS_OK && v != 0 {
		bytes := uint64(v)
		c.ResponseBufferBytes = &bytes
	}
}
