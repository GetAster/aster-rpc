"""Typed selector terms for ``[connect]`` peer selection (Rust
``aster::select::Selector``). A selector is the text a call's ``select``
option or a target's ``selector`` takes; terms are comma-separated and
ANDed."""

from __future__ import annotations

import re

_LITERAL = re.compile(r"[A-Za-z0-9._-]+")

__all__ = ["Selector"]


class Selector:
    """Builders for selector terms."""

    @staticmethod
    def holder(prefix: str, value: str) -> str:
        """``holder=<prefix><value>``: route the call to the node holding the
        lease on resource ``prefix + value`` (Rust ``Selector::holder``). The
        target needs ``holder_via`` in ``[connect]``. ``value`` is a request
        literal: 1-63 bytes of ``A-Z a-z 0-9 . _ -``, not ``.`` or ``..``;
        anything else raises ``ValueError``."""
        if len(value) > 63 or not _LITERAL.fullmatch(value) or value in (".", ".."):
            raise ValueError(f"invalid holder value {value!r}")
        return f"holder={prefix}{value}"
