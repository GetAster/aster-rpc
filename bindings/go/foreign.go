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
	"unsafe"
)

// Admission of peers enrolled under other roots (C ABI 9.5; Rust
// aster::enrollment::foreign, design
// _internal/docs/aster-rpc/261025_cross-org-consumer-access.md). A server
// with Foreign.Roots admits a partner node whose chain is anchored at a
// pinned root, with external.* roles only and on RPC only, and serves
// aster.ops.Manifests; a client connecting to a Foreign.Servers entry asks
// that server for admission instead of enrolling with it.

// ForeignConfig is the [foreign] section (Rust aster::ForeignConfig; env
// ASTER_FOREIGN_*). It needs Enrollment to be enabled.
type ForeignConfig struct {
	// Roots are the pinned foreign roots of the built-in handler
	// ([[foreign.roots]], ASTER_FOREIGN_ROOTS as a JSON array).
	Roots []ForeignRootConfig `json:"roots"`
	// GrantableRoles, when non-nil, are the only roles any grant may hold.
	GrantableRoles []string `json:"grantable_roles"`
	// MaxPeers bounds the foreign sessions held at once (nil: 256).
	MaxPeers *uint64 `json:"max_peers,omitempty"`
	// MaxLifetimeSecs is the longest admission a grant may ask for (nil: 3600).
	MaxLifetimeSecs *uint64 `json:"max_lifetime_secs,omitempty"`
	// HandlerTimeoutMillis bounds a decision (nil: 1000).
	HandlerTimeoutMillis *uint64 `json:"handler_timeout_ms,omitempty"`
	// Servers are the servers under other roots a client is admitted by
	// ([[foreign.servers]], ASTER_FOREIGN_SERVERS as a JSON array).
	Servers []ForeignServerConfig `json:"servers"`
	// ServiceRoots are the service roots (hex) whose owner-written service
	// links this node honours (service_roots, ASTER_FOREIGN_SERVICE_ROOTS);
	// a link naming any other root is ignored.
	ServiceRoots []string `json:"service_roots,omitempty"`
}

// ForeignRootConfig is one pinned foreign root: a node presenting a chain
// anchored at Root (naming Audience, when set) gets Roles, plus the roles
// its signed scopes and tags map to. Every role must be external.*.
type ForeignRootConfig struct {
	// Root is the foreign root's public key, 64 hex characters.
	Root     string              `json:"root"`
	Audience string              `json:"audience,omitempty"`
	Roles    []string            `json:"roles"`
	Scopes   map[string][]string `json:"scopes,omitempty"`
	Tags     map[string][]string `json:"tags,omitempty"`
	// Attributes every admitted node of this root gets, such as a tenant
	// label; no key may start with "aster.".
	Attributes map[string]string `json:"attributes,omitempty"`
	// LifetimeSecs is how long an admission lasts (nil: 900).
	LifetimeSecs *uint64 `json:"lifetime_secs,omitempty"`
	// Namespaces (hex) are Docs namespaces this root's nodes may reconcile
	// with this node; each must be registered as grantable.
	Namespaces []string `json:"namespaces,omitempty"`
}

// ForeignServerConfig is one server under another root, for a client.
type ForeignServerConfig struct {
	// NodeID is the server's node id, 64 hex characters.
	NodeID string `json:"node_id"`
	// PresentCredential presents this node's credential (nil: true).
	PresentCredential *bool `json:"present_credential,omitempty"`
	// TokenFile holds an application token to present, read at connect.
	TokenFile string `json:"token_file,omitempty"`
}

// ForeignAnswer is a server's foreign admission of this node.
type ForeignAnswer struct {
	Admitted bool     `json:"admitted"`
	Roles    []string `json:"roles"`
	// Contracts are the ids of the contracts this node may call at least
	// one method of.
	Contracts []string `json:"contracts"`
	// ExpiresAt is in Unix seconds.
	ExpiresAt uint64 `json:"expires_at"`
}

// CallerAdmission is what admitted a call's peer (Rust
// CallContext::admission).
type CallerAdmission struct {
	// Origin is "internal" (this root) or "foreign" (another root).
	Origin string `json:"origin"`
	// Root is the root that vouches for the peer, hex: for a foreign peer
	// its organisation or tenant; "" when it presented only a token.
	Root string `json:"root"`
	// Claims are what Root and its issuers signed about the node, exactly
	// as signed. They are never in CallInfo.Attributes.
	Claims *SignedClaims `json:"claims"`
	// Granted is the foreign admission handler's grant (foreign peers).
	Granted *ForeignGrant `json:"granted"`
}

// IsForeign reports whether the peer was admitted from another root.
func (a *CallerAdmission) IsForeign() bool { return a != nil && a.Origin == "foreign" }

// SignedClaims are a node's claims as its root signed them.
type SignedClaims struct {
	Attributes   map[string]ClaimValue `json:"attributes"`
	Scopes       []string              `json:"scopes"`
	Tags         []string              `json:"tags"`
	CredentialID string                `json:"credential_id"`
	ExpiresAt    *uint64               `json:"expires_at"`
	// Issuers are the issuer keys, hex, leaf first; the last is the root.
	Issuers []string `json:"issuers"`
}

// ClaimValue is one typed claim value: Type is bool, int, float or string.
type ClaimValue struct {
	Type  string `json:"type"`
	Value any    `json:"value"`
}

// ForeignGrant is what a foreign admission handler granted.
type ForeignGrant struct {
	Roles      []string          `json:"roles"`
	Attributes map[string]string `json:"attributes"`
	ExpiresAt  uint64            `json:"expires_at"`
}

// Admission is what admitted this call's peer (aster_dispatch_admission),
// nil without enrollment or over a transport that cannot prove the peer.
// Read it while the call is live.
func (ci *CallInfo) Admission() *CallerAdmission {
	if ci.server == nil {
		return nil
	}
	return ci.server.ds.admission(ci.CallID)
}

func (d *dispatchServer) admission(callID uint64) *CallerAdmission {
	var ptr *C.uint8_t
	var n C.uint32_t
	var buf C.uint64_t
	if C.aster_dispatch_admission(d.rt, d.handle, C.uint64_t(callID), &ptr, &n, &buf) != C.ASTER_STATUS_OK {
		return nil
	}
	var raw []byte
	if n > 0 {
		raw = C.GoBytes(unsafe.Pointer(ptr), C.int(n))
	}
	d.releaseBuffer(buf)
	if len(raw) == 0 {
		return nil
	}
	var a CallerAdmission
	if json.Unmarshal(raw, &a) != nil {
		return nil
	}
	return &a
}

// ForeignAdmission is the foreign admission server granted this client
// (server is its node id), nil when it enrolled with it or has not
// connected.
func (e *Enrollment) ForeignAdmission(server string) *ForeignAnswer {
	e.mu.Lock()
	defer e.mu.Unlock()
	return e.foreign[server]
}
