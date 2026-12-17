"""aster.client -- Aster RPC client stub generation.

Spec reference: §8.2 (Client API), §8.3 (Local client)

This module provides client stub generation for Aster RPC services:
- ``create_client``: remote client over an Iroh connection or arbitrary transport
- ``create_local_client``: in-process client using ``LocalTransport``
"""

from __future__ import annotations

import asyncio

import copy
import inspect
import math
from dataclasses import dataclass
from typing import TYPE_CHECKING, Any, AsyncIterator, Mapping

from aster.codec import ForyCodec, ForyConfig
from aster.interceptors.base import (
    CallContext,
    apply_error_interceptors,
    apply_request_interceptors,
    apply_response_interceptors,
    build_call_context,
    normalize_error,
)
from aster.status import RpcError
from aster.rpc_types import RpcScope, SerializationMode
from aster.transport.base import Transport, BidiChannel
from aster.service import ServiceInfo, MethodInfo, ServiceRegistry

if TYPE_CHECKING:
    import aster


# ── Client Errors ──────────────────────────────────────────────────────────────


class ClientError(Exception):
    """Base class for client errors."""

    pass


class ClientTimeoutError(ClientError):
    """Raised when a call exceeds its deadline."""

    pass


# ── Per-call options ─────────────────────────────────────────────────────────

# Rust `aster::rpc::identity::ON_BEHALF_OF_METADATA`.
_ON_BEHALF_OF = "aster-on-behalf-of"


@dataclass(frozen=True)
class CallOptions:
    """Per-call options (Rust ``aster::rpc::CallOptions``), for every pattern.

    Pass one per call (``await svc.get_status(req, options=opts)``) or bind
    defaults to a client (``svc.with_options(opts)``, also on
    :class:`aster.ProxyClient`). Explicit ``timeout=`` / ``metadata=``
    arguments of a call win over its options, which win over the client's.

    Attributes:
        timeout: Relative deadline in seconds (sub-second values are kept);
            ``None`` = no deadline. It travels in the stream header, and the
            server enforces it with its method and handler timeouts.
        metadata: Key/value headers sent with the call (merged over the
            client's; the call's value wins for a shared key).
        serialization_mode: Overrides the negotiated serialization mode.
        on_behalf_of: A user's token (a provider's, forwarded unchanged, or
            one from :meth:`aster.AsterClient.mint_user_token`): the call is
            made on that user's behalf, in the ``aster-on-behalf-of``
            metadata entry (replacing an earlier one; Rust
            ``CallOptions::on_behalf_of``). The server must accept it
            (``identity_accept_on_behalf_of``) and this node must hold
            ``aster.gateway``.
        select: A selector string (``"region=eu-west, role=orders"``) that
            narrows the choice of node for this call; ANDed with the
            target's selector. Needs ``[connect]`` peer selection; ignored on
            a single connection (Rust ``CallOptions::select``).
        report: A :class:`aster.CallReport` the call fills with the node
            that served it and each attempt (Rust ``CallOptions::report``).
            A connection client fills it too; a call without a retry has one
            attempt.
    """

    timeout: float | None = None
    metadata: Mapping[str, str] | None = None
    serialization_mode: SerializationMode | None = None
    on_behalf_of: str | None = None
    select: str | None = None
    report: Any = None

    def __post_init__(self) -> None:
        t = self.timeout
        if t is not None and (
            isinstance(t, bool) or not math.isfinite(float(t)) or t < 0
        ):
            raise ValueError(
                f"timeout must be a finite number of seconds >= 0, got {t!r}"
            )
        if self.on_behalf_of is not None:
            # The token travels as one metadata entry, replacing any other
            # spelling of it.
            md = {
                k: v
                for k, v in (self.metadata or {}).items()
                if k.lower() != _ON_BEHALF_OF
            }
            md[_ON_BEHALF_OF] = self.on_behalf_of
            object.__setattr__(self, "metadata", md)

    def merged(self, over: "CallOptions | None") -> "CallOptions":
        """These options with ``over``'s set values on top (metadata merged)."""
        if over is None:
            return self
        metadata: Mapping[str, str] | None = self.metadata
        if over.metadata:
            base = self.metadata or {}
            if over.on_behalf_of is not None:
                base = {k: v for k, v in base.items() if k.lower() != _ON_BEHALF_OF}
            metadata = {**base, **over.metadata}
        select = self.select
        if over.select:
            select = f"{select}, {over.select}" if select else over.select
        return CallOptions(
            timeout=over.timeout if over.timeout is not None else self.timeout,
            metadata=metadata,
            serialization_mode=(
                over.serialization_mode
                if over.serialization_mode is not None
                else self.serialization_mode
            ),
            select=select,
            report=over.report if over.report is not None else self.report,
        )


_NO_OPTIONS = CallOptions()


# ── Client Stub Base ─────────────────────────────────────────────────────────


class ServiceClient:
    """Base class for generated service clients.

    Subclasses are typically generated dynamically by create_client() or
    create_local_client(), but can also be subclassed directly for testing.
    """

    def __init__(
        self,
        transport: Transport,
        service_info: ServiceInfo,
        codec: ForyCodec,
        interceptors: list[Any] | None = None,
    ) -> None:
        self._transport = transport
        self._service_info = service_info
        self._codec = codec
        self._interceptors = list(interceptors) if interceptors else []
        self._request_cleanup_tasks: set[asyncio.Future[Any]] = set()

    def with_options(self, options: CallOptions) -> "ServiceClient":
        """A view of this client whose calls use ``options`` (merged over this
        client's) by default. Shares the transport, codec and interceptors;
        closing either closes the connection for both."""
        view = copy.copy(self)
        view._options = self._options.merged(options)
        return view

    @property
    def options(self) -> CallOptions:
        """The default :class:`CallOptions` of this client's calls."""
        return self._options

    def _resolve(
        self,
        metadata: dict[str, str] | None,
        timeout: float | None,
        serialization_override: SerializationMode | None,
        options: CallOptions | None,
    ) -> tuple[dict[str, str] | None, float, SerializationMode | None]:
        """Effective (metadata, deadline seconds, serialization override):
        explicit arguments > ``options`` > the client's options."""
        o = self._options.merged(options)
        if (
            metadata is not None
            or timeout is not None
            or serialization_override is not None
        ):
            o = o.merged(
                CallOptions(
                    timeout=timeout,
                    metadata=metadata,
                    serialization_mode=serialization_override,
                )
            )
        md = dict(o.metadata) if o.metadata else None
        return md, self._get_deadline(o.timeout), o.serialization_mode

    def _routing(
        self, method_info: MethodInfo, options: CallOptions | None
    ) -> dict[str, Any]:
        """Peer-selection arguments for the transport: the effective
        ``select`` / ``report`` and the method's idempotent mark. Only the
        ones that are set, so a transport without peer selection is called
        exactly as before."""
        out: dict[str, Any] = {}
        if not getattr(self._transport, "supports_peer_selection", False):
            return out  # in-process and test transports: no node choice
        o = self._options.merged(options)
        if o.select:
            out["select"] = o.select
        if o.report is not None:
            out["report"] = o.report
        if (
            getattr(method_info, "idempotent", False)
            and method_info.pattern == RpcPattern.UNARY
        ):  # streams only move on a refusal; the native stream opens take no mark
            out["idempotent"] = True
        return out

    async def close(self) -> None:
        """Close the underlying transport if it exposes resources."""
        await self._transport.close()

    @property
    def service_name(self) -> str:
        """The service name."""
        return self._service_info.name

    @property
    def service_version(self) -> int:
        """The service version."""
        return self._service_info.version

    # Default call options (`with_options` sets a per-view copy).
    _options: CallOptions = _NO_OPTIONS

    # Default set of modes the client can handle.  Covers all standard modes.
    _CLIENT_SUPPORTED_MODES: set[SerializationMode] = {
        SerializationMode.XLANG,
        SerializationMode.NATIVE,
    }

    def _get_deadline(self, timeout: float | None) -> float:
        """A timeout (seconds) as the transport's relative deadline (seconds,
        sub-second kept; ``0`` = none)."""
        if timeout is None:
            return 0
        return max(0.0, float(timeout))

    def _resolve_serialization_mode(
        self,
        method_info: MethodInfo,
        override: SerializationMode | None,
    ) -> int:
        """Resolve the serialization mode for a call per spec S6.2.1.

        Priority:
        1. Explicit per-call override
        2. Method-level annotation
        3. Negotiated from the producer's preference list
        """
        if override is not None:
            return override.value
        if method_info.serialization is not None:
            return method_info.serialization.value
        negotiated = _negotiate_serialization_mode(
            self._service_info.serialization_modes,
            self._CLIENT_SUPPORTED_MODES,
        )
        return negotiated.value

    def _build_context(
        self,
        method_info: MethodInfo,
        *,
        metadata: dict[str, str] | None,
        deadline_secs: float,
    ) -> CallContext:
        is_streaming = method_info.pattern != RpcPattern.UNARY
        return build_call_context(
            service=self._service_info.name,
            method=method_info.name,
            metadata=metadata,
            deadline_secs=deadline_secs,
            is_streaming=is_streaming,
            pattern=method_info.pattern,
            idempotent=method_info.idempotent,
        )

    async def _run_call_with_interceptors(
        self,
        ctx: CallContext,
        request: Any,
        invoke: Any,
    ) -> Any:
        """Run the hook chain once around one logical call.

        Retries, backoff, the circuit breaker and the deadline budget are the
        Rust channel's (``[connect]``); the hooks do not run per attempt.
        """
        try:
            current_request = await apply_request_interceptors(
                self._interceptors, ctx, request
            )
            response = await invoke(current_request)
            return await apply_response_interceptors(self._interceptors, ctx, response)
        except Exception as exc:
            error = normalize_error(exc)
            maybe_error = await apply_error_interceptors(self._interceptors, ctx, error)
            if maybe_error is None:
                return None
            raise maybe_error

    async def _call_unary(
        self,
        method_info: MethodInfo,
        request: Any,
        metadata: dict[str, str] | None = None,
        timeout: float | None = None,
        serialization_override: SerializationMode | None = None,
        options: CallOptions | None = None,
    ) -> Any:
        """Make a unary RPC call."""
        metadata, deadline, serialization_override = self._resolve(
            metadata, timeout, serialization_override, options
        )
        serialization_mode = self._resolve_serialization_mode(
            method_info, serialization_override
        )

        ctx = self._build_context(
            method_info, metadata=metadata, deadline_secs=deadline
        )
        routing = self._routing(method_info, options)

        async def invoke(current_request: Any) -> Any:
            return await self._transport.unary(
                service=self._service_info.name,
                method=method_info.name,
                request=current_request,
                metadata=ctx.metadata,
                deadline_secs=deadline,
                serialization_mode=serialization_mode,
                **routing,
            )

        return await self._run_call_with_interceptors(ctx, request, invoke)

    def _call_server_stream(
        self,
        method_info: MethodInfo,
        request: Any,
        metadata: dict[str, str] | None = None,
        timeout: float | None = None,
        serialization_override: SerializationMode | None = None,
        options: CallOptions | None = None,
    ) -> AsyncIterator[Any]:
        """Make a server-streaming RPC call."""
        metadata, deadline, serialization_override = self._resolve(
            metadata, timeout, serialization_override, options
        )
        serialization_mode = self._resolve_serialization_mode(
            method_info, serialization_override
        )

        ctx = self._build_context(
            method_info, metadata=metadata, deadline_secs=deadline
        )
        routing = self._routing(method_info, options)

        async def iterator() -> AsyncIterator[Any]:
            current_request = await apply_request_interceptors(
                self._interceptors, ctx, request
            )
            source = self._transport.server_stream(
                service=self._service_info.name,
                method=method_info.name,
                request=current_request,
                metadata=ctx.metadata,
                deadline_secs=deadline,
                serialization_mode=serialization_mode,
                **routing,
            )
            try:
                async for item in source:
                    yield await apply_response_interceptors(
                        self._interceptors, ctx, item
                    )
            except Exception as exc:
                error = normalize_error(exc)
                maybe_error = await apply_error_interceptors(
                    self._interceptors, ctx, error
                )
                if maybe_error is not None:
                    raise maybe_error

        return iterator()

    async def _call_client_stream(
        self,
        method_info: MethodInfo,
        requests: AsyncIterator[Any],
        metadata: dict[str, str] | None = None,
        timeout: float | None = None,
        serialization_override: SerializationMode | None = None,
        options: CallOptions | None = None,
    ) -> Any:
        """Make a client-streaming call."""
        metadata, deadline, serialization_override = self._resolve(
            metadata, timeout, serialization_override, options
        )
        serialization_mode = self._resolve_serialization_mode(
            method_info, serialization_override
        )

        ctx = self._build_context(
            method_info, metadata=metadata, deadline_secs=deadline
        )
        routing = self._routing(method_info, options)

        async def wrapped_requests(
            source=requests, owner=self, context=ctx
        ) -> AsyncIterator[Any]:
            exhausted = False
            try:
                async for item in source:
                    yield await apply_request_interceptors(
                        owner._interceptors, context, item
                    )
                exhausted = True
            finally:
                close = getattr(source, "aclose", None)
                if not exhausted and close is not None:
                    # The wrapper has finished its pending __anext__. Forward cleanup
                    # without letting arbitrary user aclose delay a response/error.
                    try:
                        cleanup = asyncio.ensure_future(close())
                    except BaseException:
                        pass
                    else:
                        owner._request_cleanup_tasks.add(cleanup)

                        def completed(done: asyncio.Future[Any]) -> None:
                            owner._request_cleanup_tasks.discard(done)
                            if not done.cancelled():
                                done.exception()

                        cleanup.add_done_callback(completed)

        async def invoke(_: Any) -> Any:
            return await self._transport.client_stream(
                service=self._service_info.name,
                method=method_info.name,
                requests=wrapped_requests(),
                metadata=ctx.metadata,
                deadline_secs=deadline,
                serialization_mode=serialization_mode,
                **routing,
            )

        # The request body is a caller-owned iterator: the hooks run once, and
        # Rust moves a client stream only on a refusal before it opens.
        return await self._run_call_with_interceptors(ctx, None, invoke)

    def _call_bidi_stream(
        self,
        method_info: MethodInfo,
        metadata: dict[str, str] | None = None,
        timeout: float | None = None,
        serialization_override: SerializationMode | None = None,
        options: CallOptions | None = None,
    ) -> BidiChannel:
        """Make a bidirectional-streaming RPC call."""
        metadata, deadline, serialization_override = self._resolve(
            metadata, timeout, serialization_override, options
        )
        serialization_mode = self._resolve_serialization_mode(
            method_info, serialization_override
        )

        ctx = self._build_context(
            method_info, metadata=metadata, deadline_secs=deadline
        )
        channel = self._transport.bidi_stream(
            service=self._service_info.name,
            method=method_info.name,
            metadata=ctx.metadata,
            deadline_secs=deadline,
            serialization_mode=serialization_mode,
            **self._routing(method_info, options),
        )
        if not self._interceptors:
            return channel
        return InterceptedBidiChannel(channel, self._interceptors, ctx)


class InterceptedBidiChannel(BidiChannel):
    def __init__(
        self, inner: BidiChannel, interceptors: list[Any], ctx: CallContext
    ) -> None:
        self._inner = inner
        self._interceptors = interceptors
        self._ctx = ctx

    async def send(self, msg: Any) -> None:
        msg = await apply_request_interceptors(self._interceptors, self._ctx, msg)
        await self._inner.send(msg)

    async def recv(self) -> Any:
        try:
            item = await self._inner.recv()
            return await apply_response_interceptors(
                self._interceptors, self._ctx, item
            )
        except Exception as exc:
            error = normalize_error(exc)
            maybe_error = await apply_error_interceptors(
                self._interceptors, self._ctx, error
            )
            if maybe_error is not None:
                raise maybe_error
            raise

    async def close(self) -> None:
        await self._inner.close()

    async def wait_for_trailer(self) -> tuple[int, str]:
        return await self._inner.wait_for_trailer()

    async def __aenter__(self) -> "InterceptedBidiChannel":
        if hasattr(self._inner, "__aenter__"):
            await self._inner.__aenter__()
        return self

    async def __aexit__(self, exc_type, exc_val, exc_tb) -> None:
        if hasattr(self._inner, "__aexit__"):
            await self._inner.__aexit__(exc_type, exc_val, exc_tb)
        else:
            await self.close()


def _collect_service_types(service_class: type, service_info: ServiceInfo) -> set[type]:
    """Collect concrete message types referenced by a service definition."""
    request_response_types: set[type] = set()

    for method_info in service_info.methods.values():
        if isinstance(method_info.request_type, type):
            request_response_types.add(method_info.request_type)
        if isinstance(method_info.response_type, type):
            request_response_types.add(method_info.response_type)

    # If forward refs are present, fall back to scanning the defining module for
    # tagged classes so implicit codec creation still succeeds in common cases.
    if len(request_response_types) < len(service_info.methods) * 2:
        module = getattr(service_class, "__module__", None)
        if module:
            import sys

            mod = sys.modules.get(module)
            if mod:
                for _, obj in inspect.getmembers(mod, inspect.isclass):
                    if hasattr(obj, "__wire_type__"):
                        request_response_types.add(obj)

    return request_response_types


# ── Dynamic Client Generation ─────────────────────────────────────────────────


def create_client(
    service_class: type,
    connection: "aster.IrohConnection | None" = None,
    transport: Transport | None = None,
    codec: ForyCodec | None = None,
    fory_config: ForyConfig | None = None,
    interceptors: list[Any] | None = None,
    registry: ServiceRegistry | None = None,
) -> ServiceClient:
    """Create a typed client stub for a remote service.

    Args:
        service_class: A class decorated with @service.
        connection: The Iroh connection to use for RPC calls.
        transport: Optional pre-built transport implementation.
        codec: The ForyCodec for serialization. Defaults to XLANG mode.
        fory_config: Optional configuration for implicitly created codecs.
        interceptors: List of interceptor instances to apply to all calls.
        registry: Optional ServiceRegistry for looking up service info.

    Returns:
        A ServiceClient instance with typed method stubs.

    Example::

        client = create_client(EchoService, connection)
        response = await client.echo(EchoRequest(message="hello"))
    """
    from aster.decorators import _SERVICE_INFO_ATTR
    from aster.transport.iroh import IrohTransport

    # Get service info
    service_info: ServiceInfo | None = getattr(service_class, _SERVICE_INFO_ATTR, None)
    if service_info is None:
        raise ClientError(
            f"Class {service_class.__name__} is not decorated with @service"
        )

    # Create codec if needed.
    if codec is None:
        request_response_types = _collect_service_types(service_class, service_info)
        codec = ForyCodec(
            mode=SerializationMode.XLANG,
            types=list(request_response_types) if request_response_types else None,
            fory_config=fory_config,
        )

    # Session-scoped services need their sessionId threaded into every
    # StreamHeader (spec Sec. 6 / 7.5). The easiest way to get that is
    # `AsterClient.open_session()` which hands back a ClientSession
    # bound to a monotonic id. But a caller that has ALREADY built a
    # session-bound IrohTransport (via ClientSession.client, or
    # manually) knows what it's doing -- we only reject session-scoped
    # classes when the caller passed a raw connection and would end up
    # with sessionId=0.
    if service_info.scoped == RpcScope.SESSION:
        if transport is None:
            raise ClientError(
                f"{service_class.__name__} is session-scoped and cannot be "
                f"created via create_client() with just a connection. Use "
                f"AsterClient.open_session() or AsterClient.client(), which "
                f"handle the session-id wiring automatically."
            )
        # Transport was passed; trust that it already carries the
        # session binding. ClientSession.client takes this path --
        # it builds an IrohTransport(session_id=self._session_id)
        # before calling create_client(..., transport=transport).

    if transport is None:
        if connection is None:
            raise ClientError("create_client requires either connection or transport")
        transport = IrohTransport(connection=connection, codec=codec)
    bind = getattr(transport, "bind_service", None)
    if bind is not None:
        # The header carries the service's own version (not always 1).
        bind(service_info.name, service_info.version)

    # Create client class dynamically
    client_cls = _generate_client_class(service_info)

    return client_cls(
        transport=transport,
        service_info=service_info,
        codec=codec,
        interceptors=interceptors,
    )


def create_local_client(
    service_class: type,
    implementation: Any,
    wire_compatible: bool = True,
    codec: ForyCodec | None = None,
    fory_config: ForyConfig | None = None,
    interceptors: list[Any] | None = None,
) -> ServiceClient:
    """Create a typed client stub for an in-process service.

    Uses LocalTransport internally for zero-copy in-memory calls.

    Args:
        service_class: A class decorated with @service.
        implementation: The service implementation instance.
        wire_compatible: If True, exercises full serialization pipeline.
            Defaults to True for conformance testing.
        codec: The ForyCodec for serialization.
        fory_config: Optional configuration for implicitly created codecs.
        interceptors: List of interceptor instances to apply to all calls.

    Returns:
        A ServiceClient instance with typed method stubs.

    Example::

        client = create_local_client(EchoService, EchoServiceImpl())
        response = await client.echo(EchoRequest(message="hello"))
    """
    from aster.decorators import _SERVICE_INFO_ATTR, _METHOD_INFO_ATTR
    from aster.transport.local import LocalTransport

    # Get service info
    service_info: ServiceInfo | None = getattr(service_class, _SERVICE_INFO_ATTR, None)
    if service_info is None:
        raise ClientError(
            f"Class {service_class.__name__} is not decorated with @service"
        )

    request_response_types = _collect_service_types(service_class, service_info)

    # Create codec
    if codec is None:
        codec = ForyCodec(
            mode=SerializationMode.XLANG,
            types=request_response_types if request_response_types else None,
            fory_config=fory_config,
        )

    # Build handler registry for LocalTransport
    def handler_registry(service: str, method: str):
        """Look up handler from the implementation."""
        handler = getattr(implementation, method, None)
        if handler is None:
            raise ClientError(f"No handler for {service}/{method}")

        # Get method info from the service class
        method_info: MethodInfo | None = getattr(
            getattr(service_class, method, None), _METHOD_INFO_ATTR, None
        )

        pattern = "unary"
        if method_info:
            pattern = method_info.pattern

        types = []
        if method_info:
            if method_info.request_type:
                types.append(method_info.request_type)
            if method_info.response_type:
                types.append(method_info.response_type)

        return handler, types, pattern

    transport = LocalTransport(
        handler_registry=handler_registry,
        codec=codec,
        wire_compatible=wire_compatible,
        interceptors=interceptors,
    )

    # Create client class dynamically
    client_cls = _generate_client_class(service_info)

    return client_cls(
        transport=transport,
        service_info=service_info,
        codec=codec,
        interceptors=None,
    )


def _generate_client_class(service_info: ServiceInfo) -> type:
    """Generate a ServiceClient subclass with typed method stubs."""

    class GeneratedClient(ServiceClient):
        """Generated client for {service_info.name}."""

    # Add methods for each RPC
    for method_name, method_info in service_info.methods.items():
        _add_method_stub(GeneratedClient, method_name, method_info, service_info)

    GeneratedClient.__name__ = f"{service_info.name}Client"
    GeneratedClient.__doc__ = f"Client for {service_info.name} v{service_info.version}"

    return GeneratedClient


def _add_method_stub(
    cls: type,
    method_name: str,
    method_info: MethodInfo,
    service_info: ServiceInfo | None = None,
) -> None:
    """Add a method stub to a client class."""

    if method_info.pattern == RpcPattern.UNARY:

        async def stub(
            self: ServiceClient,
            request: Any,
            *,
            metadata: dict[str, str] | None = None,
            timeout: float | None = None,
            serialization: SerializationMode | None = None,
            options: CallOptions | None = None,
        ) -> Any:
            """Unary RPC call."""
            return await self._call_unary(
                method_info=method_info,
                request=request,
                metadata=metadata,
                timeout=timeout,
                serialization_override=serialization,
                options=options,
            )

    elif method_info.pattern == RpcPattern.SERVER_STREAM:

        def stub(
            self: ServiceClient,
            request: Any,
            *,
            metadata: dict[str, str] | None = None,
            timeout: float | None = None,
            serialization: SerializationMode | None = None,
            options: CallOptions | None = None,
        ) -> AsyncIterator[Any]:
            """Server-streaming RPC call."""
            return self._call_server_stream(
                method_info=method_info,
                request=request,
                metadata=metadata,
                timeout=timeout,
                serialization_override=serialization,
                options=options,
            )

    elif method_info.pattern == RpcPattern.CLIENT_STREAM:

        async def stub(
            self: ServiceClient,
            requests: AsyncIterator[Any],
            *,
            metadata: dict[str, str] | None = None,
            timeout: float | None = None,
            serialization: SerializationMode | None = None,
            options: CallOptions | None = None,
        ) -> Any:
            """Client-streaming RPC call."""
            return await self._call_client_stream(
                method_info=method_info,
                requests=requests,
                metadata=metadata,
                timeout=timeout,
                serialization_override=serialization,
                options=options,
            )

    elif method_info.pattern == RpcPattern.BIDI_STREAM:

        def stub(
            self: ServiceClient,
            *,
            metadata: dict[str, str] | None = None,
            timeout: float | None = None,
            serialization: SerializationMode | None = None,
            options: CallOptions | None = None,
        ) -> BidiChannel:
            """Bidirectional-streaming RPC call."""
            return self._call_bidi_stream(
                method_info=method_info,
                metadata=metadata,
                timeout=timeout,
                serialization_override=serialization,
                options=options,
            )

    else:
        raise ClientError(f"Unknown RPC pattern: {method_info.pattern}")

    # Set method metadata
    stub.__name__ = method_name
    svc_name = service_info.name if service_info else "UnknownService"
    stub.__doc__ = f"{method_info.pattern} RPC to {svc_name}.{method_name}"

    setattr(cls, method_name, stub)


# ── RpcPattern import for internal use ──────────────────────────────────────


class RpcPattern:
    """RPC pattern enumeration."""

    UNARY = "unary"
    SERVER_STREAM = "server_stream"
    CLIENT_STREAM = "client_stream"
    BIDI_STREAM = "bidi_stream"


def _negotiate_serialization_mode(
    producer_modes: list[SerializationMode],
    client_modes: set[SerializationMode],
) -> SerializationMode:
    """Select serialization mode per spec S6.2.1.

    Walks the producer's preference list and picks the first mode the client
    also supports. Falls back to the producer's first advertised mode if there
    is no overlap (server will reject with INVALID_ARGUMENT if truly
    unsupported).
    """
    for mode in producer_modes:
        if mode in client_modes:
            return mode
    # Fallback: use producer's first preference
    if producer_modes:
        return producer_modes[0]
    return SerializationMode.XLANG
