"""
Aster configuration -- the Rust ``aster::AsterConfig``, as a frozen dataclass.

Every value is loaded, validated and lowered by the Rust ``aster`` crate; this
module only adds the Python surface (keyword construction, ``replace``,
``print_config``). Resolution order, each layer overriding the previous:

1. Built-in defaults (in-memory node, fresh identity, default relays).
2. TOML config file (``aster.toml``) -- :meth:`AsterConfig.from_file`.
3. ``ASTER_*`` environment variables -- :meth:`AsterConfig.from_env`
   (also applied on top of the file by ``from_file``).
4. Code: keyword arguments / :meth:`AsterConfig.replace`.

Fields are the Rust ``AsterConfig`` field names, which are also the TOML keys
(see ``docs/aster-rust-getstarted.md`` section 2.2 for the full builder / env /
TOML table). Python-specific spellings: ``gc_interval_ms`` (an int; ``None`` or
``0`` disables GC), and ``relay_mode`` (``"default"`` / ``"staging"`` /
``"disabled"`` / ``"custom"``) plus ``relay_urls`` (setting ``relay_urls``
selects ``"custom"``; a bare URL as ``relay_mode`` does too).

TOML example (``aster.toml``)::

    [trust]
    root_pubkey_file = "~/.aster/root.pub"
    enrollment_credential = "server.cred"   # `aster enroll node --out`

    [enrollment]                            # see EnrollmentConfig
    audience = "mission-control"
    fleet_namespace = "<64 hex>"            # `aster enroll namespace create`
    state_path = "/var/lib/aster/enrollment.json"

    [storage]
    path = "/var/lib/aster"          # omit for in-memory
    gc_interval_ms = 600000

    [network]
    secret_key_file = "/var/lib/aster/node.key"   # 64-hex key file, created if missing
    relay_mode = "default"
    bind_addr = "0.0.0.0:9000"
    portmapper_config = "disabled"

    [logging]
    format = "json"

    [identity]
    file = "~/.aster/.aster-identity"   # credential file (peers, enrollment)
    accept_on_behalf_of = true          # gateway identity (see below)

    [[identity.trusted_issuers]]        # see TrustedIssuer
    iss = "https://accounts.example.com"
    audiences = ["notes"]

    [remote_config]                     # aster.ops.NodeConfig
    lock = ["identity"]

Gateway identity (``_internal/docs/aster-rpc/web_gateway/261016_gateway-identity.md``): with
``identity_accept_on_behalf_of`` an :class:`aster.AsterServer` accepts calls
an edge holding ``aster.gateway`` makes on behalf of a user, verifying the
``aster-on-behalf-of`` token (edge-minted, or from a
``identity_trusted_issuers`` provider) before Gate 3. ``identity_publisher``
(``[identity.publisher]``) runs the issuer-key publisher on the node that
fetches provider keys; ``remote_config_enabled`` / ``remote_config_lock``
govern ``aster.ops.NodeConfig``. ``setting_sources`` records where each
overridable ``[identity]`` setting came from (filled by the loaders; a value
changed with :meth:`AsterConfig.replace` drops its entry, so NodeConfig
reports it as set in code).

Enrollment: a configuration that sets an ``[enrollment]`` audience, fleet
namespace or issuer delegation, or a credential (``enrollment_credential_file``
/ ``enrollment_credential_chain``), switches Enrollment on for
:class:`aster.AsterServer` and :class:`aster.AsterClient`; ``[enrollment]
enabled`` forces it on or off. Once on, every value is validated before the
node starts and any problem raises ``ValueError`` naming the setting: nothing
falls back to an open node. Without it a node is open (Gate 0 admits every
peer).

Identity: the node key lives in a **secret key file** (``secret_key_file``):
32 bytes as 64 hex characters, shared with the Rust SDK and every binding. It
is loaded when present and created (mode 0600) from ``secret_key`` or a fresh
key when not; a malformed file, or one disagreeing with ``secret_key``, is a
``ValueError``. The ``.aster-identity`` TOML (``identity_file``) is a
*credential* file (peers, root key, enrollment), not a key file.
"""

from __future__ import annotations

import dataclasses
import json as _json
import logging
import os
import sys
from dataclasses import dataclass, field as dc_field
from pathlib import Path
from typing import Any, Mapping, Optional

from ._aster import NativeAsterConfig, PublicKey, SecretKey

_config_logger = logging.getLogger(__name__)

# Sensitive fields whose values are masked in print_config output.
_MASKED_FIELDS = frozenset(
    {"secret_key", "enrollment_credential_file", "enrollment_credential_chain"}
)

# Env var spellings that are not simply ``ASTER_<FIELD>``.
_ENV_OVERRIDES = {
    "enrollment_credential_file": "ASTER_ENROLLMENT_CREDENTIAL",
    "enrollment": "ASTER_ENROLLMENT_*",
    "issuer_naming": "ASTER_ENROLLMENT_ISSUER_NAMING*",
    "connect": "ASTER_CONNECT_*",
    "foreign": "ASTER_FOREIGN_*",
    "storage_path": "ASTER_STORAGE_PATH",
    "log_format": "ASTER_LOG_FORMAT",
    "log_level": "ASTER_LOG_LEVEL",
    "log_mask": "ASTER_LOG_MASK",
    "identity_file": "ASTER_IDENTITY_FILE",
}


def _env_var(name: str) -> str | None:
    if name in ("alpns", "setting_sources"):
        return None
    return _ENV_OVERRIDES.get(name, f"ASTER_{name.upper()}")


# The ``setting_sources`` key of each overridable ``[identity]`` field.
_IDENTITY_SETTING_KEYS = {
    "identity_accept_on_behalf_of": "identity.accept_on_behalf_of",
    "identity_trusted_issuers": "identity.trusted_issuers",
    "identity_edge_token_max_lifetime_secs": "identity.edge_token_max_lifetime_secs",
    "identity_clock_leeway_secs": "identity.clock_leeway_secs",
    "identity_max_key_set_age_secs": "identity.max_key_set_age_secs",
}


def _toml_section(name: str) -> str:
    if name in (
        "root_pubkey",
        "root_pubkey_file",
        "next_root_commitment",
        "root_seq",
        "root_rotations",
        "enrollment_credential_file",
        "enrollment_credential_chain",
    ):
        return "[trust]"
    if name == "enrollment":
        return "[enrollment]"
    if name == "issuer_naming":
        return "[enrollment.issuer.naming]"
    if name in ("endpoint_addr", "connect"):
        return "[connect]"
    if name == "foreign":
        return "[foreign]"
    if name in (
        "storage_path",
        "gc_interval_ms",
        "blob_zstd_level",
        "docs_cache_bytes",
        "blobs_cache_bytes",
    ):
        return "[storage]"
    if name.startswith("log_"):
        return "[logging]"
    if name == "identity_publisher":
        return "[identity.publisher]"
    if name == "identity_trusted_issuers":
        return "[[identity.trusted_issuers]]"
    if name.startswith("identity_"):
        return "[identity]"
    if name.startswith("remote_config_"):
        return "[remote_config]"
    if name.startswith("health_"):
        return "[health]"
    if name.startswith("metrics_"):
        return "[metrics]"
    if name in ("answer_calls_on_dialed_connections", "response_buffer_bytes"):
        return "[rpc]"
    if name.startswith("hlc_"):
        return "[hlc]"
    if name.startswith("endpoint_lease_"):
        return "[registry]"
    return "[network]"


def _to_bytes32(value: Any, what: str) -> bytes | None:
    if value is None:
        return None
    if isinstance(value, (SecretKey, PublicKey)):
        return value.to_bytes()
    if isinstance(value, str):
        if what == "secret_key":
            return SecretKey.from_hex(value).to_bytes()
        return PublicKey.from_hex(value).to_bytes()
    if isinstance(value, (bytes, bytearray, memoryview)):
        return bytes(value)
    raise TypeError(
        f"{what}: expected bytes, hex str, or {what} object, got {type(value).__name__}"
    )


def _path_or_none(value: Any) -> str | None:
    if value is None:
        return None
    return os.fspath(value)


@dataclass(frozen=True)
class EnrollmentLimits:
    """``[enrollment.limits]``: overrides of the Enrollment defaults (``None``
    keeps the default). Env ``ASTER_ENROLLMENT_<FIELD>`` upper-cased."""

    handshake_timeout_ms: int | None = None
    step_timeout_ms: int | None = None
    policy_timeout_ms: int | None = None
    reconciliation_interval_ms: int | None = None
    max_admitted_peers: int | None = None
    sync_timeout_ms: int | None = None
    """Bound on enrolling with and synchronizing from a replica (default 15000)."""
    local_copy_start_budget_ms: int | None = None
    """Opt-in: a restart holding a verified local fleet copy attaches to the
    replicas within this one budget, then starts from the copy unsynchronized.
    ``None`` or 0 is off; must not exceed ``sync_timeout_ms``. Trial value 2000."""


@dataclass(frozen=True)
class RoleMappingConfig:
    """``[enrollment.roles]``: how a peer's verified claims become the roles
    ``requires=`` checks.

    Roles = the comma-separated value of the string claim attribute
    ``attribute`` (default ``aster.role``; ``""`` disables it), plus every
    verified scope when ``scopes_as_roles``, plus the roles ``scopes`` and
    ``tags`` map each verified scope or tag to. With ``include_attributes``
    the other claim attributes reach handlers too (never ``aster.role``,
    which only the mapping assigns). Evaluated per call, so revocation and
    renewal apply to the next call.
    """

    attribute: str = "aster.role"
    """Claim attribute listing roles (``ASTER_ENROLLMENT_ROLE_ATTRIBUTE``)."""
    scopes_as_roles: bool = False
    """Each verified scope is also a role (``ASTER_ENROLLMENT_SCOPES_AS_ROLES``)."""
    scopes: Mapping[str, tuple[str, ...]] = dc_field(default_factory=dict)
    """Scope -> roles (``[enrollment.roles.scopes]``)."""
    tags: Mapping[str, tuple[str, ...]] = dc_field(default_factory=dict)
    """Tag -> roles (``[enrollment.roles.tags]``)."""
    include_attributes: bool = True
    """Pass the other claim attributes through (``ASTER_ENROLLMENT_INCLUDE_ATTRIBUTES``)."""


@dataclass(frozen=True)
class InviteProfile:
    """``[enrollment.invites.<name>]`` (Rust ``aster::InviteProfileConfig``):
    the claims and limits of the invites a server's issuer creates from the
    profile with :meth:`AsterServer.invite`. The claims are complete sets."""

    scopes: tuple[str, ...] = ()
    tags: tuple[str, ...] = ()
    attributes: Mapping[str, bool | int | float | str] = dc_field(default_factory=dict)
    """Claim attributes; ``aster.role`` carries roles (comma-separated)."""
    registration: str | None = None
    """``"ephemeral"`` (default) or ``"persistent"``."""
    ttl_secs: int | None = None
    uses: int | None = None
    route_name: bool = False
    """Name each redeemer (needs ``[enrollment.issuer.naming]``)."""

    def __post_init__(self) -> None:
        for name in ("scopes", "tags"):
            value = getattr(self, name)
            object.__setattr__(
                self, name, (value,) if isinstance(value, str) else tuple(value or ())
            )
        object.__setattr__(self, "attributes", dict(self.attributes or {}))


@dataclass(frozen=True)
class EnrollmentConfig:
    """The ``[enrollment]`` section (Rust ``aster::EnrollmentConfig``).

    The trusted root and this node's credential live in ``[trust]``
    (:attr:`AsterConfig.root_pubkey` / ``root_pubkey_file``,
    ``enrollment_credential_file`` / ``enrollment_credential_chain``, and the
    rotation pin). Field names, TOML keys and ``ASTER_ENROLLMENT_*``
    variables match Rust exactly.
    """

    enabled: bool | None = None
    """Force on/off; ``None`` enables when an audience, fleet namespace,
    issuer delegation or credential is set (``ASTER_ENROLLMENT_ENABLED``)."""
    audience: str | None = None
    """Fleet audience. Required (``ASTER_ENROLLMENT_AUDIENCE``)."""
    fleet_namespace: str | None = None
    """Fleet policy namespace, 64 hex. Required (``ASTER_ENROLLMENT_FLEET_NAMESPACE``)."""
    state_path: str | None = None
    """Durable denials/watermarks; default ``<storage_path>/enrollment.json``.
    A server needs one of the two (``ASTER_ENROLLMENT_STATE_PATH``)."""
    replicas: tuple[str, ...] = ()
    """``aster1...`` tickets or node ids of policy replicas (``ASTER_ENROLLMENT_REPLICAS``)."""
    policy_ticket_file: str | None = None
    """File holding the fleet read ticket used when a replica offers none
    (``ASTER_ENROLLMENT_POLICY_TICKET_FILE``)."""
    policy: Any = None
    """Admission policy tree (``PolicyConfig``): ``"tolerate_stale_policy"``
    (default), ``{"all_of": [{"scope": "ops"}, "tolerate_stale_policy"]}``, ...
    (``ASTER_ENROLLMENT_POLICY`` as JSON)."""
    require_synchronized_clock: bool = False
    """Refuse to start on an unsynchronized clock (Linux)."""
    activation_leeway_secs: int | None = None
    """``iat``/``nbf`` leeway, 0-300 (default 60)."""
    limits: EnrollmentLimits = dc_field(default_factory=EnrollmentLimits)
    roles: RoleMappingConfig = dc_field(default_factory=RoleMappingConfig)
    issuer_delegation_file: str | None = None
    """Server only: run a delegated issuer serving renewals
    (``[enrollment.issuer] delegation_file``)."""
    issuer_lifetime_secs: int | None = None
    """Lifetime of issued credentials (``[enrollment.issuer] lifetime``; default 24 h)."""
    renew_from: str | None = None
    """Issuer to renew this node's credential from (ticket or node id)."""
    renew: bool | None = None
    """``False`` disables renewal; ``None`` renews when an issuer is known."""
    synchronize: bool | None = None
    """Client: synchronize the fleet namespace the server offers (default on)."""
    invites: Mapping[str, InviteProfile] = dc_field(default_factory=dict)
    """Server only: named invite profiles (``[enrollment.invites.<name>]``,
    needs the issuer delegation); ``AsterServer.invite(name)`` creates one."""
    invite: str | None = dc_field(default=None, repr=False)
    """An ``aster1...`` invite ticket (a bearer secret). With no credential
    held, a client or a server redeems it with the ticket's node before
    enrolling and keeps the credential beside its key (``secret_key_file``;
    a server needs one, may not also hold a credential, and may not be an
    issuer). ``ASTER_ENROLLMENT_INVITE``."""

    def __post_init__(self) -> None:
        invites = {
            name: InviteProfile(**p) if isinstance(p, Mapping) else p
            for name, p in dict(self.invites or {}).items()
        }
        object.__setattr__(self, "invites", invites)
        limits = self.limits
        if isinstance(limits, Mapping):
            limits = EnrollmentLimits(**limits)
        roles = self.roles
        if isinstance(roles, Mapping):
            roles = RoleMappingConfig(**roles)
        object.__setattr__(self, "limits", limits)
        object.__setattr__(self, "roles", roles)
        if isinstance(self.replicas, str):
            object.__setattr__(self, "replicas", (self.replicas,))
        else:
            object.__setattr__(self, "replicas", tuple(self.replicas or ()))
        if self.state_path is not None:
            object.__setattr__(self, "state_path", os.fspath(self.state_path))
        if self.policy_ticket_file is not None:
            object.__setattr__(
                self, "policy_ticket_file", os.fspath(self.policy_ticket_file)
            )
        if self.issuer_delegation_file is not None:
            object.__setattr__(
                self, "issuer_delegation_file", os.fspath(self.issuer_delegation_file)
            )

    def _to_native(self) -> dict[str, Any]:
        out = {f.name: getattr(self, f.name) for f in dataclasses.fields(self)}
        out["replicas"] = list(self.replicas)
        out["policy"] = None if self.policy is None else _json.dumps(self.policy)
        out["limits"] = dataclasses.asdict(self.limits)
        out["invites"] = {
            name: {
                "scopes": list(p.scopes),
                "tags": list(p.tags),
                "attributes": dict(p.attributes),
                "registration": p.registration,
                "ttl_secs": p.ttl_secs,
                "uses": p.uses,
                "route_name": p.route_name,
            }
            for name, p in self.invites.items()
        }
        out["roles"] = {
            "attribute": self.roles.attribute,
            "scopes_as_roles": self.roles.scopes_as_roles,
            "scopes": {k: _role_list(v) for k, v in dict(self.roles.scopes).items()},
            "tags": {k: _role_list(v) for k, v in dict(self.roles.tags).items()},
            "include_attributes": self.roles.include_attributes,
        }
        return out

    @classmethod
    def _from_native(cls, d: Mapping[str, Any]) -> "EnrollmentConfig":
        d = dict(d)
        d["replicas"] = tuple(d.get("replicas") or ())
        policy = d.get("policy")
        d["policy"] = None if policy is None else _json.loads(policy)
        d["limits"] = EnrollmentLimits(**d["limits"])
        d["invites"] = {
            name: InviteProfile(
                **{**p, "scopes": tuple(p["scopes"]), "tags": tuple(p["tags"])}
            )
            for name, p in (d.get("invites") or {}).items()
        }
        roles = dict(d["roles"])
        roles["scopes"] = {k: tuple(v) for k, v in roles["scopes"].items()}
        roles["tags"] = {k: tuple(v) for k, v in roles["tags"].items()}
        d["roles"] = RoleMappingConfig(**roles)
        return cls(**d)


@dataclass(frozen=True)
class IssuerNamingConfig:
    """``[enrollment.issuer.naming]``: the issuer's route-name allocator
    (Rust ``aster::IssuerNamingConfig``, held in
    :attr:`AsterConfig.issuer_naming`). Server only; needs the issuer
    delegation, which must grant the attribute key ``aster.route.name``.
    Env ``ASTER_ENROLLMENT_ISSUER_NAMING`` (``true`` enables the defaults)
    and ``ASTER_ENROLLMENT_ISSUER_NAMING_*``.
    """

    scope: str | None = None
    """The naming scope, a DNS label (default ``default``)
    (``ASTER_ENROLLMENT_ISSUER_NAMING_SCOPE``)."""
    rename_grace_secs: int | None = None
    """Seconds a renamed node's old name stays reserved (default 7 days;
    TOML ``rename_grace``)."""
    remove_cooldown_secs: int | None = None
    """Seconds a removed node's name stays reserved (default 30 days; TOML
    ``remove_cooldown``)."""
    reserved: tuple[str, ...] = ()
    """Names no node may hold, beyond the built-in list
    (``ASTER_ENROLLMENT_ISSUER_NAMING_RESERVED``, comma-separated)."""

    def __post_init__(self) -> None:
        if isinstance(self.reserved, str):
            object.__setattr__(self, "reserved", (self.reserved,))
        else:
            object.__setattr__(self, "reserved", tuple(self.reserved or ()))

    def _to_native(self) -> dict[str, Any]:
        return {
            "scope": self.scope,
            "rename_grace_secs": self.rename_grace_secs,
            "remove_cooldown_secs": self.remove_cooldown_secs,
            "reserved": list(self.reserved),
        }


@dataclass(frozen=True)
class TrustedIssuer:
    """An identity provider whose tokens a server accepts in
    ``aster-on-behalf-of`` (``[[identity.trusted_issuers]]``; Rust
    ``aster::TrustedIssuer``). Its keys come from the fleet namespace,
    published by a node holding ``aster.identity-publisher``; this says whom
    to trust and how to map roles. Needs Enrollment."""

    iss: str
    """The exact ``iss`` claim."""
    audiences: tuple[str, ...]
    """Accepted ``aud`` values. Required."""
    roles_claim: str | None = None
    """The claim roles are read from (an array, or space-separated text)."""
    role_map: Mapping[str, str] = dc_field(default_factory=dict)
    """Claim value -> Aster role; unmapped values grant nothing."""
    max_token_lifetime_secs: int = 3600
    """Longest ``exp - iat`` accepted."""
    caller_binding: str = "off"
    """Whether a peer may present this issuer's tokens bound to its own key
    (``cnf.jkt``) without ``aster.gateway``: ``"off"`` (default; every token
    needs a gateway), ``"accept"`` (bound tokens from their key, unbound ones
    need a gateway) or ``"require"`` (only tokens bound to the calling
    peer)."""

    def __post_init__(self) -> None:
        aud = self.audiences
        object.__setattr__(
            self, "audiences", (aud,) if isinstance(aud, str) else tuple(aud)
        )
        object.__setattr__(self, "role_map", dict(self.role_map or {}))

    def _to_native(self) -> dict[str, Any]:
        out: dict[str, Any] = {
            "iss": self.iss,
            "audiences": list(self.audiences),
            "max_token_lifetime_secs": self.max_token_lifetime_secs,
        }
        if self.roles_claim is not None:
            out["roles_claim"] = self.roles_claim
        if self.role_map:
            out["role_map"] = dict(self.role_map)
        if self.caller_binding != "off":
            out["caller_binding"] = self.caller_binding
        return out


@dataclass(frozen=True)
class IdentityPublisherConfig:
    """``[identity.publisher]`` (Rust ``aster::IdentityPublisherConfig``): on
    the node that publishes issuer keys, normally the gateway. It fetches each
    issuer's JWK set over validated HTTPS and writes it into the fleet
    namespace. Needs Enrollment, a credential granting
    ``aster.identity-publisher`` and the root's sealed write grant."""

    issuers: tuple[str, ...]
    """The issuers (``iss``) to publish keys for."""
    jwks_url: Mapping[str, str] = dc_field(default_factory=dict)
    """Issuer -> the HTTPS URL of its JWK set."""
    refresh_secs: int = 3600
    """Scheduled refresh interval (60..=86400)."""
    min_refresh_secs: int = 60
    """Shortest gap between two unknown-kid refreshes of one issuer."""
    ca_certs: tuple[str, ...] = ()
    """Extra PEM trust anchors for the providers' TLS."""
    ca_only: bool = False
    """Trust only ``ca_certs``."""
    lease_grantor: str | None = None
    """The ``aster.lease.Grantor`` that elects one publisher among replicas
    (an ``aster1`` ticket or a 64-hex node id). Unset: always publish."""
    lease_fallback_secs: int = 21600
    """Publish without the lease once the grantor has been unreachable this
    long; ``0``: never."""
    lease_retry_max_secs: int = 60
    """Longest wait between two attempts to acquire the lease."""
    requestable_issuers: tuple[str, ...] = ()
    """Issuer URL prefixes an ``aster.jwks-requester`` may ask this publisher
    to track. Empty: the ``aster.identity.KeyPublisher`` service is off."""
    jwks_hosts: tuple[str, ...] = ()
    """Hosts other than the issuer's own that a requested issuer's
    ``jwks_uri`` may be on."""
    max_requested_issuers: int = 64
    """Most requested issuers tracked at once."""

    def __post_init__(self) -> None:
        iss = self.issuers
        object.__setattr__(
            self, "issuers", (iss,) if isinstance(iss, str) else tuple(iss)
        )
        object.__setattr__(self, "jwks_url", dict(self.jwks_url or {}))
        object.__setattr__(
            self, "ca_certs", tuple(os.fspath(p) for p in self.ca_certs or ())
        )
        object.__setattr__(
            self, "requestable_issuers", tuple(self.requestable_issuers or ())
        )
        object.__setattr__(self, "jwks_hosts", tuple(self.jwks_hosts or ()))

    def _to_native(self) -> dict[str, Any]:
        return {
            "issuers": list(self.issuers),
            "jwks_url": dict(self.jwks_url),
            "refresh_secs": self.refresh_secs,
            "min_refresh_secs": self.min_refresh_secs,
            "ca_certs": list(self.ca_certs),
            "ca_only": self.ca_only,
            **(
                {"lease_grantor": self.lease_grantor}
                if self.lease_grantor is not None
                else {}
            ),
            "lease_fallback_secs": self.lease_fallback_secs,
            "lease_retry_max_secs": self.lease_retry_max_secs,
            "requestable_issuers": list(self.requestable_issuers),
            "jwks_hosts": list(self.jwks_hosts),
            "max_requested_issuers": self.max_requested_issuers,
        }


def _trusted_issuer(value: Any) -> TrustedIssuer:
    if isinstance(value, TrustedIssuer):
        return value
    if isinstance(value, Mapping):
        return TrustedIssuer(**value)
    raise TypeError(
        f"identity_trusted_issuers: expected TrustedIssuer or dict, got {type(value).__name__}"
    )


def _role_list(value: Any) -> list[str]:
    if isinstance(value, str):
        return [r.strip() for r in value.split(",") if r.strip()]
    return [str(r).strip() for r in value if str(r).strip()]


@dataclass(frozen=True)
class AsterConfig:
    """Node, trust, storage and logging configuration (frozen).

    Three ways to get one::

        config = AsterConfig.from_env()              # ASTER_* env
        config = AsterConfig.from_file("aster.toml") # file, then env overrides
        config = AsterConfig(storage_path="/var/lib/app", relay_mode="disabled")

    Derive a modified copy with :meth:`replace`. Pass it to
    :meth:`aster.Node.start`, :class:`aster.AsterServer` or
    :class:`aster.AsterClient`. Construction validates every value through
    the Rust ``aster::AsterConfig`` (``ValueError`` / ``TypeError`` on bad
    input).
    """

    # -- Trust ---------------------------------------------------------------
    root_pubkey: bytes | None = None
    """32-byte Ed25519 root public key (accepts ``PublicKey`` / hex too)."""
    root_pubkey_file: str | None = None
    """File holding the root public key (hex, or JSON ``{"public_key": ...}``)."""
    next_root_commitment: str | None = None
    """Root rotation pin, 64 hex (``ASTER_NEXT_ROOT_COMMITMENT``). Without it
    every rotation statement is refused."""
    root_seq: int = 0
    """Rotations applied to reach the root (``ASTER_ROOT_SEQ``)."""
    root_rotations: tuple[str, ...] = ()
    """Applied rotation statements, oldest first (``ASTER_ROOT_ROTATIONS``,
    comma-separated); requires ``next_root_commitment``."""
    enrollment_credential_file: str | None = None
    """This node's enrollment credential chain file (``aster enroll node
    --out``); TOML ``[trust] enrollment_credential``, env
    ``ASTER_ENROLLMENT_CREDENTIAL``. Setting it enables enrollment."""
    enrollment_credential_chain: str | None = dc_field(default=None, repr=False)
    """The credential chain inline; wins over the file
    (``ASTER_ENROLLMENT_CREDENTIAL_CHAIN``)."""

    # -- Connect -------------------------------------------------------------
    endpoint_addr: str | None = None
    """Producer address a consumer dials (``aster1...`` ticket / NodeAddr / id).
    With ``[connect]`` peer selection it is one more static candidate."""
    connect: Mapping[str, Any] = dc_field(default_factory=dict, hash=False)
    """Peer selection (TOML ``[connect]``, env ``ASTER_CONNECT_*``): a plain
    dict in the TOML / JSON shape, parsed and validated by Rust
    (``aster::ConnectConfig::from_json``). Keys: ``selector``, ``sources``
    (``"static"`` / ``"registry"``), ``endpoint_addrs``, ``registry``,
    ``trust_published``, ``failover`` (``"any"`` / ``"same-node"`` /
    ``"none"``), ``warm_connections``, ``rank`` (``{"prefer": [...]}``),
    ``deadline_ms`` (the whole budget of a unary call: dialing, every attempt
    and every backoff; ``0`` = none), ``retry`` (``{"attempt_timeout_ms",
    "max_attempts", "backoff_ms", "max_backoff_ms"}``), ``breaker``
    (``{"after_failures", "for_ms"}``; ``after_failures = 0`` = off) and named
    ``targets``. Retry, breaker and deadline apply to a one-server client's
    connection too (no attempt timeout and no breaker unless set). Unset keys are
    left out when read back, so ``AsterConfig(connect=c.connect) == c``.
    An :class:`AsterClient` with ``connect`` set needs no fixed server
    address: every call picks a node for its service."""

    # -- Foreign admission (C ABI 9.5) ----------------------------------------
    foreign: Mapping[str, Any] = dc_field(default_factory=dict, hash=False)
    """Admission of peers enrolled under other roots (TOML ``[foreign]``, env
    ``ASTER_FOREIGN_*``): a plain dict in the TOML shape, parsed by Rust
    (``aster::ForeignConfig``). A server with ``roots`` (each ``{"root",
    "audience", "roles", "scopes", "tags", "attributes", "lifetime_secs"}``,
    roles all ``external.*``) admits a partner node whose chain is anchored at a
    pinned root, on RPC only, and serves ``aster.ops.Manifests``; bounds are
    ``grantable_roles``, ``max_peers``, ``max_lifetime_secs`` and
    ``handler_timeout_ms``. A client connecting to a ``servers`` entry
    (``{"node_id", "present_credential", "token_file"}``) asks that server for
    admission instead of enrolling with it. Needs enrollment."""

    # -- Storage -------------------------------------------------------------
    storage_path: str | None = None
    """Persistent node directory; ``None`` = in-memory."""
    gc_interval_ms: int | None = None
    """Blob GC interval in ms; ``None`` / ``0`` = no GC."""
    blob_zstd_level: int | None = 3
    """zstd level for blob transport (``ASTER_BLOB_ZSTD_LEVEL``, TOML
    ``[storage] blob_zstd_level``). ``0``, ``None`` or ``"off"`` turns it off:
    the node serves and fetches blobs on the plain ALPN only. Levels above 19
    are clamped; the resolved value is ``None`` when off."""
    docs_cache_bytes: int | None = None
    """Bound, in bytes, on the page cache of the persistent document store
    (``ASTER_DOCS_CACHE_BYTES``, TOML ``[storage] docs_cache_bytes``). ``None``
    keeps redb's default of 1 GiB. The cache grows up to the bound as pages are
    read, so it bounds that store's share of resident memory; a smaller cache
    costs reads from disk instead. Ignored by in-memory nodes. ``0`` is refused
    (by the env / TOML loaders, and when a persistent node starts)."""
    blobs_cache_bytes: int | None = None
    """Bound, in bytes, on the page cache of the persistent blob store's
    metadata database (``ASTER_BLOBS_CACHE_BYTES``, TOML
    ``[storage] blobs_cache_bytes``); as ``docs_cache_bytes``."""

    # -- Registry endpoint leases ([registry]) --------------------------------
    endpoint_lease_refresh_ms: int | None = None
    """How often a server renews its registry endpoint leases, in milliseconds
    (``ASTER_ENDPOINT_LEASE_REFRESH_MS``, TOML ``[registry]
    endpoint_lease_refresh_ms``). ``None`` keeps the default, 60 000 (60 s). The
    server refuses to start when this is ``0``, when ``endpoint_lease_ttl_ms``
    is not greater than it, or when the ttl exceeds one hour."""
    endpoint_lease_ttl_ms: int | None = None
    """How long each renewal keeps the endpoint leases fresh, in milliseconds
    (``ASTER_ENDPOINT_LEASE_TTL_MS``, TOML ``[registry]
    endpoint_lease_ttl_ms``). ``None`` keeps the default, 180 000 (180 s). Must
    exceed ``endpoint_lease_refresh_ms`` and be at most 3 600 000 (one hour), or
    the server refuses to start."""

    # -- Identity ------------------------------------------------------------
    secret_key: bytes | None = dc_field(default=None, repr=False)
    """32-byte node key (accepts ``SecretKey`` / 64-hex too). Fixes the node id."""
    secret_key_file: str | None = None
    """64-hex secret key file, loaded or created at start."""

    # -- Network -------------------------------------------------------------
    relay_mode: str = "default"
    relay_urls: tuple[str, ...] = ()
    bind_addr: str | None = None
    """IPv4 (or any-family) UDP bind address, e.g. ``"0.0.0.0:7842"``
    (``ASTER_BIND_ADDR``)."""
    bind_addr_v6: str | None = None
    """IPv6 UDP bind address, e.g. ``"[::]:7842"`` (``ASTER_BIND_ADDR_V6``,
    TOML ``[network] bind_addr_v6``): pins the IPv6 socket as ``bind_addr``
    pins the IPv4 one, so a default-deny NetworkPolicy can allow one UDP port
    per family. ``bind_addr`` must then be IPv4 (or unset); a host without
    IPv6 fails to start with it set."""
    advertise_addrs: tuple[str, ...] = ()
    """Extra direct ``IP:port`` addresses the node is reachable on but cannot
    discover itself (a Kubernetes NodePort, a load balancer), published with
    the discovered ones (``ASTER_ADVERTISE_ADDRS``, comma-separated; TOML
    ``[network] advertise_addrs``). Hints only: peers still verify the node
    key in the TLS handshake. Requires direct IP transports."""
    relay_ca_certs: tuple[str, ...] = ()
    """PEM files trusted for relay TLS (and custom discovery's pkarr relays)
    beside the WebPKI roots: for a self-hosted relay with a private-CA
    certificate (``ASTER_RELAY_CA_CERTS``, comma-separated; TOML ``[network]
    relay_ca_certs``). Transport security for the relay hop only."""
    relay_ca_only: bool = False
    """Trust only ``relay_ca_certs`` for relay TLS, not the WebPKI roots
    (``ASTER_RELAY_CA_ONLY``)."""
    infrastructure_key_exchange: str = "prefer"
    """Key exchange for connections to relays, discovery and DNS
    (``ASTER_INFRASTRUCTURE_KEY_EXCHANGE``, TOML ``[network]
    infrastructure_key_exchange``). ``"prefer"`` (default) offers the
    post-quantum hybrid ``X25519MLKEM768`` first and falls back to ``X25519``;
    ``"require"`` offers only the hybrid and refuses a start that would reach
    n0's relays or discovery, which offer no hybrid. Peer-to-peer connections
    are always hybrid-only."""
    http_key_exchange: str = "prefer"
    """Key exchange for the node's HTTP and WebTransport listeners
    (``ASTER_HTTP_KEY_EXCHANGE``, TOML ``[network] http_key_exchange``).
    ``"prefer"`` (default) serves a client that offers ``X25519MLKEM768`` the
    hybrid and any other client ``X25519``; ``"require"`` refuses a client
    that does not offer the hybrid."""
    discovery: str = "default"
    """Address lookup for finding peers by bare node ID (``ASTER_DISCOVERY``,
    TOML ``[network] discovery``): ``"default"`` (n0 pkarr + DNS at
    ``iroh.link``, the only mode that contacts n0), ``"none"`` (dial by full
    address only), ``"local"`` (mDNS only; turns ``local_discovery`` on) or
    ``"custom"`` (only ``discovery_dns_origin`` / ``discovery_pkarr_relays``).
    Setting either server selects ``"custom"``. Relays are separate: an
    air-gapped node also sets ``relay_mode``."""
    discovery_dns_origin: str | None = None
    """DNS origin for custom discovery, e.g. ``"dns.example.internal"``
    (``ASTER_DISCOVERY_DNS_ORIGIN``)."""
    discovery_pkarr_relays: tuple[str, ...] = ()
    """Pkarr relay URLs for custom discovery, e.g.
    ``"https://dns.example.internal/pkarr"`` (``ASTER_DISCOVERY_PKARR_RELAYS``,
    comma-separated)."""
    reuse_last_port: bool = True
    """On a persistent node, re-bind the UDP ports it last bound when they are
    still free (``ASTER_REUSE_LAST_PORT``, TOML ``[network] reuse_last_port``).
    Applies only when ``bind_addr`` leaves the port to the OS; the ports are
    recorded in ``bind-ports.json`` in ``storage_path``."""
    local_discovery: bool = False
    """mDNS local discovery (``ASTER_LOCAL_DISCOVERY``)."""
    enable_monitoring: bool = False
    enable_hooks: bool = False
    hook_timeout_ms: int = 5000
    hook_failure_mode: str = "fail_closed"
    """Admission hook fallback when the hook loop stalls past
    ``hook_timeout_ms`` or is gone (``ASTER_HOOK_FAILURE_MODE``): ``"fail_closed"``
    (default, reject) or the explicit opt-in ``"fail_open"`` (accept)."""
    clear_ip_transports: bool = False
    clear_relay_transports: bool = False
    portmapper_config: str | None = None
    proxy_url: str | None = None
    proxy_from_env: bool = False
    transport_max_concurrent_bidi_streams: int | None = None
    transport_max_concurrent_uni_streams: int | None = None
    transport_stream_receive_window: int | None = None
    transport_receive_window: int | None = None
    transport_send_window: int | None = None
    transport_max_idle_timeout_ms: int | None = None
    transport_keep_alive_interval_ms: int | None = None
    transport_initial_mtu: int | None = None
    transport_mtu_discovery_upper_bound: int | None = None
    transport_datagram_receive_buffer_size: int | None = None
    transport_datagram_send_buffer_size: int | None = None
    # No-op since noq 1.5: accepted and carried, ignored by the transport.
    transport_send_fairness: bool | None = None
    transport_enable_segmentation_offload: bool | None = None

    # -- Logging -------------------------------------------------------------
    log_format: str = "text"
    log_level: str = "info"
    log_mask: bool = True

    # -- Ops endpoints (/healthz, /readyz, /metrics; Rust ``aster::ops``) ------
    health_port: int = 0
    """TCP port of the ops listener. ``0`` means disabled unless ``health_enabled``."""
    health_host: str = "127.0.0.1"
    """Bind host (localhost only by default; pod probes need ``0.0.0.0``)."""
    health_enabled: bool | None = None
    """Force the listener on or off; ``None`` enables it when ``health_port != 0``."""

    # -- Metrics ([metrics]) ---------------------------------------------------
    metrics_peer_labels: bool = False
    """Label ``aster.peer.bytes`` per peer (``aster.peer``) instead of by
    locality level (``ASTER_METRICS_PEER_LABELS``, TOML ``[metrics]
    peer_labels``). For small fleets and debugging: the first
    ``metrics_peer_label_cap`` peers keep their own series for the life of
    the process, later peers count under ``_OTHER``. Applied by the ops
    listener."""
    metrics_peer_label_cap: int = 64
    """How many peers get their own series with ``metrics_peer_labels``
    (``ASTER_METRICS_PEER_LABEL_CAP``, TOML ``[metrics] peer_label_cap``)."""

    answer_calls_on_dialed_connections: bool = False
    """Answer calls on new dialed RPC connections; admission still applies.
    ``ASTER_ANSWER_CALLS_ON_DIALED_CONNECTIONS``, TOML ``[rpc]``."""

    response_buffer_bytes: int | None = None
    """The most encoded response bytes one served call may hold queued or in
    flight in the transport writer (``ASTER_RESPONSE_BUFFER_BYTES``, TOML
    ``[rpc] response_buffer_bytes``). ``None`` keeps the 128 MiB default,
    which is also the maximum: the setting only tightens, and a value outside
    ``1..=134217728`` raises ``ValueError``. It covers one call's reserved,
    queued and writer-held encoded bytes; a solitary legal item can exceed a
    smaller budget. ``AsterServer(response_buffer_bytes=...)`` overrides it,
    and a method's ``@rpc(response_buffer_bytes=...)`` may tighten it further
    (the lower applies)."""

    # -- Hybrid logical clock ([hlc]) -----------------------------------------
    hlc_enabled: bool = False
    """Stamp docs entries from the node's hybrid logical clock and carry it in
    RPC call metadata (``ASTER_HLC_ENABLED``, TOML ``[hlc] enabled``). Clock
    health and step detection run whatever this is."""
    hlc_max_offset_ms: int = 500
    """Tolerated clock offset between nodes, in milliseconds; a remote timestamp
    more than twice this ahead is refused. Peers must agree on it
    (``ASTER_HLC_MAX_OFFSET_MS``, TOML ``[hlc] max_offset_ms``)."""

    # -- Credentials ---------------------------------------------------------
    identity_file: str | None = None
    """``.aster-identity`` credential file (default: ``./.aster-identity``)."""

    # -- Extra inbound ALPNs (code only) --------------------------------------
    alpns: tuple[bytes, ...] = ()

    # -- Enrollment ([enrollment]) ----------------------------------------------
    enrollment: EnrollmentConfig = dc_field(default_factory=EnrollmentConfig)
    """The ``[enrollment]`` section; also accepts a dict of its fields."""
    issuer_naming: IssuerNamingConfig | None = None
    """``[enrollment.issuer.naming]`` (route names on the issuer); a dict is
    accepted, ``{}`` enables the defaults. ``None``: off."""

    # -- Gateway identity ([identity], [identity.publisher]) --------------------
    identity_accept_on_behalf_of: bool = False
    """Accept calls an edge holding ``aster.gateway`` makes on behalf of a
    user (``ASTER_IDENTITY_ACCEPT_ON_BEHALF_OF``, ``[identity]
    accept_on_behalf_of``). Off: the ``aster-on-behalf-of`` entry is refused."""
    identity_trusted_issuers: tuple[TrustedIssuer, ...] = ()
    """External identity providers (``[[identity.trusted_issuers]]``,
    ``ASTER_IDENTITY_TRUSTED_ISSUERS`` as a JSON array); dicts accepted."""
    identity_edge_token_max_lifetime_secs: int = 300
    """Longest edge-minted token, 1..=300."""
    identity_clock_leeway_secs: int = 60
    """Leeway on ``iat`` / ``nbf``, 0..=300."""
    identity_max_key_set_age_secs: int = 172_800
    """Oldest issuer key set verified with, 60..=2592000."""
    identity_publisher: IdentityPublisherConfig | None = None
    """``[identity.publisher]`` (``ASTER_IDENTITY_PUBLISHER`` as JSON); a
    dict is accepted."""

    # -- aster.ops.NodeConfig ([remote_config]) ---------------------------------
    remote_config_enabled: bool = True
    """Serve ``aster.ops.NodeConfig`` behind ``aster.config-admin``
    (``ASTER_REMOTE_CONFIG_ENABLED``)."""
    remote_config_lock: tuple[str, ...] = ()
    """Sections remote overrides may not change, e.g. ``("identity",)``
    (``ASTER_REMOTE_CONFIG_LOCK``)."""
    setting_sources: Mapping[str, str] = dc_field(
        default_factory=dict, repr=False, compare=False
    )
    """Where each overridable setting came from (``identity.<field>`` ->
    ``file`` / ``env`` / ...), filled by the loaders and reported by
    NodeConfig ``get``; :meth:`replace` drops a changed field's entry."""

    peer_addrs: tuple[str, ...] = ()
    """Address tickets (``aster1...``, Open credential) of peers this node may
    dial, loaded into its address book while the endpoint is built, before
    enrollment, docs sync or a voter dials (``ASTER_PEER_ADDRS``,
    comma-separated; TOML ``[network] peer_addrs``). Routing hints only: they
    never admit a peer or change Raft membership, add to discovery and later
    refreshes, and an invalid entry fails the start without echoing it.
    Last in the constructor so existing positional arguments keep their slots."""

    # -- Internal -------------------------------------------------------------
    _sources: Mapping[str, str] = dc_field(
        default_factory=dict, init=False, repr=False, compare=False
    )
    _native_cfg: Any = dc_field(default=None, init=False, repr=False, compare=False)

    def __post_init__(self) -> None:
        raw = {f: getattr(self, f) for f in _field_names()}
        raw["root_pubkey"] = _to_bytes32(raw["root_pubkey"], "root_pubkey")
        raw["secret_key"] = _to_bytes32(raw["secret_key"], "secret_key")
        for name in (
            "root_pubkey_file",
            "enrollment_credential_file",
            "storage_path",
            "secret_key_file",
            "identity_file",
        ):
            raw[name] = _path_or_none(raw[name])
        for name in (
            "advertise_addrs",
            "peer_addrs",
            "relay_ca_certs",
            "discovery_pkarr_relays",
        ):
            value = raw[name]
            if value is None or isinstance(value, str):
                continue
            raw[name] = [os.fspath(v) for v in value]
        if isinstance(raw["relay_urls"], str):
            raw["relay_urls"] = [raw["relay_urls"]]
        raw["relay_urls"] = list(raw["relay_urls"] or ())
        if raw["relay_urls"] and (raw["relay_mode"] or "default") == "default":
            raw["relay_mode"] = None
        raw["alpns"] = [
            a.encode() if isinstance(a, str) else bytes(a) for a in (raw["alpns"] or ())
        ]
        if isinstance(raw["root_rotations"], str):
            raw["root_rotations"] = [raw["root_rotations"]]
        raw["root_rotations"] = list(raw["root_rotations"] or ())
        enrollment = raw["enrollment"]
        if enrollment is None:
            enrollment = EnrollmentConfig()
        elif isinstance(enrollment, Mapping):
            enrollment = EnrollmentConfig(**enrollment)
        elif not isinstance(enrollment, EnrollmentConfig):
            raise TypeError(
                f"enrollment: expected EnrollmentConfig or dict, got {type(enrollment).__name__}"
            )
        raw["enrollment"] = enrollment._to_native()
        naming = raw["issuer_naming"]
        if isinstance(naming, Mapping):
            naming = IssuerNamingConfig(**naming)
        if isinstance(naming, IssuerNamingConfig):
            raw["issuer_naming"] = naming._to_native()
        elif naming is not None:
            raise TypeError(
                "issuer_naming: expected IssuerNamingConfig or dict, "
                f"got {type(naming).__name__}"
            )
        issuers = raw["identity_trusted_issuers"] or ()
        if isinstance(issuers, (TrustedIssuer, Mapping)):
            issuers = (issuers,)
        raw["identity_trusted_issuers"] = [
            _trusted_issuer(i)._to_native() for i in issuers
        ]
        publisher = raw["identity_publisher"]
        if isinstance(publisher, Mapping):
            publisher = IdentityPublisherConfig(**publisher)
        if isinstance(publisher, IdentityPublisherConfig):
            raw["identity_publisher"] = publisher._to_native()
        elif publisher is not None:
            raise TypeError(
                "identity_publisher: expected IdentityPublisherConfig or dict, "
                f"got {type(publisher).__name__}"
            )
        connect = raw["connect"]
        if connect is None:
            connect = {}
        elif not isinstance(connect, Mapping):
            raise TypeError(f"connect: expected a dict, got {type(connect).__name__}")
        raw["connect"] = dict(connect)
        foreign = raw["foreign"]
        if foreign is None:
            foreign = {}
        elif not isinstance(foreign, Mapping):
            raise TypeError(f"foreign: expected a dict, got {type(foreign).__name__}")
        raw["foreign"] = dict(foreign)
        raw["remote_config_lock"] = (
            [raw["remote_config_lock"]]
            if isinstance(raw["remote_config_lock"], str)
            else list(raw["remote_config_lock"] or ())
        )
        raw["setting_sources"] = dict(raw["setting_sources"] or {})
        native = NativeAsterConfig(**raw)
        self._adopt(native)

    def _adopt(self, native: NativeAsterConfig) -> None:
        """Set every field to the canonical value of the Rust config."""
        for name, value in native.to_dict().items():
            if name in (
                "relay_urls",
                "alpns",
                "root_rotations",
                "advertise_addrs",
                "peer_addrs",
                "relay_ca_certs",
                "discovery_pkarr_relays",
            ):
                value = tuple(value)
            elif name == "enrollment":
                value = EnrollmentConfig._from_native(value)
            elif name == "issuer_naming" and value is not None:
                value = IssuerNamingConfig(**value)
            elif name == "identity_trusted_issuers":
                value = tuple(TrustedIssuer(**i) for i in value)
            elif name == "identity_publisher" and value is not None:
                value = IdentityPublisherConfig(**value)
            elif name == "remote_config_lock":
                value = tuple(value)
            object.__setattr__(self, name, value)
        object.__setattr__(self, "_native_cfg", native)

    def _native(self) -> NativeAsterConfig:
        """The Rust ``aster::AsterConfig`` this dataclass mirrors."""
        return self._native_cfg

    @classmethod
    def _from_native(
        cls, native: NativeAsterConfig, sources: Mapping[str, str] | None = None
    ) -> "AsterConfig":
        obj = cls.__new__(cls)
        object.__setattr__(obj, "_sources", dict(sources or {}))
        obj._adopt(native)
        return obj

    # -- Loaders --------------------------------------------------------------

    @classmethod
    def from_env(cls) -> "AsterConfig":
        """Defaults overlaid with ``ASTER_*`` environment variables."""
        native = NativeAsterConfig.from_env()
        base = NativeAsterConfig().to_dict()
        sources = {
            name: _env_var(name) or "env"
            for name, value in native.to_dict().items()
            if value != base[name] and name != "setting_sources"
        }
        return cls._from_native(native, sources)

    @classmethod
    def from_file(cls, path: str | os.PathLike) -> "AsterConfig":
        """``aster.toml`` overlaid with ``ASTER_*`` environment variables.

        Raises ``FileNotFoundError`` for a missing file and ``ValueError`` for
        malformed TOML or invalid values.
        """
        path = os.fspath(path)
        native = NativeAsterConfig.from_file(path)
        base = NativeAsterConfig().to_dict()
        file_only = NativeAsterConfig.file_only(path).to_dict()
        sources: dict[str, str] = {}
        for name, value in native.to_dict().items():
            if name == "setting_sources":
                continue
            if value != file_only[name]:
                sources[name] = _env_var(name) or "env"
            elif value != base[name]:
                sources[name] = f"{path} {_toml_section(name)}"
        return cls._from_native(native, sources)

    def replace(self, **changes: Any) -> "AsterConfig":
        """A copy with ``changes`` applied (validated); provenance is kept.
        A changed overridable ``[identity]`` field loses its
        ``setting_sources`` entry: it is now set in code."""
        dropped = [
            key
            for name, key in _IDENTITY_SETTING_KEYS.items()
            if name in changes and key in self.setting_sources
        ]
        if dropped and "setting_sources" not in changes:
            changes = dict(changes)
            changes["setting_sources"] = {
                k: v for k, v in self.setting_sources.items() if k not in dropped
            }
        new = dataclasses.replace(self, **changes)
        sources = dict(self._sources)
        for name in changes:
            sources[name] = "code"
        object.__setattr__(new, "_sources", sources)
        return new

    def to_dict(self) -> dict[str, Any]:
        """All fields as plain values."""
        return {name: getattr(self, name) for name in _field_names()}

    # -- Resolution helpers (all Rust) -------------------------------------------

    @property
    def is_connect_configured(self) -> bool:
        """Whether ``connect`` configures peer selection (Rust
        ``ConnectConfig::is_configured``): a registry, several endpoint
        addresses, a selector or targets."""
        return self._native().is_connect_configured()

    @property
    def is_enrollment_enabled(self) -> bool:
        """Whether this configuration switches Enrollment on (Rust
        ``AsterConfig::is_enrollment_enabled``): ``enrollment.enabled`` when
        set, else whether an audience, fleet namespace, issuer delegation or
        credential is configured. The root key alone does not."""
        return self._native().is_enrollment_enabled()

    @property
    def is_persistent(self) -> bool:
        """Whether ``storage_path`` selects a persistent node."""
        return self.storage_path is not None

    def resolve_root_pubkey(self) -> bytes | None:
        """The root public key from ``root_pubkey`` and/or ``root_pubkey_file``.

        A missing file is ignored. A malformed file, or a file that disagrees
        with the inline key, raises ``ValueError``.
        """
        key = self._native().resolve_root_pubkey()
        return key.to_bytes() if key is not None else None

    def resolve_secret_key(self) -> Optional[SecretKey]:
        """The effective node key: ``secret_key_file`` (loaded, or created
        from ``secret_key`` / a fresh key) or ``secret_key``. ``None`` when
        neither is set (the node then gets a fresh identity). Writes the key
        file when it is missing -- the same step ``Node.start`` performs.
        """
        return self._native().resolve_secret_key_file()

    def resolve_identity_path(self) -> str | None:
        """``identity_file`` if it exists, else ``./.aster-identity`` if it
        exists, else ``None``."""
        return self._native().resolve_identity_path()

    def load_identity(
        self, peer_name: str | None = None, role: str | None = None
    ) -> tuple[bytes | None, dict | None]:
        """Load ``[node] secret_key`` and a ``[[peers]]`` entry from the
        ``.aster-identity`` credential file.

        Peer selection: ``peer_name`` wins; else the first peer with ``role``;
        else the first peer. Returns ``(None, None)`` when no identity file is
        configured or found in the working directory.
        """
        path = self.resolve_identity_path()
        if path is None:
            return None, None
        return self.load_identity_from_path(path, peer_name=peer_name, role=role)

    def load_identity_from_path(
        self,
        path: str | os.PathLike,
        peer_name: str | None = None,
        role: str | None = None,
    ) -> tuple[bytes | None, dict | None]:
        """Like :meth:`load_identity`, from an explicit path."""
        return _load_identity_file(os.fspath(path), peer_name, role)

    # -- print_config ------------------------------------------------------------

    def print_config(self, *, json: bool = False) -> str:
        """Render the resolved configuration with provenance and masking.

        Sensitive fields (``secret_key``, ``enrollment_credential_file``,
        ``enrollment_credential_chain``) are masked. Returns the rendered text
        (also printed to stdout).
        """

        def _or(value: Any, default: str) -> Any:
            return value if value is not None else default

        sections = {
            "trust": [
                ("root_pubkey", self._fmt_bytes(self.root_pubkey, mask=False)),
                ("root_pubkey_file", self.root_pubkey_file or "<not set>"),
                ("next_root_commitment", self.next_root_commitment or "<not set>"),
                ("root_seq", self.root_seq),
                (
                    "enrollment_credential_file",
                    self._fmt_masked(self.enrollment_credential_file),
                ),
                (
                    "enrollment_credential_chain",
                    self._fmt_masked(self.enrollment_credential_chain),
                ),
            ],
            "enrollment": [
                ("enabled", self.is_enrollment_enabled),
                ("audience", self.enrollment.audience or "<not set>"),
                ("fleet_namespace", self.enrollment.fleet_namespace or "<not set>"),
                ("state_path", self.enrollment.state_path or "<default>"),
                ("replicas", ", ".join(self.enrollment.replicas) or "<none>"),
                (
                    "issuer_delegation_file",
                    self.enrollment.issuer_delegation_file or "<not set>",
                ),
                ("renew_from", self.enrollment.renew_from or "<not set>"),
            ],
            "identity": [
                ("identity_accept_on_behalf_of", self.identity_accept_on_behalf_of),
                (
                    "identity_trusted_issuers",
                    ", ".join(i.iss for i in self.identity_trusted_issuers) or "<none>",
                ),
                (
                    "identity_publisher",
                    ", ".join(self.identity_publisher.issuers)
                    if self.identity_publisher is not None
                    else "<off>",
                ),
                ("remote_config_enabled", self.remote_config_enabled),
                ("remote_config_lock", ", ".join(self.remote_config_lock) or "<none>"),
            ],
            "connect": [
                ("endpoint_addr", self.endpoint_addr or "<not set>"),
                (
                    "connect",
                    _json.dumps(dict(self.connect), sort_keys=True)
                    if self.connect
                    else "<not set>",
                ),
            ],
            "network": [
                ("secret_key", self._fmt_bytes(self.secret_key, mask=True)),
                ("secret_key_file", self.secret_key_file or "<not set>"),
                ("relay_mode", self.relay_mode),
                ("relay_urls", ", ".join(self.relay_urls) or "<none>"),
                ("bind_addr", self.bind_addr or "<any>"),
                ("bind_addr_v6", self.bind_addr_v6 or "<any>"),
                ("advertise_addrs", ", ".join(self.advertise_addrs) or "<none>"),
                ("peer_addrs", f"{len(self.peer_addrs)} configured"),
                ("relay_ca_certs", ", ".join(self.relay_ca_certs) or "<none>"),
                ("relay_ca_only", self.relay_ca_only),
                (
                    "infrastructure_key_exchange",
                    self.infrastructure_key_exchange,
                ),
                ("http_key_exchange", self.http_key_exchange),
                ("discovery", self.discovery),
                ("discovery_dns_origin", self.discovery_dns_origin or "<not set>"),
                (
                    "discovery_pkarr_relays",
                    ", ".join(self.discovery_pkarr_relays) or "<none>",
                ),
                ("reuse_last_port", self.reuse_last_port),
                ("local_discovery", self.local_discovery),
                ("enable_monitoring", self.enable_monitoring),
                ("enable_hooks", self.enable_hooks),
                (
                    "transport_receive_window",
                    _or(self.transport_receive_window, "<default>"),
                ),
                ("transport_send_window", _or(self.transport_send_window, "<default>")),
                ("transport_initial_mtu", _or(self.transport_initial_mtu, "<default>")),
                (
                    "transport_mtu_discovery_upper_bound",
                    _or(self.transport_mtu_discovery_upper_bound, "<default>"),
                ),
                (
                    "transport_enable_segmentation_offload",
                    _or(self.transport_enable_segmentation_offload, "<default>"),
                ),
            ],
            "metrics": [
                ("metrics_peer_labels", self.metrics_peer_labels),
                ("metrics_peer_label_cap", self.metrics_peer_label_cap),
            ],
            "rpc": [
                (
                    "answer_calls_on_dialed_connections",
                    self.answer_calls_on_dialed_connections,
                ),
                (
                    "response_buffer_bytes",
                    _or(self.response_buffer_bytes, "<default 128 MiB>"),
                ),
            ],
            "hlc": [
                ("hlc_enabled", self.hlc_enabled),
                ("hlc_max_offset_ms", self.hlc_max_offset_ms),
            ],
            "storage": [
                ("path", self.storage_path or "<in-memory>"),
                ("gc_interval_ms", self.gc_interval_ms or "<off>"),
                ("blob_zstd_level", _or(self.blob_zstd_level, "<off>")),
                ("docs_cache_bytes", _or(self.docs_cache_bytes, "<default>")),
                ("blobs_cache_bytes", _or(self.blobs_cache_bytes, "<default>")),
            ],
            "registry": [
                (
                    "endpoint_lease_refresh_ms",
                    _or(self.endpoint_lease_refresh_ms, "<default>"),
                ),
                (
                    "endpoint_lease_ttl_ms",
                    _or(self.endpoint_lease_ttl_ms, "<default>"),
                ),
            ],
        }
        source_key = {"path": "storage_path"}
        enrollment_keys = {
            "enabled",
            "audience",
            "fleet_namespace",
            "state_path",
            "replicas",
            "policy_ticket_file",
            "issuer_delegation_file",
            "renew_from",
        }

        def _source(name: str) -> str:
            if name in enrollment_keys:
                return self._sources.get("enrollment", "default")
            return self._sources.get(source_key.get(name, name), "default")

        if json:
            out: dict = {}
            for section, fields in sections.items():
                out[section] = {
                    name: {"value": value, "source": _source(name)}
                    for name, value in fields
                }
            text = _json.dumps(out, indent=2, default=str)
        else:
            lines = []
            for section, fields in sections.items():
                lines.append(f"  [{section}]")
                for name, value in fields:
                    lines.append(f"    {name:<28s}: {value!s:<36s} ({_source(name)})")
            text = "\n".join(lines)

        print(text)
        return text

    @staticmethod
    def _fmt_bytes(val: bytes | None, *, mask: bool) -> str:
        if val is None:
            return "<not set>"
        h = val.hex()
        if mask:
            return f"****...{h[-8:]}" if len(h) > 8 else "****"
        return h

    @staticmethod
    def _fmt_masked(val: str | None) -> str:
        if val is None:
            return "<not set>"
        return f"****...{val[-12:]}" if len(val) > 12 else "****"


def _field_names() -> tuple[str, ...]:
    return tuple(NativeAsterConfig.field_names())


def _load_identity_file(
    path: str, peer_name: str | None, role: str | None
) -> tuple[bytes | None, dict | None]:
    """``[node] secret_key`` (parsed by Rust: 64 hex or base64) plus the raw
    selected ``[[peers]]`` table (credential material, read as-is)."""
    if sys.version_info >= (3, 11):
        import tomllib as _tl
    else:  # pragma: no cover
        import tomli as _tl  # type: ignore[no-redef]

    key = NativeAsterConfig.identity_secret_key(path)
    with open(path, "rb") as f:
        data = _tl.load(f)

    peers = data.get("peers", [])
    peer = None
    if peer_name is not None:
        peer = next((p for p in peers if p.get("name") == peer_name), None)
    elif role is not None:
        peer = next((p for p in peers if p.get("role") == role), None)
    elif peers:
        peer = peers[0]
    return (key.to_bytes() if key is not None else None), peer


__all__ = [
    "AsterConfig",
    "EnrollmentConfig",
    "EnrollmentLimits",
    "InviteProfile",
    "RoleMappingConfig",
]
