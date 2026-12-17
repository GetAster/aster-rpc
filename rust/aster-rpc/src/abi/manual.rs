//! The header functions the annotations mark `hand`: the signature rules of the
//! generator cannot express them (a return that is not a status, a struct the
//! library points into its own memory, an error that carries a value). Each
//! one says why in `ffi/abi-annotations.toml`; `aster-sdk/generate.py
//! --verify-source` requires every one of them to be called here.

use std::ffi::CStr;

use aster_sys as sys;

use super::core::{check, ready, Error, Result, Status};
use super::generated::{Node, Server};

// ---------------------------------------------------------- version, errors --

/// The packed library version, `(major << 16) | (minor << 8) | patch`.
pub(crate) fn abi_version() -> u32 {
    // SAFETY: takes no arguments and touches no state.
    unsafe { sys::aster_abi_version() }
}

/// The library's release version string.
pub(crate) fn native_version() -> String {
    // SAFETY: the library returns a static NUL-terminated string.
    unsafe { CStr::from_ptr(sys::aster_version()) }
        .to_string_lossy()
        .into_owned()
}

/// The static name of a status value; unknown values (and negative ones) are
/// `ASTER_STATUS_UNKNOWN`.
pub(crate) fn status_name(raw: i32) -> &'static str {
    // SAFETY: the library returns a static NUL-terminated string for any value.
    let name = unsafe { CStr::from_ptr(sys::aster_status_name(raw)) };
    name.to_str().unwrap_or("ASTER_STATUS_UNKNOWN")
}

/// The text the library recorded for the last failing call of this thread.
pub(crate) fn last_error_message() -> String {
    let mut msg = [0u8; 4096];
    // SAFETY: `msg` is writable for its length.
    let n = unsafe { sys::aster_last_error_message(msg.as_mut_ptr(), msg.len()) }.min(msg.len());
    String::from_utf8_lossy(&msg[..n]).into_owned()
}

// ------------------------------------------------------------------ runtime --

/// A new runtime; the handle is released by [`runtime_close`]. `max_inflight_operations` is the
/// runtime's operation budget (0 = the library's default, 4096).
pub(crate) fn runtime_new(worker_threads: u32, max_inflight_operations: u32) -> Result<u64> {
    let config = sys::aster_runtime_config_t {
        struct_size: std::mem::size_of::<sys::aster_runtime_config_t>() as u32,
        worker_threads,
        event_queue_capacity: 0,
        max_inflight_operations,
    };
    let mut id = 0u64;
    // SAFETY: `config` and `id` are live locals.
    check(unsafe { sys::aster_runtime_new(sys::ASTER_ABI_VERSION_MAJOR, &config, &mut id) })?;
    Ok(id)
}

/// Close a runtime: it unregisters at once and the last reference to it shuts
/// its tokio runtime down, on this thread unless this thread is a tokio thread
/// (`ffi/src/lib.rs` `Drop for BridgeRuntime`).
pub(crate) fn runtime_close(id: u64) -> Result<()> {
    // SAFETY: a plain value argument.
    check(unsafe { sys::aster_runtime_close(id) })
}

/// Poll up to `max` events of `rt`, waiting up to `timeout_ms` for the first.
/// Each event's `buffer`, when nonzero, is released with
/// [`release_event_buffer`] once its `data_ptr` bytes are copied.
///
/// Takes the runtime's id, not a reference: the operation poller must not keep the runtime
/// alive, or the last owner's drop would never run. A closed runtime polls as empty.
pub(crate) fn poll_events(rt: u64, max: usize, timeout_ms: u32) -> Vec<sys::aster_event_t> {
    let mut events = vec![sys::aster_event_t::default(); max];
    // SAFETY: `events` is writable for `max` entries.
    let n = unsafe { sys::aster_poll_events(rt, events.as_mut_ptr(), max, timeout_ms) };
    events.truncate(n.min(max));
    events
}

/// Release an event's buffer.
pub(crate) fn release_event_buffer(rt: u64, buffer: u64) {
    // SAFETY: a plain value argument; releasing an id twice is NOT_FOUND.
    let _ = unsafe { sys::aster_buffer_release(rt, buffer) };
}

/// Release a library-owned `aster_bytes_t` with the `ptr` and `len` it returned.
pub(crate) fn string_release(bytes: sys::aster_bytes_t) {
    // SAFETY: the caller passes back exactly what the library returned, once.
    let _ = unsafe { sys::aster_string_release(bytes.ptr, bytes.len) };
}

/// Release a leased call buffer. Call buffers are process-global: any runtime
/// id (or 0) releases one.
pub(crate) fn release_call_buffer(rt: u64, buffer: u64) {
    // SAFETY: a plain value argument.
    let _ = unsafe { sys::aster_call_buffer_release(rt, buffer) };
}

/// Release a leased dispatch buffer of `server`.
pub(crate) fn release_dispatch_buffer(rt: u64, server: u64, buffer: u64) {
    // SAFETY: a plain value argument.
    let _ = unsafe { sys::aster_dispatch_buffer_release(rt, server, buffer) };
}

/// Every struct the library's header declares, as the library was built.
pub(crate) fn layouts() -> Result<&'static [sys::aster_type_layout_t]> {
    let mut table: *const sys::aster_type_layout_t = std::ptr::null();
    let mut len = 0u64;
    // SAFETY: both out pointers are live locals.
    check(unsafe { sys::aster_abi_layouts(&mut table, &mut len) })?;
    if table.is_null() {
        return Ok(&[]);
    }
    // SAFETY: the table is `len` entries in static memory, never released.
    Ok(unsafe { std::slice::from_raw_parts(table, len as usize) })
}

// --------------------------------------------------------- dispatch (server) --

impl Server {
    /// Drain up to `max` dispatch events, waiting up to `timeout_ms` for the
    /// first. Single consumer: one thread at a time. Each `CALL` event's
    /// `buffer` is released with [`Server::release_buffer`] once its request
    /// and peer bytes are copied.
    pub(crate) fn poll(&self, max: u32, timeout_ms: u32) -> Vec<sys::aster_dispatch_event_t> {
        let mut events = vec![sys::aster_dispatch_event_t::default(); max as usize];
        // SAFETY: `events` is writable for `max` entries.
        let n = unsafe {
            sys::aster_server_poll(
                self.rt.id(),
                self.raw(),
                events.as_mut_ptr(),
                max,
                timeout_ms,
            )
        };
        events.truncate((n as usize).min(max as usize));
        events
    }

    /// Release a dispatch event's buffer.
    pub(crate) fn release_buffer(&self, buffer: u64) {
        release_dispatch_buffer(self.rt.id(), self.raw(), buffer);
    }

    /// How many calls are live.
    pub(crate) fn live_calls(&self) -> u64 {
        // SAFETY: plain value arguments.
        unsafe { sys::aster_server_live_calls(self.raw()) }
    }

    /// `0` = live; anything else = cancelled, finished or unknown (stop producing).
    pub(crate) fn is_cancelled(&self, call_id: u64) -> bool {
        // SAFETY: plain value arguments.
        unsafe { sys::aster_dispatch_is_cancelled(self.rt.id(), self.raw(), call_id) != 0 }
    }

    /// The terminal single-shot response: `payload` plus the trailer
    /// `status_aev1` (`None` = OK). `QUEUE_FULL` carries the capacity the
    /// response needs in [`Error::required_len`].
    pub(crate) fn respond(
        &self,
        call_id: u64,
        payload: &[u8],
        status_aev1: Option<&[u8]>,
    ) -> Result<()> {
        let (status_ptr, status_len) =
            status_aev1.map_or((std::ptr::null(), 0), |s| (s.as_ptr(), s.len()));
        let mut required = 0u64;
        // SAFETY: the slices outlive the call; `required` is a live local.
        let rc = unsafe {
            sys::aster_dispatch_respond(
                self.rt.id(),
                self.raw(),
                call_id,
                payload.as_ptr(),
                len32(payload)?,
                status_ptr,
                u32::try_from(status_len)
                    .map_err(|_| Error::invalid("a status exceeds the ABI's u32 length"))?,
                &mut required,
            )
        };
        queue_full_aware(rc, required)
    }

    /// One response data frame; `payload` must not be empty. `QUEUE_FULL` as
    /// for [`Server::respond`].
    pub(crate) fn send(&self, call_id: u64, payload: &[u8]) -> Result<()> {
        let mut required = 0u64;
        // SAFETY: the slice outlives the call; `required` is a live local.
        let rc = unsafe {
            sys::aster_dispatch_send(
                self.rt.id(),
                self.raw(),
                call_id,
                payload.as_ptr(),
                len32(payload)?,
                &mut required,
            )
        };
        queue_full_aware(rc, required)
    }

    /// The trailer that ends a streaming response. `QUEUE_FULL` as for
    /// [`Server::respond`].
    pub(crate) fn finish(&self, call_id: u64, status_aev1: &[u8]) -> Result<()> {
        let mut required = 0u64;
        // SAFETY: the slice outlives the call; `required` is a live local.
        let rc = unsafe {
            sys::aster_dispatch_finish(
                self.rt.id(),
                self.raw(),
                call_id,
                status_aev1.as_ptr(),
                len32(status_aev1)?,
                &mut required,
            )
        };
        queue_full_aware(rc, required)
    }

    /// The transport peer, principal and forwarding actor of a live call, copied.
    pub(crate) fn identity(&self, call_id: u64) -> Result<DispatchIdentity> {
        let mut raw = sys::aster_dispatch_identity_t {
            struct_size: std::mem::size_of::<sys::aster_dispatch_identity_t>() as u32,
            ..Default::default()
        };
        // SAFETY: `raw` is a live local with its size set.
        check(unsafe {
            sys::aster_dispatch_identity(self.rt.id(), self.raw(), call_id, &mut raw)
        })?;
        let copy = |ptr: *const u8, len: u32| {
            if ptr.is_null() || len == 0 {
                Vec::new()
            } else {
                // SAFETY: the library leased `len` bytes at `ptr` until `buffer` is released.
                unsafe { std::slice::from_raw_parts(ptr, len as usize) }.to_vec()
            }
        };
        let identity = DispatchIdentity {
            flags: raw.flags,
            peer: copy(raw.peer_ptr, raw.peer_len),
            principal: copy(raw.principal_ptr, raw.principal_len),
            actor: copy(raw.actor_ptr, raw.actor_len),
        };
        if raw.buffer != 0 {
            self.release_buffer(raw.buffer);
        }
        Ok(identity)
    }
}

/// A live call's identity (`aster_dispatch_identity_t`), copied out.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct DispatchIdentity {
    /// `ASTER_DISPATCH_IDENTITY_*`.
    pub(crate) flags: u32,
    pub(crate) peer: Vec<u8>,
    pub(crate) principal: Vec<u8>,
    pub(crate) actor: Vec<u8>,
}

fn len32(bytes: &[u8]) -> Result<u32> {
    super::core::len32(bytes)
}

fn queue_full_aware(rc: i32, required: u64) -> Result<()> {
    if rc == 0 {
        return Ok(());
    }
    let mut error = Error::from_status(rc);
    if error.status == Status::QueueFull {
        error.required_len = Some(required);
    }
    Err(error)
}

// ------------------------------------------------------------------- node --

impl Node {
    /// Add a peer address to the node's lookup. The address's strings are
    /// borrowed views the library copies before returning.
    pub(crate) fn add_node_addr(&self, addr: &sys::aster_node_addr_t) -> Result<()> {
        // SAFETY: the views in `addr` are valid for the call, which copies them.
        check(unsafe { sys::aster_add_node_addr(self.rt.id(), self.raw(), *addr) })
    }

    /// The node's address, copied out of the scratch buffer it is packed into.
    pub(crate) fn addr_info(&self) -> Result<NodeAddr> {
        let mut scratch = vec![0u8; 8192];
        for _ in 0..4 {
            let mut out = sys::aster_node_addr_t {
                endpoint_id: sys::aster_bytes_t {
                    ptr: std::ptr::null(),
                    len: 0,
                },
                relay_url: sys::aster_bytes_t {
                    ptr: std::ptr::null(),
                    len: 0,
                },
                direct_addresses: sys::aster_bytes_list_t {
                    items: std::ptr::null(),
                    len: 0,
                },
            };
            // SAFETY: `scratch` and `out` are live locals; the views in `out` borrow
            // `scratch`, which is not touched until they are copied below.
            let rc = unsafe {
                sys::aster_node_addr_info(
                    self.rt.id(),
                    self.raw(),
                    scratch.as_mut_ptr(),
                    scratch.len(),
                    &mut out,
                )
            };
            if rc == 5 {
                scratch.resize(scratch.len() * 2, 0);
                continue;
            }
            check(rc)?;
            let view = |b: &sys::aster_bytes_t| {
                if b.ptr.is_null() {
                    Vec::new()
                } else {
                    // SAFETY: the view points into `scratch`, alive here.
                    unsafe { std::slice::from_raw_parts(b.ptr, b.len) }.to_vec()
                }
            };
            let direct = if out.direct_addresses.items.is_null() {
                Vec::new()
            } else {
                // SAFETY: the descriptor array is `len` views in `scratch`.
                unsafe {
                    std::slice::from_raw_parts(out.direct_addresses.items, out.direct_addresses.len)
                }
                .iter()
                .map(view)
                .collect()
            };
            return Ok(NodeAddr {
                endpoint_id: view(&out.endpoint_id),
                relay_url: (!out.relay_url.ptr.is_null()).then(|| view(&out.relay_url)),
                direct_addresses: direct,
            });
        }
        Err(Error::invalid("a node address does not fit 64 KiB"))
    }
}

/// A node's address, copied.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct NodeAddr {
    pub(crate) endpoint_id: Vec<u8>,
    pub(crate) relay_url: Option<Vec<u8>>,
    pub(crate) direct_addresses: Vec<Vec<u8>>,
}

// ------------------------------------------------------------ observability --

/// The W3C `traceparent` text of a span context.
pub(crate) fn trace_context_format(ctx: &sys::aster_span_context_t) -> Result<Vec<u8>> {
    // It can be a process's first call, so it checks the library first.
    ready()?;
    let mut buf = [0u8; 64];
    let mut len = 0u32;
    // SAFETY: `buf` is writable for 64 bytes, `len` and `ctx` are live.
    check(unsafe {
        sys::aster_trace_context_format(ctx, buf.as_mut_ptr(), buf.len() as u32, &mut len)
    })?;
    Ok(buf[..(len as usize).min(buf.len())].to_vec())
}

/// One record of the log bridge, copied.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct LogRecord {
    pub(crate) level: u8,
    pub(crate) flags: u8,
    pub(crate) timestamp_unix_ns: i64,
    pub(crate) trace_id: [u8; 16],
    pub(crate) span_id: [u8; 8],
    pub(crate) call_id: u64,
    pub(crate) target: Vec<u8>,
    pub(crate) message: Vec<u8>,
    /// A k/v list (`u32 LE count`, then `u32 LE len` + bytes per key and value).
    pub(crate) fields: Vec<u8>,
}

/// Up to `max` log records, waiting up to `timeout_ms` for the first. One poller
/// per process; the library's buffers are valid until the next poll, so the
/// records are copied here.
pub(crate) fn log_poll(max: u32, timeout_ms: u32) -> Result<Vec<LogRecord>> {
    // It can be a process's first call, so it checks the library first.
    ready()?;
    let mut records = vec![sys::aster_log_record_t::default(); max as usize];
    let mut count = 0u32;
    // SAFETY: `records` is writable for `max` entries of the size passed; `count` is live.
    check(unsafe {
        sys::aster_log_poll(
            records.as_mut_ptr(),
            std::mem::size_of::<sys::aster_log_record_t>() as u32,
            max,
            timeout_ms,
            &mut count,
        )
    })?;
    let copy = |ptr: *const u8, len: u32| {
        if ptr.is_null() || len == 0 {
            Vec::new()
        } else {
            // SAFETY: valid until the next poll, which cannot start while this one runs.
            unsafe { std::slice::from_raw_parts(ptr, len as usize) }.to_vec()
        }
    };
    Ok(records
        .iter()
        .take(count as usize)
        .map(|r| LogRecord {
            level: r.level,
            flags: r.flags,
            timestamp_unix_ns: r.timestamp_unix_ns,
            trace_id: r.trace_id,
            span_id: r.span_id,
            call_id: r.call_id,
            target: copy(r.target_ptr, r.target_len),
            message: copy(r.message_ptr, r.message_len),
            fields: copy(r.fields_ptr, r.fields_len),
        })
        .collect())
}

// ------------------------------------------------------------------- keys --

/// The Ed25519 public key (the node id) of a 32-byte secret key (`aster_secret_key_public_key`).
pub(crate) fn secret_key_public_key(secret: &[u8; 32]) -> Result<[u8; 32]> {
    // It can be a process's first call, so it checks the library first.
    ready()?;
    let mut out = [0u8; 32];
    // SAFETY: `secret` is readable and `out` writable for 32 bytes, both live locals.
    check(unsafe { sys::aster_secret_key_public_key(secret.as_ptr(), out.as_mut_ptr()) })?;
    Ok(out)
}

/// Release a peer-event receiver by its raw handle, waking a poll parked on it
/// (`aster_peer_events_release`); the handle's own `Drop` then finds it released.
pub(crate) fn peer_events_release(raw: u64) {
    // SAFETY: takes a handle id by value; an unknown or released id is `NOT_FOUND`, ignored.
    let _ = unsafe { sys::aster_peer_events_release(raw) };
}
