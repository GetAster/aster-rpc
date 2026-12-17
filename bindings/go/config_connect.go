//go:build cgo

package aster

/*
#include <stdint.h>
#include <stddef.h>

#include "aster_ffi.h"
*/
import "C"

import (
	"encoding/json"
	"fmt"
)

// Failover values for ConnectConfig.Failover.
const (
	FailoverAny      = "any"       // move to another candidate (idempotent methods after delivery)
	FailoverSameNode = "same-node" // retry the same node only
	FailoverNone     = "none"      // the first failure goes to the caller
)

// ConnectConfig is [connect]: peer selection and the call policy (deadline,
// retry, breaker), mirroring the TOML and JSON
// shape of Rust's ConnectConfig exactly (env ASTER_CONNECT_*). Unset fields
// take Rust's defaults. A client started with a configured Connect has a
// selected channel (AsterClient.Selected). EndpointAddr (the single server
// address) is AsterConfig.EndpointAddr.
type ConnectConfig struct {
	Selector        string                   `json:"selector,omitempty"`
	Sources         []string                 `json:"sources,omitempty"` // "static", "registry"
	Registry        string                   `json:"registry,omitempty"`
	EndpointAddrs   []string                 `json:"endpoint_addrs,omitempty"`
	TrustPublished  string                   `json:"trust_published,omitempty"` // admitted, never, unverified
	Failover        string                   `json:"failover,omitempty"`
	DeadlineMs      *uint64                  `json:"deadline_ms,omitempty"` // whole-call budget; 0 = none
	WarmConnections uint32                   `json:"warm_connections,omitempty"`
	Rank            *ConnectRank             `json:"rank,omitempty"`
	Retry           *ConnectRetry            `json:"retry,omitempty"`
	Breaker         *ConnectBreaker          `json:"breaker,omitempty"`
	Targets         map[string]ConnectTarget `json:"targets,omitempty"`
}

// ConnectRank is [connect.rank].
type ConnectRank struct {
	Prefer []string `json:"prefer,omitempty"` // "locality", "observed"
}

// ConnectRetry is [connect.retry].
type ConnectRetry struct {
	AttemptTimeoutMs *uint64 `json:"attempt_timeout_ms,omitempty"`
	MaxAttempts      *uint32 `json:"max_attempts,omitempty"`
	BackoffMs        *uint64 `json:"backoff_ms,omitempty"`     // first backoff, doubling; default 100
	MaxBackoffMs     *uint64 `json:"max_backoff_ms,omitempty"` // backoff ceiling; default 5000
}

// ConnectBreaker is [connect.breaker].
type ConnectBreaker struct {
	AfterFailures *uint32 `json:"after_failures,omitempty"` // 0 = breaker off
	ForMs         *uint64 `json:"for_ms,omitempty"`
}

// ConnectTarget is [connect.targets.<name>]: the services it covers (patterns)
// plus any per-target override of the settings above.
type ConnectTarget struct {
	Services         []string        `json:"services"`
	Selector         string          `json:"selector,omitempty"`
	SelectorReplaces bool            `json:"selector_replaces,omitempty"`
	Sources          []string        `json:"sources,omitempty"`
	EndpointAddrs    []string        `json:"endpoint_addrs,omitempty"`
	Failover         string          `json:"failover,omitempty"`
	DeadlineMs       *uint64         `json:"deadline_ms,omitempty"`
	WarmConnections  *uint32         `json:"warm_connections,omitempty"`
	Rank             *ConnectRank    `json:"rank,omitempty"`
	Retry            *ConnectRetry   `json:"retry,omitempty"`
	Breaker          *ConnectBreaker `json:"breaker,omitempty"`
	// HolderVia is where a holder= term (SelectorHolder) finds the lease
	// holder: "grantor:<target name>" or "coordination:<group hex>/<namespace>".
	HolderVia string `json:"holder_via,omitempty"`
	// HolderSeeds are seed tickets for a coordination: authority (local: a
	// NodeConfig override cannot set it).
	HolderSeeds []string `json:"holder_seeds,omitempty"`
}

// IsConfigured reports whether any setting asks for selection beyond one
// static address (Rust ConnectConfig::is_configured; EndpointAddr alone is
// not selection, and neither is the call policy alone: Failover, DeadlineMs,
// Retry and Breaker apply to a one-server client's connection).
func (c ConnectConfig) IsConfigured() bool {
	c.Failover, c.DeadlineMs, c.Retry, c.Breaker = "", nil, nil, nil
	return c.isSet()
}

// isSet reports whether any [connect] field is set.
func (c ConnectConfig) isSet() bool {
	b, err := json.Marshal(c)
	return err == nil && string(b) != "{}"
}

// connectJSON is the aster_config_set_connect object: [connect] plus
// endpoint_addr.
type connectJSON struct {
	EndpointAddr string `json:"endpoint_addr,omitempty"`
	ConnectConfig
}

// setConnectNative copies EndpointAddr and Connect into n's library storage
// (aster_config_set_connect). The caller releases n.
func (c *AsterConfig) setConnectNative(a *cArena, n *C.aster_config_t) error {
	if c.EndpointAddr == "" && !c.Connect.isSet() {
		return nil
	}
	b, err := json.Marshal(connectJSON{EndpointAddr: c.EndpointAddr, ConnectConfig: c.Connect})
	if err != nil {
		return fmt.Errorf("Connect: %w", err)
	}
	if err := ffiStatus(func() C.int32_t { return C.aster_config_set_connect(n, a.bytes(b)) }); err != nil {
		return fmt.Errorf("aster_config_set_connect: %w", err)
	}
	return nil
}

// connectFromNative reads [connect] and endpoint_addr back from n
// (aster_config_connect).
func (c *AsterConfig) connectFromNative(n *C.aster_config_t) {
	var out C.aster_bytes_t
	if C.aster_config_connect(n, &out) != C.ASTER_STATUS_OK {
		return
	}
	var j connectJSON
	if err := json.Unmarshal(viewBytes(out), &j); err != nil {
		return
	}
	c.Connect = j.ConnectConfig
	if j.EndpointAddr != "" {
		c.EndpointAddr = j.EndpointAddr
	}
}
