//go:build cgo

package aster

/*
#include <stdint.h>
#include <stddef.h>

#include "aster_ffi.h"
*/
import "C"

import (
	"bytes"
	"encoding/hex"
	"encoding/json"
	"fmt"
	"os"
	"strconv"
	"strings"

	"github.com/BurntSushi/toml"
)

// Portmapper selects NAT port mapping (aster_portmapper_t).
type Portmapper uint32

const (
	PortmapperDefault  Portmapper = C.ASTER_PORTMAPPER_DEFAULT // unset: the Rust default
	PortmapperEnabled  Portmapper = C.ASTER_PORTMAPPER_ENABLED
	PortmapperDisabled Portmapper = C.ASTER_PORTMAPPER_DISABLED
)

// TransportConfig tunes QUIC (aster_config_t.transport_*). Nil keeps the Rust
// default.
type TransportConfig struct {
	MaxConcurrentBidiStreams  *uint64
	MaxConcurrentUniStreams   *uint64
	StreamReceiveWindow       *uint64
	ReceiveWindow             *uint64
	SendWindow                *uint64
	MaxIdleTimeoutMs          *uint64
	KeepAliveIntervalMs       *uint64
	InitialMtu                *uint32
	MtuDiscoveryUpperBound    *uint32
	DatagramReceiveBufferSize *uint64
	DatagramSendBufferSize    *uint64
	SendFairness              *bool
	EnableSegmentationOffload *bool
}

// AsterConfig configures a node (and an AsterServer / AsterClient). The node
// knobs map one-to-one onto the C ABI aster_config_t and are resolved by the
// Rust aster::AsterConfig, so ConfigFromEnv / ConfigFromTOML read ASTER_*
// variables and aster.toml exactly as the Rust SDK and the other bindings do.
//
//	cfg, err := aster.ConfigFromEnv()
//	cfg.RelayMode, cfg.BindAddr = "disabled", "127.0.0.1:0"
//	node, err := aster.StartNode(ctx, cfg, aster.NodeOptions{})
//
// The binding-level settings at the end (trust, connect, logging) are read
// from the same sources by this package.
type AsterConfig struct {
	// RelayMode: "" / "default", "disabled", "staging", "custom" (with
	// RelayURLs), or a relay URL (= custom with that URL).
	RelayMode string
	RelayURLs []string
	// SecretKey is a 32-byte Ed25519 secret key; nil = SecretKeyFile or ephemeral.
	SecretKey     []byte
	SecretKeyFile string
	// StoragePath is the persistent store directory; "" = in memory.
	StoragePath  string
	GCIntervalMs uint64
	// BindAddr, e.g. "127.0.0.1:0"; "" = all interfaces. An IPv4 address
	// pins only the IPv4 socket; set BindAddrV6 to pin the IPv6 one.
	BindAddr string
	// BindAddrV6 pins the IPv6 socket, e.g. "[::]:7842" (C ABI 7.3). Env
	// ASTER_BIND_ADDR_V6; TOML [network] bind_addr_v6.
	BindAddrV6 string
	// AdvertiseAddrs are extra direct addresses ("IP:port") the node is
	// reachable on but cannot discover, e.g. a NodePort or load balancer.
	// Published with the discovered ones; hints only, since peers still
	// verify the node key in the TLS handshake. Env ASTER_ADVERTISE_ADDRS
	// (comma-separated); TOML [network] advertise_addrs.
	AdvertiseAddrs []string
	// PeerAddrs are address tickets ("aster1...", Open credential) of peers
	// this node may dial, loaded into its address book while the endpoint is
	// built: before enrollment, docs sync or a voter dial (C ABI 9.34).
	// Routing hints only: they never admit a peer. An invalid entry fails the
	// start by position, without echoing it. Env ASTER_PEER_ADDRS
	// (comma-separated); TOML [network] peer_addrs.
	PeerAddrs []string
	// RelayCACerts are PEM files whose CA certificates are trusted for relay
	// TLS, in addition to the WebPKI roots (only them with RelayCAOnly): a
	// self-hosted relay with a private-CA certificate. Relay transport
	// security only; peer identity is unaffected. Env ASTER_RELAY_CA_CERTS
	// (comma-separated); TOML [network] relay_ca_certs / relay_ca_only.
	RelayCACerts []string
	RelayCAOnly  bool
	// InfrastructureKeyExchange is whether TLS to relays, DNS and pkarr (not
	// to peers) may fall back to classical X25519 key exchange (C ABI 9.38):
	// "" / KeyExchangePrefer offers the post-quantum hybrid X25519MLKEM768
	// first and accepts X25519 from servers without it, as n0's relays do;
	// KeyExchangeRequire offers only the hybrid and fails the start while the
	// node still uses n0's relays or n0's address lookup (RelayMode default or
	// staging, Discovery default). Connections between Aster endpoints always
	// require the hybrid. Any other value is ErrInvalidArgument. Env
	// ASTER_INFRASTRUCTURE_KEY_EXCHANGE; TOML [network]
	// infrastructure_key_exchange.
	InfrastructureKeyExchange string
	// HTTPKeyExchange is whether the HTTP, HTTP/3 and WebTransport listeners
	// also serve classical key exchange (C ABI 9.38): "" / KeyExchangePrefer
	// serves a client without the hybrid; KeyExchangeRequire refuses it, and
	// TLS 1.2 clients, on every listener. Env ASTER_HTTP_KEY_EXCHANGE; TOML
	// [network] http_key_exchange.
	HTTPKeyExchange string
	// Discovery is "" / DiscoveryDefault (n0 at iroh.link), DiscoveryNone,
	// DiscoveryLocal (mDNS only) or DiscoveryCustom (only DiscoveryDNSOrigin
	// and DiscoveryPkarrRelays; setting either selects it). Env
	// ASTER_DISCOVERY, ASTER_DISCOVERY_DNS_ORIGIN, ASTER_DISCOVERY_PKARR_RELAYS;
	// TOML [network] discovery, discovery_dns_origin, discovery_pkarr_relays.
	Discovery            string
	DiscoveryDNSOrigin   string
	DiscoveryPkarrRelays []string
	// MetricsPeerLabels labels aster.peer.bytes per peer (aster.peer)
	// instead of by locality level: the first MetricsPeerLabelCap peers seen
	// keep their own series, later ones count under _OTHER (C ABI 7.4). Env
	// ASTER_METRICS_PEER_LABELS / ASTER_METRICS_PEER_LABEL_CAP; TOML
	// [metrics] peer_labels / peer_label_cap. MetricsPeerLabelCap 0 = the
	// default (64).
	MetricsPeerLabels   bool
	MetricsPeerLabelCap uint32
	// AnswerCallsOnDialedConnections enables serving new dialed RPC connections.
	// Off by default; admission remains unchanged. Env ASTER_ANSWER_CALLS_ON_DIALED_CONNECTIONS; TOML [rpc].
	AnswerCallsOnDialedConnections bool

	// ResponseBufferBytes is the most encoded response bytes one served call
	// may hold queued or in flight in the transport writer (Rust
	// AsterConfig::response_buffer_bytes). nil = the built-in 128 MiB. A
	// method may tighten it with the ResponseBufferBytes MethodOption; the
	// tighter applies. A single wire-legal item above it still passes, taking
	// the whole allowance, so one call is bounded by the larger of this and one
	// legal encoded item; producers wait instead of failing. A pointer to 0
	// (or past the representable maximum) is refused. ServerOptions.
	// ResponseBufferBytes overrides it. Env ASTER_RESPONSE_BUFFER_BYTES; TOML
	// [rpc] response_buffer_bytes.
	ResponseBufferBytes *uint64

	// HLCEnabled stamps docs entries from the node's hybrid logical clock and
	// carries it in RPC call metadata (C ABI 9.6). Clock health and step
	// detection run whatever it is. Env ASTER_HLC_ENABLED; TOML [hlc]
	// enabled. HLCMaxOffsetMs is the tolerated clock offset between nodes
	// (0 = the default, 500); a remote timestamp more than twice it ahead is
	// refused, and peers must agree on it. Env ASTER_HLC_MAX_OFFSET_MS; TOML
	// [hlc] max_offset_ms.
	HLCEnabled     bool
	HLCMaxOffsetMs uint32

	// MaxInflightOperations is the operation budget of the library runtime a
	// node, server or client started from this config creates for itself (C
	// ABI 9.30): 0 = the library default (4096), otherwise a positive count
	// that the loader validated (zero, negative, overflowing values fail the
	// load). Env ASTER_RUNTIME_MAX_INFLIGHT_OPERATIONS; TOML [runtime]
	// max_inflight_operations. Starting on an existing runtime
	// (NodeOptions.Runtime or Gate) inherits that runtime's budget: this must
	// then be 0 or equal to it, else the start fails with ErrInvalidArgument.
	// A binding-runtime limit: the Rust native facade ignores it. Event queue
	// capacity is a separate limit.
	MaxInflightOperations uint32

	// DocsCacheBytes bounds, in bytes, the page cache of the persistent
	// document store (docs.redb); BlobsCacheBytes does the same for the
	// persistent blob store's metadata database (blobs.db). nil = redb's
	// default (1 GiB). The cache grows up to the bound as pages are read, so
	// it bounds that store's share of resident memory; a smaller cache costs
	// reads from disk. Ignored by in-memory nodes. A pointer to 0 is refused
	// when the node starts. Env ASTER_DOCS_CACHE_BYTES /
	// ASTER_BLOBS_CACHE_BYTES; TOML [storage] docs_cache_bytes /
	// blobs_cache_bytes.
	DocsCacheBytes  *uint64
	BlobsCacheBytes *uint64

	// EndpointLeaseRefreshMs is how often a server renews its registry
	// endpoint leases, in milliseconds; EndpointLeaseTtlMs is how long each
	// renewal keeps them fresh (C ABI 9.10). nil = the defaults, 60 000 and
	// 180 000 (60 s and 180 s). The server refuses to start when the refresh
	// is 0, the ttl is not greater than the refresh, or the ttl exceeds one
	// hour (3 600 000). Env ASTER_ENDPOINT_LEASE_REFRESH_MS /
	// ASTER_ENDPOINT_LEASE_TTL_MS; TOML [registry] endpoint_lease_refresh_ms /
	// endpoint_lease_ttl_ms.
	EndpointLeaseRefreshMs *uint64
	EndpointLeaseTtlMs     *uint64
	// ALPNs the node accepts, in addition to those added by a server/client.
	ALPNs        []string
	IdentityFile string
	ProxyURL     string
	ProxyFromEnv bool
	// HookTimeoutMs is the admission-hook timeout; 0 = 5000 ms.
	HookTimeoutMs uint64
	// HookFailureMode is what a stalled or missing admission loop does after
	// HookTimeoutMs: HookFailClosed (the default, and the zero value since
	// C ABI 7.0) rejects, HookFailOpen (explicit opt-in) accepts.
	HookFailureMode uint32
	// EnableHooks raises admission events (Node.Admissions) when no Gate is attached.
	EnableHooks          bool
	EnableMonitoring     bool
	LocalDiscovery       bool
	ClearIPTransports    bool
	ClearRelayTransports bool
	Portmapper           Portmapper
	Transport            TransportConfig
	// BlobZstdLevel is the zstd level for blob transport (Rust
	// AsterConfig::blob_zstd_level): nil = the default (3), 0 = off (the node
	// serves and fetches blobs on the plain ALPN only), 1..19 = that level
	// (larger values are clamped to 19). Env ASTER_BLOB_ZSTD_LEVEL; TOML
	// [storage] blob_zstd_level.
	BlobZstdLevel *int
	// ReuseLastPort re-binds a persistent node's last UDP ports on restart
	// (Rust AsterConfig::reuse_last_port): nil = the default (on). Env
	// ASTER_REUSE_LAST_PORT; TOML [network] reuse_last_port.
	ReuseLastPort *bool

	// ── Trust and Enrollment ([trust], [enrollment]; design §15.3) ──
	//
	// Read by ConfigFromEnv / ConfigFromTOML through the Rust
	// aster::AsterConfig, so names, defaults and precedence (defaults < TOML
	// < environment < code) are the Rust SDK's exactly. A node is open
	// exactly when enrollment is not configured (IsEnrollmentEnabled).

	// RootPubkey (32 bytes) or RootPubkeyFile (64 hex, or JSON
	// {"public_key": "<hex>"}) is the trusted root. Env
	// ASTER_ROOT_PUBKEY(_FILE); TOML [trust] root_pubkey(_file).
	RootPubkey     []byte
	RootPubkeyFile string
	// NextRootCommitment (64 hex), RootSeq and RootRotations are the root
	// rotation pin; without the commitment every rotation statement is
	// refused. Env ASTER_NEXT_ROOT_COMMITMENT, ASTER_ROOT_SEQ,
	// ASTER_ROOT_ROTATIONS (comma-separated); TOML [trust]
	// next_root_commitment, root_seq, root_rotations.
	NextRootCommitment string
	RootSeq            uint64
	RootRotations      []string
	// EnrollmentCredentialFile is this node's credential chain file (aster
	// enroll node --out); EnrollmentCredentialChain is the chain inline and
	// wins over the file. Either enables enrollment. Env
	// ASTER_ENROLLMENT_CREDENTIAL / ASTER_ENROLLMENT_CREDENTIAL_CHAIN; TOML
	// [trust] enrollment_credential / enrollment_credential_chain.
	EnrollmentCredentialFile  string
	EnrollmentCredentialChain string
	// Enrollment is the [enrollment] section (ASTER_ENROLLMENT_*).
	Enrollment EnrollmentConfig
	// Foreign is the [foreign] section (ASTER_FOREIGN_*; C ABI 9.5):
	// admitting peers from other roots, and the servers under other roots
	// this node is admitted by.
	Foreign ForeignConfig

	// ── Gateway identity ([identity], [remote_config]; C ABI 7.7) ──

	// Identity is [identity] and [identity.publisher]: calls on behalf of
	// users, trusted identity providers, token limits and the issuer-key
	// publisher (ASTER_IDENTITY_*).
	Identity IdentityConfig
	// RemoteConfig is [remote_config]: aster.ops.NodeConfig on or off, and
	// sections locked against remote overrides (ASTER_REMOTE_CONFIG_*).
	RemoteConfig RemoteConfig

	// ── Binding-level settings ──

	// EndpointAddr is [connect] endpoint_addr / ASTER_ENDPOINT_ADDR: the one
	// server a client without Connect settings talks to. Round-trips through
	// aster_config_set_connect with Connect.
	EndpointAddr string
	// Connect is [connect]: peer selection (ASTER_CONNECT_*). When it is
	// configured (Connect.IsConfigured), StartClient opens a selected channel,
	// AsterClient.Selected.
	Connect ConnectConfig

	LogFormat string // "text" or "json"
	LogLevel  string
	LogMask   bool

	// Ops listener (/healthz, /readyz, /metrics; Rust aster::ops). Env
	// ASTER_HEALTH_PORT / _HOST / _ENABLED; TOML [health] port / host / enabled.
	// HealthPort 0 = disabled unless HealthEnabled is true (then ephemeral).
	HealthPort uint16
	// HealthHost: "" = 127.0.0.1 (localhost only; pod probes need "0.0.0.0").
	HealthHost string
	// HealthEnabled forces the listener on or off; nil = on when HealthPort != 0.
	HealthEnabled *bool
}

// IsHealthEnabled reports whether StartServer starts the ops listener from
// this config: HealthEnabled when set, else HealthPort != 0.
func (c *AsterConfig) IsHealthEnabled() bool {
	if c.HealthEnabled != nil {
		return *c.HealthEnabled
	}
	return c.HealthPort != 0
}

func bindingDefaults(c *AsterConfig) {
	c.LogFormat = "text"
	c.LogLevel = "info"
	c.LogMask = true
	c.HealthHost = "127.0.0.1"
}

// DefaultConfig returns the Rust defaults (aster_config_init).
func DefaultConfig() AsterConfig {
	var n C.aster_config_t
	if acceptABI() == nil {
		C.aster_config_init(&n)
	}
	var c AsterConfig
	bindingDefaults(&c)
	c.fromNative(&n)
	return c
}

// ConfigFromEnv is Rust AsterConfig::from_env plus the binding-level ASTER_*
// variables. A malformed variable is an error (ErrInvalidArgument).
func ConfigFromEnv() (AsterConfig, error) {
	if err := acceptABI(); err != nil {
		return AsterConfig{}, err
	}
	var n C.aster_config_t
	if err := ffiStatus(func() C.int32_t { return C.aster_config_from_env(&n) }); err != nil {
		return AsterConfig{}, fmt.Errorf("aster_config_from_env: %w", err)
	}
	defer C.aster_config_release(&n)
	var c AsterConfig
	bindingDefaults(&c)
	c.fromNative(&n)
	if err := c.applyBindingEnv(); err != nil {
		return AsterConfig{}, err
	}
	var trust C.aster_bytes_t
	if err := wrapCall("aster_config_enrollment_from_env", func() C.int32_t { return C.aster_config_enrollment_from_env(&trust) }); err != nil {
		return AsterConfig{}, err
	}
	if err := c.applyTrustJSON(trust); err != nil {
		return AsterConfig{}, err
	}
	return c, nil
}

// ConfigFromTOML is Rust AsterConfig::from_file (the file, then ASTER_*
// overrides) plus the file's [trust] / [connect] / [logging] sections and
// their env overrides.
func ConfigFromTOML(path string) (AsterConfig, error) {
	if err := acceptABI(); err != nil {
		return AsterConfig{}, err
	}
	var a cArena
	defer a.free()
	var n C.aster_config_t
	if err := ffiStatus(func() C.int32_t { return C.aster_config_from_toml(a.str(path), &n) }); err != nil {
		return AsterConfig{}, fmt.Errorf("aster_config_from_toml(%s): %w", path, err)
	}
	defer C.aster_config_release(&n)
	var c AsterConfig
	bindingDefaults(&c)
	c.fromNative(&n)
	if err := c.applyBindingTOML(path); err != nil {
		return AsterConfig{}, err
	}
	if err := c.applyBindingEnv(); err != nil {
		return AsterConfig{}, err
	}
	var trust C.aster_bytes_t
	if err := wrapCall("aster_config_enrollment_from_toml", func() C.int32_t { return C.aster_config_enrollment_from_toml(a.str(path), &trust) }); err != nil {
		return AsterConfig{}, fmt.Errorf("%s: %w", path, err)
	}
	if err := c.applyTrustJSON(trust); err != nil {
		return AsterConfig{}, err
	}
	return c, nil
}

// ResolveRootPubkey returns RootPubkey, else the key in RootPubkeyFile, or nil
// when neither yields a 32-byte key (RootKey reports why).
func (c *AsterConfig) ResolveRootPubkey() []byte {
	key, err := c.RootKey()
	if err != nil {
		return nil
	}
	return key
}

// RootKey returns the configured root public key: RootPubkey, else the key in
// RootPubkeyFile (64 hex, or JSON {"public_key": "<hex>"}, as the Rust config
// reads it); nil when neither is set. When both are set they must agree.
func (c *AsterConfig) RootKey() ([]byte, error) {
	if c.RootPubkey != nil && len(c.RootPubkey) != 32 {
		return nil, fmt.Errorf("RootPubkey: %d bytes, want 32: %w", len(c.RootPubkey), ErrInvalidArgument)
	}
	if c.RootPubkeyFile == "" {
		return c.RootPubkey, nil
	}
	data, err := os.ReadFile(c.RootPubkeyFile)
	if err != nil {
		return nil, fmt.Errorf("RootPubkeyFile: %w", err)
	}
	text := strings.TrimSpace(string(data))
	if strings.HasPrefix(text, "{") {
		var wrapped struct {
			PublicKey string `json:"public_key"`
		}
		if err := json.Unmarshal([]byte(text), &wrapped); err != nil {
			return nil, fmt.Errorf("RootPubkeyFile %s: %w", c.RootPubkeyFile, err)
		}
		text = wrapped.PublicKey
	}
	key, err := hex.DecodeString(text)
	if err != nil || len(key) != 32 {
		return nil, fmt.Errorf("RootPubkeyFile %s: want a 64-hex key: %w", c.RootPubkeyFile, ErrInvalidArgument)
	}
	if c.RootPubkey != nil && !bytes.Equal(c.RootPubkey, key) {
		return nil, fmt.Errorf("RootPubkey and RootPubkeyFile %s hold different keys: %w", c.RootPubkeyFile, ErrInvalidArgument)
	}
	return key, nil
}

// String redacts the secret key.
func (c AsterConfig) String() string {
	key := "nil"
	if c.SecretKey != nil {
		key = "<redacted>"
	}
	return fmt.Sprintf("AsterConfig{RelayMode:%q BindAddr:%q StoragePath:%q ALPNs:%v SecretKey:%s EnableHooks:%v Enrollment:%v}",
		c.RelayMode, c.BindAddr, c.StoragePath, c.ALPNs, key, c.EnableHooks, c.IsEnrollmentEnabled())
}

// ─── aster_config_t marshalling ───────────────────────────────────────────

func (c *AsterConfig) toNative(a *cArena, extraALPNs []string) (C.aster_config_t, error) {
	var n C.aster_config_t
	if err := acceptABI(); err != nil {
		return n, err
	}
	if err := ffiStatus(func() C.int32_t { return C.aster_config_init(&n) }); err != nil {
		return n, fmt.Errorf("aster_config_init: %w", err)
	}

	urls := append([]string(nil), c.RelayURLs...)
	mode := strings.ToLower(strings.TrimSpace(c.RelayMode))
	switch mode {
	case "", "default":
		if len(urls) == 0 {
			n.relay_mode = C.uint32_t(RelayModeDefault)
		} else {
			n.relay_mode = C.uint32_t(RelayModeCustom)
		}
	case "custom":
		n.relay_mode = C.uint32_t(RelayModeCustom)
	case "disabled":
		n.relay_mode = C.uint32_t(RelayModeDisabled)
	case "staging":
		n.relay_mode = C.uint32_t(RelayModeStaging)
	default: // a bare URL means custom (same rule as Rust)
		n.relay_mode = C.uint32_t(RelayModeCustom)
		if len(urls) == 0 {
			urls = append(urls, strings.TrimSpace(c.RelayMode))
		}
	}
	n.relay_urls = a.list(urls)
	if len(c.SecretKey) > 0 {
		if len(c.SecretKey) != 32 {
			return n, fmt.Errorf("secret key must be 32 bytes, got %d: %w", len(c.SecretKey), ErrInvalidArgument)
		}
		n.secret_key = a.bytes(c.SecretKey)
	}
	n.secret_key_file = a.str(c.SecretKeyFile)
	n.storage_path = a.str(c.StoragePath)
	n.gc_interval_ms = C.uint64_t(c.GCIntervalMs)
	n.bind_addr = a.str(c.BindAddr)
	n.alpns = a.list(mergeALPNs(c.ALPNs, extraALPNs))
	n.identity_file = a.str(c.IdentityFile)
	n.proxy_url = a.str(c.ProxyURL)
	n.hook_timeout_ms = C.uint64_t(c.HookTimeoutMs)
	n.hook_failure_mode = C.uint32_t(c.HookFailureMode)
	n.enable_hooks = boolToUint32(c.EnableHooks)
	n.enable_monitoring = boolToUint32(c.EnableMonitoring)
	n.local_discovery = boolToUint32(c.LocalDiscovery)
	n.clear_ip_transports = boolToUint32(c.ClearIPTransports)
	n.clear_relay_transports = boolToUint32(c.ClearRelayTransports)
	n.portmapper = C.uint32_t(c.Portmapper)
	n.proxy_from_env = boolToUint32(c.ProxyFromEnv)
	n.blob_zstd_level = C.ASTER_BLOB_ZSTD_LEVEL_DEFAULT
	if lvl := c.BlobZstdLevel; lvl != nil {
		switch {
		case *lvl < 0:
			return n, fmt.Errorf("BlobZstdLevel must be 0 (off) or a level, got %d: %w", *lvl, ErrInvalidArgument)
		case *lvl == 0:
			n.blob_zstd_level = C.ASTER_BLOB_ZSTD_LEVEL_OFF
		default:
			n.blob_zstd_level = C.int32_t(min(*lvl, C.ASTER_BLOB_ZSTD_LEVEL_MAX))
		}
	}
	n.reuse_last_port = C.ASTER_REUSE_LAST_PORT_DEFAULT
	if c.ReuseLastPort != nil {
		n.reuse_last_port = C.ASTER_REUSE_LAST_PORT_DISABLED
		if *c.ReuseLastPort {
			n.reuse_last_port = C.ASTER_REUSE_LAST_PORT_ENABLED
		}
	}

	var set C.uint32_t
	t := &c.Transport
	u64 := func(v *uint64, bit C.uint32_t, field *C.uint64_t) {
		if v != nil {
			*field = C.uint64_t(*v)
			set |= bit
		}
	}
	u64(t.MaxConcurrentBidiStreams, C.ASTER_TRANSPORT_MAX_CONCURRENT_BIDI_STREAMS, &n.transport_max_concurrent_bidi_streams)
	u64(t.MaxConcurrentUniStreams, C.ASTER_TRANSPORT_MAX_CONCURRENT_UNI_STREAMS, &n.transport_max_concurrent_uni_streams)
	u64(t.StreamReceiveWindow, C.ASTER_TRANSPORT_STREAM_RECEIVE_WINDOW, &n.transport_stream_receive_window)
	u64(t.ReceiveWindow, C.ASTER_TRANSPORT_RECEIVE_WINDOW, &n.transport_receive_window)
	u64(t.SendWindow, C.ASTER_TRANSPORT_SEND_WINDOW, &n.transport_send_window)
	u64(t.MaxIdleTimeoutMs, C.ASTER_TRANSPORT_MAX_IDLE_TIMEOUT_MS, &n.transport_max_idle_timeout_ms)
	u64(t.KeepAliveIntervalMs, C.ASTER_TRANSPORT_KEEP_ALIVE_INTERVAL_MS, &n.transport_keep_alive_interval_ms)
	u64(t.DatagramReceiveBufferSize, C.ASTER_TRANSPORT_DATAGRAM_RECEIVE_BUFFER_SIZE, &n.transport_datagram_receive_buffer_size)
	u64(t.DatagramSendBufferSize, C.ASTER_TRANSPORT_DATAGRAM_SEND_BUFFER_SIZE, &n.transport_datagram_send_buffer_size)
	if t.InitialMtu != nil {
		n.transport_initial_mtu = C.uint32_t(*t.InitialMtu)
		set |= C.ASTER_TRANSPORT_INITIAL_MTU
	}
	if t.MtuDiscoveryUpperBound != nil {
		n.transport_mtu_discovery_upper_bound = C.uint32_t(*t.MtuDiscoveryUpperBound)
		set |= C.ASTER_TRANSPORT_MTU_DISCOVERY_UPPER_BOUND
	}
	if t.SendFairness != nil {
		n.transport_send_fairness = boolToUint32(*t.SendFairness)
		set |= C.ASTER_TRANSPORT_SEND_FAIRNESS
	}
	if t.EnableSegmentationOffload != nil {
		n.transport_enable_segmentation_offload = boolToUint32(*t.EnableSegmentationOffload)
		set |= C.ASTER_TRANSPORT_ENABLE_SEGMENTATION_OFFLOAD
	}
	n.transport_set = set
	// C ABI 7.3: settings without an aster_config_t slot go into n.storage;
	// the caller releases n.
	if err := c.setNetworkNative(a, &n); err != nil {
		return n, err
	}
	if err := c.setPeerAddrsNative(a, &n); err != nil {
		return n, err
	}
	if err := c.setKeyExchangeNative(&n); err != nil {
		return n, err
	}
	if err := c.setMetricsNative(&n); err != nil {
		return n, err
	}
	if err := ffiStatus(func() C.int32_t {
		return C.aster_config_set_answer_calls_on_dialed_connections(&n, boolToUint32(c.AnswerCallsOnDialedConnections))
	}); err != nil {
		return n, err
	}
	if err := c.setResponseBufferNative(&n); err != nil {
		return n, err
	}
	if err := c.setHLCNative(&n); err != nil {
		return n, err
	}
	if err := c.setStorageNative(&n); err != nil {
		return n, err
	}
	if err := c.setRegistryNative(&n); err != nil {
		return n, err
	}
	if err := c.setIdentityNative(a, &n); err != nil {
		return n, err
	}
	if err := c.setConnectNative(a, &n); err != nil {
		return n, err
	}
	return n, nil
}

func mergeALPNs(lists ...[]string) []string {
	seen := map[string]bool{}
	var out []string
	for _, l := range lists {
		for _, a := range l {
			if a != "" && !seen[a] {
				seen[a] = true
				out = append(out, a)
			}
		}
	}
	return out
}

func (c *AsterConfig) fromNative(n *C.aster_config_t) {
	switch uint32(n.relay_mode) {
	case RelayModeCustom:
		c.RelayMode = "custom"
	case RelayModeDisabled:
		c.RelayMode = "disabled"
	case RelayModeStaging:
		c.RelayMode = "staging"
	default:
		c.RelayMode = "default"
	}
	c.RelayURLs = readList(n.relay_urls)
	c.SecretKey = viewBytes(n.secret_key)
	c.SecretKeyFile = string(viewBytes(n.secret_key_file))
	c.StoragePath = string(viewBytes(n.storage_path))
	c.GCIntervalMs = uint64(n.gc_interval_ms)
	c.BindAddr = string(viewBytes(n.bind_addr))
	c.ALPNs = readList(n.alpns)
	c.IdentityFile = string(viewBytes(n.identity_file))
	c.ProxyURL = string(viewBytes(n.proxy_url))
	c.HookTimeoutMs = uint64(n.hook_timeout_ms)
	c.HookFailureMode = uint32(n.hook_failure_mode)
	c.EnableHooks = n.enable_hooks != 0
	c.EnableMonitoring = n.enable_monitoring != 0
	c.LocalDiscovery = n.local_discovery != 0
	c.ClearIPTransports = n.clear_ip_transports != 0
	c.ClearRelayTransports = n.clear_relay_transports != 0
	c.Portmapper = Portmapper(n.portmapper)
	c.ProxyFromEnv = n.proxy_from_env != 0
	c.BlobZstdLevel = nil
	switch lvl := int(n.blob_zstd_level); {
	case lvl == C.ASTER_BLOB_ZSTD_LEVEL_OFF:
		off := 0
		c.BlobZstdLevel = &off
	case lvl > 0:
		c.BlobZstdLevel = &lvl
	}
	c.ReuseLastPort = nil
	switch n.reuse_last_port {
	case C.ASTER_REUSE_LAST_PORT_ENABLED, C.ASTER_REUSE_LAST_PORT_DISABLED:
		reuse := n.reuse_last_port == C.ASTER_REUSE_LAST_PORT_ENABLED
		c.ReuseLastPort = &reuse
	}

	set := n.transport_set
	u64 := func(bit C.uint32_t, v C.uint64_t) *uint64 {
		if set&bit == 0 {
			return nil
		}
		x := uint64(v)
		return &x
	}
	b := func(bit C.uint32_t, v C.uint32_t) *bool {
		if set&bit == 0 {
			return nil
		}
		x := v != 0
		return &x
	}
	c.Transport = TransportConfig{
		MaxConcurrentBidiStreams:  u64(C.ASTER_TRANSPORT_MAX_CONCURRENT_BIDI_STREAMS, n.transport_max_concurrent_bidi_streams),
		MaxConcurrentUniStreams:   u64(C.ASTER_TRANSPORT_MAX_CONCURRENT_UNI_STREAMS, n.transport_max_concurrent_uni_streams),
		StreamReceiveWindow:       u64(C.ASTER_TRANSPORT_STREAM_RECEIVE_WINDOW, n.transport_stream_receive_window),
		ReceiveWindow:             u64(C.ASTER_TRANSPORT_RECEIVE_WINDOW, n.transport_receive_window),
		SendWindow:                u64(C.ASTER_TRANSPORT_SEND_WINDOW, n.transport_send_window),
		MaxIdleTimeoutMs:          u64(C.ASTER_TRANSPORT_MAX_IDLE_TIMEOUT_MS, n.transport_max_idle_timeout_ms),
		KeepAliveIntervalMs:       u64(C.ASTER_TRANSPORT_KEEP_ALIVE_INTERVAL_MS, n.transport_keep_alive_interval_ms),
		DatagramReceiveBufferSize: u64(C.ASTER_TRANSPORT_DATAGRAM_RECEIVE_BUFFER_SIZE, n.transport_datagram_receive_buffer_size),
		DatagramSendBufferSize:    u64(C.ASTER_TRANSPORT_DATAGRAM_SEND_BUFFER_SIZE, n.transport_datagram_send_buffer_size),
		SendFairness:              b(C.ASTER_TRANSPORT_SEND_FAIRNESS, n.transport_send_fairness),
		EnableSegmentationOffload: b(C.ASTER_TRANSPORT_ENABLE_SEGMENTATION_OFFLOAD, n.transport_enable_segmentation_offload),
	}
	if set&C.ASTER_TRANSPORT_INITIAL_MTU != 0 {
		mtu := uint32(n.transport_initial_mtu)
		c.Transport.InitialMtu = &mtu
	}
	if set&C.ASTER_TRANSPORT_MTU_DISCOVERY_UPPER_BOUND != 0 {
		ub := uint32(n.transport_mtu_discovery_upper_bound)
		c.Transport.MtuDiscoveryUpperBound = &ub
	}
	c.networkFromNative(n)
	c.peerAddrsFromNative(n)
	c.keyExchangeFromNative(n)
	c.metricsFromNative(n)
	var answerCalls C.uint32_t
	if C.aster_config_answer_calls_on_dialed_connections(n, &answerCalls) == C.ASTER_STATUS_OK {
		c.AnswerCallsOnDialedConnections = answerCalls != 0
	}
	c.responseBufferFromNative(n)
	c.hlcFromNative(n)
	c.runtimeFromNative(n)
	c.storageFromNative(n)
	c.registryFromNative(n)
	c.identityFromNative(n)
	c.connectFromNative(n)
}

// ─── binding-level sources ─────────────────────────────────────────────────

type tomlBinding struct {
	Connect struct {
		EndpointAddr string `toml:"endpoint_addr"`
	} `toml:"connect"`
	Logging struct {
		Format string `toml:"format"`
		Level  string `toml:"level"`
		Mask   *bool  `toml:"mask"`
	} `toml:"logging"`
	Health struct {
		Port    *int64 `toml:"port"`
		Host    string `toml:"host"`
		Enabled *bool  `toml:"enabled"`
	} `toml:"health"`
}

func (c *AsterConfig) applyBindingTOML(path string) error {
	var tc tomlBinding
	if _, err := toml.DecodeFile(path, &tc); err != nil {
		return fmt.Errorf("parse %s: %w", path, err)
	}
	setStr := func(dst *string, v string) {
		if v != "" {
			*dst = v
		}
	}
	setStr(&c.EndpointAddr, tc.Connect.EndpointAddr)
	if tc.Logging.Format != "" {
		c.LogFormat = strings.ToLower(tc.Logging.Format)
	}
	if tc.Logging.Level != "" {
		c.LogLevel = strings.ToLower(tc.Logging.Level)
	}
	if tc.Logging.Mask != nil {
		c.LogMask = *tc.Logging.Mask
	}
	if tc.Health.Port != nil {
		if *tc.Health.Port < 0 || *tc.Health.Port > 65535 {
			return fmt.Errorf("%s: health.port out of range: %d: %w", path, *tc.Health.Port, ErrInvalidArgument)
		}
		c.HealthPort = uint16(*tc.Health.Port)
	}
	setStr(&c.HealthHost, tc.Health.Host)
	if tc.Health.Enabled != nil {
		v := *tc.Health.Enabled
		c.HealthEnabled = &v
	}
	return nil
}

func (c *AsterConfig) applyBindingEnv() error {
	env := func(k string) string { return strings.TrimSpace(os.Getenv(k)) }
	envBool := func(k string, dst *bool) {
		switch strings.ToLower(env(k)) {
		case "true", "1", "yes", "on":
			*dst = true
		case "false", "0", "no", "off":
			*dst = false
		}
	}
	setStr := func(dst *string, k string) {
		if v := env(k); v != "" {
			*dst = v
		}
	}
	setStr(&c.EndpointAddr, "ASTER_ENDPOINT_ADDR")
	if v := env("ASTER_LOG_FORMAT"); v != "" {
		c.LogFormat = strings.ToLower(v)
	}
	if v := env("ASTER_LOG_LEVEL"); v != "" {
		c.LogLevel = strings.ToLower(v)
	}
	envBool("ASTER_LOG_MASK", &c.LogMask)
	if v := env("ASTER_HEALTH_PORT"); v != "" {
		p, err := strconv.ParseUint(v, 10, 16)
		if err != nil {
			return fmt.Errorf("ASTER_HEALTH_PORT: expected a port number, got %q: %w", v, ErrInvalidArgument)
		}
		c.HealthPort = uint16(p)
	}
	setStr(&c.HealthHost, "ASTER_HEALTH_HOST")
	switch strings.ToLower(env("ASTER_HEALTH_ENABLED")) {
	case "true", "1", "yes", "on":
		t := true
		c.HealthEnabled = &t
	case "false", "0", "no", "off":
		f := false
		c.HealthEnabled = &f
	}
	return nil
}
