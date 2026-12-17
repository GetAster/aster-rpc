//go:build cgo

package aster

/*
#include <stdint.h>
#include <string.h>

#include "aster_ffi.h"
*/
import "C"

import "fmt"

// hlcDefaultMaxOffsetMs is aster_hlc_config_t.max_offset_ms when 0 is given.
const hlcDefaultMaxOffsetMs = uint32(C.ASTER_HLC_MAX_OFFSET_MS_DEFAULT)

// setHLCNative copies the [hlc] settings into n's library storage
// (aster_config_set_hlc, C ABI 9.6). The caller releases n.
func (c *AsterConfig) setHLCNative(n *C.aster_config_t) error {
	if !c.HLCEnabled && (c.HLCMaxOffsetMs == 0 || c.HLCMaxOffsetMs == hlcDefaultMaxOffsetMs) {
		return nil
	}
	var h C.aster_hlc_config_t
	h.struct_size = C.uint32_t(C.sizeof_aster_hlc_config_t)
	h.enabled = boolToUint32(c.HLCEnabled)
	h.max_offset_ms = C.uint32_t(c.HLCMaxOffsetMs)
	if err := ffiStatus(func() C.int32_t { return C.aster_config_set_hlc(n, &h) }); err != nil {
		return fmt.Errorf("aster_config_set_hlc: %w", err)
	}
	return nil
}

// hlcFromNative reads the [hlc] settings of n (aster_config_hlc).
func (c *AsterConfig) hlcFromNative(n *C.aster_config_t) {
	var h C.aster_hlc_config_t
	h.struct_size = C.uint32_t(C.sizeof_aster_hlc_config_t)
	if C.aster_config_hlc(n, &h) != C.ASTER_STATUS_OK {
		return
	}
	c.HLCEnabled = h.enabled != 0
	c.HLCMaxOffsetMs = uint32(h.max_offset_ms)
}
