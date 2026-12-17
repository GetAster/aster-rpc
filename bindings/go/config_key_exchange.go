//go:build cgo

package aster

/*
#include <stdint.h>

#include "aster_ffi.h"
*/
import "C"

import (
	"fmt"
	"strings"
)

// Key-exchange policies for AsterConfig.InfrastructureKeyExchange and
// AsterConfig.HTTPKeyExchange (C ABI aster_key_exchange_policy_t).
const (
	// KeyExchangePrefer offers the post-quantum hybrid X25519MLKEM768 first
	// and accepts X25519 from a server that has no hybrid. The default.
	KeyExchangePrefer = "prefer"
	// KeyExchangeRequire offers and accepts only the hybrid.
	KeyExchangeRequire = "require"
)

// keyExchangeToNative maps a policy spelling to its aster_key_exchange_policy_t
// value; "" is the default, as for Discovery.
func keyExchangeToNative(setting, value string) (C.uint32_t, error) {
	switch strings.ToLower(strings.TrimSpace(value)) {
	case "", KeyExchangePrefer:
		return C.uint32_t(C.ASTER_KEY_EXCHANGE_PREFER), nil
	case KeyExchangeRequire:
		return C.uint32_t(C.ASTER_KEY_EXCHANGE_REQUIRE), nil
	default:
		return 0, fmt.Errorf("%s %q: want prefer or require: %w", setting, value, ErrInvalidArgument)
	}
}

func keyExchangeFromNative(v C.uint32_t) string {
	if v == C.uint32_t(C.ASTER_KEY_EXCHANGE_REQUIRE) {
		return KeyExchangeRequire
	}
	return KeyExchangePrefer
}

// setKeyExchangeNative copies the key-exchange policies into n's library
// storage (aster_config_set_key_exchange). The caller releases n. Both
// default: nothing is set, so no storage is allocated for them.
func (c *AsterConfig) setKeyExchangeNative(n *C.aster_config_t) error {
	infrastructure, err := keyExchangeToNative("InfrastructureKeyExchange", c.InfrastructureKeyExchange)
	if err != nil {
		return err
	}
	http, err := keyExchangeToNative("HTTPKeyExchange", c.HTTPKeyExchange)
	if err != nil {
		return err
	}
	prefer := C.uint32_t(C.ASTER_KEY_EXCHANGE_PREFER)
	if infrastructure == prefer && http == prefer {
		return nil
	}
	if err := ffiStatus(func() C.int32_t {
		return C.aster_config_set_key_exchange(n, infrastructure, http)
	}); err != nil {
		return fmt.Errorf("aster_config_set_key_exchange: %w", err)
	}
	return nil
}

// keyExchangeFromNative reads the key-exchange policies of n
// (aster_config_key_exchange).
func (c *AsterConfig) keyExchangeFromNative(n *C.aster_config_t) {
	var infrastructure, http C.uint32_t
	if C.aster_config_key_exchange(n, &infrastructure, &http) != C.ASTER_STATUS_OK {
		return
	}
	c.InfrastructureKeyExchange = keyExchangeFromNative(infrastructure)
	c.HTTPKeyExchange = keyExchangeFromNative(http)
}
