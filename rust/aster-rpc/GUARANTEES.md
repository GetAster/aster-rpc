What `aster-rpc` guarantees: when objects are released and what closing them does, which
calls wait and on which threads, what each error means, and how the crate checks the library it
loads.

The crate is a safe layer over the prebuilt Aster library (`aster_transport_ffi`), which
`aster-sys` links. Everything below is behaviour of this crate and that library together, and
the crate's tests check it against the real library.

# The library check

The first call that reaches the library checks it once, whichever public function makes that
call. The library's ABI major version must equal the one `aster-sys` was generated for and its
minor must not be older. Every struct the two exchange must have the layout `aster-sys` expects;
a newer minor may append fields to a struct that carries its own size.

After a library fails the check, the crate calls nothing in it again: building, printing and
inspecting the error does not call it either. What a caller observes depends on the function:

- A function that returns [`Result`](crate::Result) returns the check's error. Its
  [`abi_failure`](crate::Error::abi_failure) status is `ASTER_STATUS_ABI_MISMATCH` (12), and its
  message names the version or the type and field that differ.
- A function that has no error to return panics with a message that starts "the Aster library
  cannot be used:" and gives the same reason. These are
  [`SecretKey::public_key`](crate::SecretKey::public_key),
  [`NamespaceSecret::id`](crate::NamespaceSecret::id),
  [`AuthorityFingerprint::of`](crate::AuthorityFingerprint::of),
  [`TraceContext::traceparent`](crate::rpc::TraceContext::traceparent),
  [`TraceContext::parse_traceparent`](crate::rpc::TraceContext::parse_traceparent) and
  [`contract_id`](crate::rpc::contract_id).
  `parse_traceparent` returns `None` only for malformed text, never for an unusable library.

`ASTER_LIBRARY_DIR` at build time makes `aster-sys` link the library in that directory instead
of downloading its pinned release; the check applies to it in the same way.

# Ownership and close

**Every library object belongs to one Rust value and is released when that value is dropped.**
Nothing needs a manual free. A value that depends on a runtime keeps it alive, so no handle
outlives what it needs. A handle used after its runtime closed fails with an error; it never
crashes or returns a stale answer.

**A drop never blocks the thread it runs on.** Releasing a server, a runtime or a health
listener can wait (a runtime's close joins its worker threads), so those releases run on the
crate's own reserve threads (see [the blocking pool](#the-blocking-pool)). A drop on an async
thread returns at once.

**Connections you dial.** Dropping the last handle of an
[`RpcConnection`](crate::rpc::RpcConnection) closes the connection, unless this node answers
calls on dialed connections
([`answer_calls_on_dialed_connections`](crate::AsterConfig::answer_calls_on_dialed_connections)); then it stays open for the
peer's calls until it is closed explicitly, the peer closes it, or the node shuts down.
[`RpcConnection::close`](crate::rpc::RpcConnection::close) closes it at once for every handle:
calls in flight fail and the peer sees the code and reason.

**Stopping a server.**

- [`AsterServer::shutdown`](crate::AsterServer::shutdown) stops serving and shuts its node down.
  It does not drain: each call still in progress ends, and its caller gets `CANCELLED` with the
  detail `aster.server_closed` ([`Error::is_server_closed`](crate::Error::is_server_closed)),
  while the connection can still deliver it.
- [`AsterServer::drain`](crate::AsterServer::drain) is the graceful stop. New connections are
  closed right after their handshake, and new calls on existing ones get `UNAVAILABLE` with the
  detail `aster.draining` ([`Error::is_draining`](crate::Error::is_draining)). Each connection
  closes once it has no call in flight and no live session; after the grace period the
  remaining ones close, which cancels their calls. Then it shuts down as above.
- Dropping an [`AsterServer`](crate::AsterServer) without either stops it too. Once the drop
  returns, no new call is admitted. Calls in progress end as for `shutdown`, but nothing is
  flushed and the node lives on until its last owner goes.
- `shutdown`, `drain` and `run` are cancel-safe: dropping their future leaves the stop running
  to the end.

**Closing a runtime.** When a runtime closes, each call or operation still running on it ends
with `CANCELLED` and the message "runtime closed", and a later call on one of its handles fails
with an error.
A server or node that created its own runtime closes it when it shuts down; one started on a
[`SharedRuntime`](crate::composition::SharedRuntime) leaves the runtime to its owner, who closes
it last ([`composition`](crate::composition) gives the order).

**Dropping a future.** Dropping the future of a call or an operation cancels it. A call that
has not started yet is removed without touching the library. A running one is cancelled in the
library and its result is discarded. Dropping the future of a stream's next item loses nothing:
the item stays in the stream for the next read. Dropping the stream cancels its call.

# Threads and blocking

**No call blocks an async thread.** Every library call that can wait (a unary call, reading a
request on the server, a drain, a session close, opening a call, a send under flow control, a
server or runtime close) runs on the crate's blocking pool. That is a set of plain threads the
crate owns. It does not use tokio's `spawn_blocking`, so your blocking pool never runs dry
because a peer is slow.

**Reading a response holds no thread.** A client's read of a response or a response stream
waits on the runtime's event queue, so any number of idle subscriptions cost the pool nothing.
A server's wait for its next request on a client-streaming or bidirectional call does hold a
thread (see the `Read` lane below).

**No panic crosses into your program.** A panic inside the library is caught there and the call
fails with status `ASTER_STATUS_PANIC`. After one, the library's state is unspecified: shut the
node or server down and start a new one. The library never calls back into your code on its own
threads; results come to you through the crate.

## The blocking pool

Work is split into four lanes, each with its own queue and threads, so one kind cannot starve
another:

| Lane | What runs there | Default budget |
| --- | --- | --- |
| `Read` | waits that last as long as a peer stays quiet: a server's read of its next request, a peer-event poll | 16 per runtime (`read_slots`), 64 in the process (`max_wait`) |
| `Call` | waits for a peer's answer for the length of one call: a unary call, a drain, a session close, a peer selection | 16 per runtime (`call_slots`), 64 in the process (`max_calls`) |
| `Io` | calls that block only for the library's own work: a send, opening a call, starting a server | 8 threads (`io_workers`), queue of 1024 (`io_queue`) |
| `Reserve` | cancel, close and drop | up to 32 threads (`reserve_workers`), or more: see below |

- A `Read` or `Call` request over its runtime's slots waits in that runtime's queue
  (`queue_per_runtime`, 256 per lane). A full queue refuses the request with an error that says
  so, and nothing is started.
- Idle reads never delay a unary call or a drain, and one runtime cannot take another's slots.
  More than 16 idle request streams on one server runtime queue further reads on that runtime.
- Threads start only when there is work and exit after 10 seconds idle, so a program that never
  waits holds none.
- Every live runtime and server keeps a `Reserve` thread from the moment it starts until it is
  released, so its close never needs a new thread. If the system refuses one, the start fails
  instead. These kept threads count toward `reserve_workers` but are not capped by it: the
  lane runs one thread for each live runtime and each live server when that is more. A server
  started with its own runtime holds two, whatever `reserve_workers` is. Size the process's
  thread limit from the number of runtimes and servers you keep open, plus `reserve_workers`.
- [`configure_blocking_pool`](crate::configure_blocking_pool) sets the budget; call it before
  the first runtime starts. Every field must be at least 1: a zero is refused with
  [`Error::InvalidArgument`](crate::Error::InvalidArgument) naming the field, and the budget in
  force is kept. `ASTER_SDK_BLOCKING_READ_SLOTS` and `ASTER_SDK_BLOCKING_CALL_SLOTS` set the
  per-runtime slots from the environment.
- [`blocking_pool_stats`](crate::blocking_pool_stats) reports the peaks, the queues and the
  longest wait in a queue, for sizing the budget from a real workload.

## The operation budget

Each asynchronous operation of a runtime (a connect, a node start, a document call, a pending
response read) holds one slot of the runtime's operation budget until it completes. The default
is 4096. Set it with `runtime_max_inflight_operations` in [`AsterConfig`](crate::AsterConfig),
`[runtime] max_inflight_operations` in TOML, or `ASTER_RUNTIME_MAX_INFLIGHT_OPERATIONS`. Zero
or a value above the limit is refused before a runtime starts.

An operation started past the budget is refused at once and nothing is started
([`Error::is_operation_limit`](crate::Error::is_operation_limit)). Closes have a small reserve
of their own, so a runtime whose budget is spent can still close its node and outboxes.

# Errors

Every fallible call returns [`aster::Error`](crate::Error):

- **[`Error::Rpc`](crate::Error::Rpc)** is the status a call ended with, from the peer or for
  the call: code, message and the trailer's details, exactly as sent. The helpers read the
  details: [`is_draining`](crate::Error::is_draining),
  [`is_not_dispatched`](crate::Error::is_not_dispatched) (the server refused the call before
  any handler ran, so it is safe to retry elsewhere) and
  [`is_server_closed`](crate::Error::is_server_closed).
- **[`Error::Connection`](crate::Error::Connection)** is a peer that could not be reached or a
  connection lost while dialing. [`is_dial_deadline`](crate::Error::is_dial_deadline) marks a
  dial that missed its own deadline.
- **[`Error::InvalidArgument`](crate::Error::InvalidArgument)** is a value refused before
  anything was sent.
- **[`Error::ContentPending`](crate::Error::ContentPending)** is a document entry that exists
  but whose content has not arrived yet.
- **[`Error::Transport`](crate::Error::Transport)** is any other failure.
  [`abi_failure`](crate::Error::abi_failure) gives the library's exact status and message when
  the failure came from the library.

**Which errors are worth retrying.** A state that is pending is never reported as absent:

- `UNAVAILABLE`: a peer, a policy store or an enrollment check that cannot answer now. For
  instance, a restarted node holds its registrations as pending until its policy refresh
  resolves them, and admission reports that as unavailable, not as "not enrolled".
- [`ContentPending`](crate::Error::ContentPending), until the content arrives.
- An operation refused by the budget, once another operation can finish.

Everything else, `Transport` included, does not imply a retry. An error from a stream read is
never a clean end of the stream: only the stream's own end is.

**Calls that end because something closed** say which: `CANCELLED` "runtime closed" for a
closed runtime, and `CANCELLED` with the detail `aster.server_closed` for a server stopped while
it held the call ([`Error::is_server_closed`](crate::Error::is_server_closed)). The detail
identifies that case only. A `CANCELLED` without it does not say who cancelled: a handler can
return `CANCELLED` itself, and the caller then gets the handler's code and message with no
details.
