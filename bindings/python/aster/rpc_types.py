"""
aster.types -- Shared types used across the Aster RPC framework.

Spec reference: §5.1 (serialization modes)
"""

from __future__ import annotations

from enum import Enum, IntEnum


class SerializationMode(IntEnum):
    """Serialization protocol negotiated between client and server.

    Only XLANG interoperates across bindings; NATIVE and ROW are reserved
    (Aster-SPEC §5.1). The former JSON mode (3) is retired.
    """

    XLANG = 0
    NATIVE = 1
    ROW = 2


class RpcScope(str, Enum):
    """Service dispatch scope.

    SHARED:  one service instance shared by all callers, fresh QUIC stream
             per RPC call. The default and most common choice.
    SESSION: one service instance per client connection, all calls for that
             instance multiplexed onto a single bidirectional QUIC stream.
             Use this when the service needs per-peer state. The decorator
             still accepts the legacy alias ``"stream"`` on input.
    """

    SHARED = "shared"
    SESSION = "session"
