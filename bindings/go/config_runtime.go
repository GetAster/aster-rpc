//go:build cgo

package aster

/*
#include <stdint.h>

#include "aster_ffi.h"
*/
import "C"

import (
	"context"
	"fmt"
)

// defaultMaxInflightOperations is the library's operation budget for
// aster_runtime_config_t.max_inflight_operations = 0.
const defaultMaxInflightOperations = 4096

// runtimeFromNative reads the [runtime] max_inflight_operations the config
// loader parsed (aster_config_max_inflight_operations, C ABI 9.30). 0 = not set.
func (c *AsterConfig) runtimeFromNative(n *C.aster_config_t) {
	var v C.uint32_t
	if C.aster_config_max_inflight_operations(n, &v) != C.ASTER_STATUS_OK {
		return
	}
	c.MaxInflightOperations = uint32(v)
}

// RuntimeConfig is the configuration of the runtime a node started from this
// config creates for itself: the worker count and event queue of a server
// runtime, and the config's operation budget.
func (c AsterConfig) RuntimeConfig() RuntimeConfig {
	return RuntimeConfig{
		WorkerThreads:         0,
		EventQueueCapacity:    4096,
		MaxInflightOperations: c.MaxInflightOperations,
	}
}

// newRuntimeFor starts the runtime a node of cfg creates for itself.
func newRuntimeFor(cfg AsterConfig) (*Runtime, error) {
	return NewRuntime(context.Background(), cfg.RuntimeConfig())
}

// checkInherited refuses a config whose explicit operation budget differs from
// the budget of the runtime its node starts on: the runtime's owner set it
// once, and a node attached to it accepts an omitted or matching value only.
func (c AsterConfig) checkInherited(rt *Runtime) error {
	if c.MaxInflightOperations != 0 && c.MaxInflightOperations != rt.MaxInflightOperations() {
		return fmt.Errorf("config max_inflight_operations %d, but the runtime the node starts on was created with %d: the runtime's owner sets it once: %w",
			c.MaxInflightOperations, rt.MaxInflightOperations(), ErrInvalidArgument)
	}
	return nil
}
