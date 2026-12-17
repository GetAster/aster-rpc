//! What the generated handle layer stands on: the runtime, the error, and the
//! conversions for strings, byte buffers and out-structs.
//!
//! Memory crosses the library boundary only through its release functions: a
//! buffer the library hands out is copied into a `Vec<u8>` and released at once
//! (`take_owned`, `copy_leased` plus the generated paired release), or kept in an
//! [`Owned`] that releases it on drop. Nothing here frees library memory with
//! Rust's allocator, and nothing hands the library Rust-allocated memory to keep.

use std::fmt;
use std::ops::Deref;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, OnceLock};

use aster_sys as sys;

use super::manual;

// ------------------------------------------------------------------ errors --

/// An ABI status, as `aster_status_t` names it. Statuses this crate does not
/// know (a newer library minor) keep their number in [`Status::Other`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum Status {
    InvalidArgument,
    NotFound,
    AlreadyClosed,
    QueueFull,
    BufferTooSmall,
    Unsupported,
    Internal,
    Timeout,
    Cancelled,
    ConnectionRefused,
    StreamReset,
    AbiMismatch,
    VerificationFailed,
    Unauthenticated,
    PermissionDenied,
    CredentialExpired,
    AlreadyExists,
    OperationLimit,
    Unavailable,
    ContentPending,
    Panic,
    Other(i32),
}

/// What the header says a caller may do about a status (`aster_status_t` and
/// the per-function docs). Everything else is not retryable as it stands.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Retry {
    /// `UNAVAILABLE`: "the operation could not complete now and may be retried".
    Later,
    /// `CONTENT_PENDING`: the entry exists but its content has not arrived;
    /// the payload carries progress. A pending state, never an absence.
    WhenReady,
    /// `QUEUE_FULL`: the response ring is full; "retry the exact call", or reserve
    /// capacity and retry on `RESPONSE_WRITABLE` (`aster_dispatch_respond`).
    WhenWritable,
    /// `OPERATION_LIMIT`: nothing started; "retried only when the caller knows an
    /// existing operation can finish independently".
    WhenAnotherOperationFinishes,
    /// `BUFFER_TOO_SMALL`: retry with the size the call reported.
    WithLargerBuffer,
}

impl Status {
    pub(crate) fn from_raw(raw: i32) -> Self {
        match raw {
            1 => Self::InvalidArgument,
            2 => Self::NotFound,
            3 => Self::AlreadyClosed,
            4 => Self::QueueFull,
            5 => Self::BufferTooSmall,
            6 => Self::Unsupported,
            7 => Self::Internal,
            8 => Self::Timeout,
            9 => Self::Cancelled,
            10 => Self::ConnectionRefused,
            11 => Self::StreamReset,
            12 => Self::AbiMismatch,
            13 => Self::VerificationFailed,
            14 => Self::Unauthenticated,
            15 => Self::PermissionDenied,
            16 => Self::CredentialExpired,
            17 => Self::AlreadyExists,
            18 => Self::OperationLimit,
            19 => Self::Unavailable,
            20 => Self::ContentPending,
            21 => Self::Panic,
            other => Self::Other(other),
        }
    }

    /// The header's name of the status (`ASTER_STATUS_NOT_FOUND`, ...), from this crate's own
    /// table: an error is built and printed without calling the library, so the error that
    /// rejects an incompatible library never calls it. A status this crate does not know (a
    /// newer library minor) is named by the library, which only a library that passed the check
    /// can have returned; otherwise `ASTER_STATUS_UNKNOWN`.
    pub(crate) fn name(self) -> &'static str {
        match self {
            Self::InvalidArgument => "ASTER_STATUS_INVALID_ARGUMENT",
            Self::NotFound => "ASTER_STATUS_NOT_FOUND",
            Self::AlreadyClosed => "ASTER_STATUS_ALREADY_CLOSED",
            Self::QueueFull => "ASTER_STATUS_QUEUE_FULL",
            Self::BufferTooSmall => "ASTER_STATUS_BUFFER_TOO_SMALL",
            Self::Unsupported => "ASTER_STATUS_UNSUPPORTED",
            Self::Internal => "ASTER_STATUS_INTERNAL",
            Self::Timeout => "ASTER_STATUS_TIMEOUT",
            Self::Cancelled => "ASTER_STATUS_CANCELLED",
            Self::ConnectionRefused => "ASTER_STATUS_CONNECTION_REFUSED",
            Self::StreamReset => "ASTER_STATUS_STREAM_RESET",
            Self::AbiMismatch => "ASTER_STATUS_ABI_MISMATCH",
            Self::VerificationFailed => "ASTER_STATUS_VERIFICATION_FAILED",
            Self::Unauthenticated => "ASTER_STATUS_UNAUTHENTICATED",
            Self::PermissionDenied => "ASTER_STATUS_PERMISSION_DENIED",
            Self::CredentialExpired => "ASTER_STATUS_CREDENTIAL_EXPIRED",
            Self::AlreadyExists => "ASTER_STATUS_ALREADY_EXISTS",
            Self::OperationLimit => "ASTER_STATUS_OPERATION_LIMIT",
            Self::Unavailable => "ASTER_STATUS_UNAVAILABLE",
            Self::ContentPending => "ASTER_STATUS_CONTENT_PENDING",
            Self::Panic => "ASTER_STATUS_PANIC",
            Self::Other(raw) if accepted() => manual::status_name(raw),
            Self::Other(_) => "ASTER_STATUS_UNKNOWN",
        }
    }

    pub(crate) fn retry(self) -> Option<Retry> {
        match self {
            Self::Unavailable => Some(Retry::Later),
            Self::ContentPending => Some(Retry::WhenReady),
            Self::QueueFull => Some(Retry::WhenWritable),
            Self::OperationLimit => Some(Retry::WhenAnotherOperationFinishes),
            Self::BufferTooSmall => Some(Retry::WithLargerBuffer),
            _ => None,
        }
    }
}

/// A failed ABI call: its status and the text the library recorded for the
/// calling thread (`aster_last_error_message`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Error {
    pub(crate) raw: i32,
    pub(crate) status: Status,
    pub(crate) message: String,
    /// `QUEUE_FULL` of a dispatch send: the capacity the response needs.
    pub(crate) required_len: Option<u64>,
}

impl Error {
    /// The status `raw`, with the thread's last error text. Call it on the
    /// thread that made the failing call, before another call.
    pub(crate) fn from_status(raw: i32) -> Self {
        Self {
            raw,
            status: Status::from_raw(raw),
            message: manual::last_error_message(),
            required_len: None,
        }
    }

    /// An error this crate raises itself (an argument no ABI call could carry).
    pub(crate) fn invalid(message: impl Into<String>) -> Self {
        Self {
            raw: 1,
            status: Status::InvalidArgument,
            message: message.into(),
            required_len: None,
        }
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} ({}): {}", self.status.name(), self.raw, self.message)
    }
}

impl std::error::Error for Error {}

pub(crate) type Result<T> = std::result::Result<T, Error>;

/// `Ok` for status 0; otherwise the error, with the thread's last error text.
pub(crate) fn check(raw: i32) -> Result<()> {
    if raw == 0 {
        Ok(())
    } else {
        Err(Error::from_status(raw))
    }
}

// ----------------------------------------------------------------- runtime --

/// Why the library cannot be used, once, before the first runtime.
fn verified() -> Result<()> {
    static VERIFIED: OnceLock<std::result::Result<(), String>> = OnceLock::new();
    VERIFIED
        .get_or_init(|| sys::verify().map_err(|e| e.to_string()))
        .clone()
        .map_err(|message| Error {
            raw: 12,
            status: Status::AbiMismatch,
            message,
            required_len: None,
        })
}

/// Check the library once and unlock its config functions. Everything that starts a
/// session with the library calls it first: `Runtime::new`, and a config built before any
/// runtime (`aster_config_init` and the others answer "call aster_abi_accept(9) or
/// aster_runtime_new first" until then).
pub(crate) fn ready() -> Result<()> {
    READY
        .get_or_init(|| {
            verified()?;
            super::generated::abi_accept(sys::ASTER_ABI_VERSION_MAJOR)
        })
        .clone()
}

static READY: OnceLock<std::result::Result<(), Error>> = OnceLock::new();

/// Whether the library passed the check and accepted this crate's ABI (without checking it now).
fn accepted() -> bool {
    matches!(READY.get(), Some(Ok(())))
}

/// Whether `error` is the library check's refusal ([`ready`]): the library cannot be used.
pub(crate) fn unusable(error: &Error) -> bool {
    error.status == Status::AbiMismatch
}

/// The value of a library call made by a function that has no error to return. A library that
/// failed the check panics with the check's reason (GUARANTEES.md, "The library check"); any
/// other failure is a defect of the call, reported with `call`.
pub(crate) fn infallible<T>(result: Result<T>, call: &str) -> T {
    match result {
        Ok(value) => value,
        Err(e) if unusable(&e) => panic!("the Aster library cannot be used: {}", e.message),
        Err(e) => panic!("{call} failed: {e}"),
    }
}

/// A runtime of the Aster library. Closed once, by [`Runtime::close`] or when
/// the last reference goes; every runtime-scoped handle holds a reference, so a
/// handle never outlives the runtime it needs.
#[derive(Debug)]
pub(crate) struct RuntimeCore {
    id: u64,
    closed: AtomicBool,
    /// The cleanup path of this runtime's close (see [`Hooks::enroll`]). Declared last: it
    /// outlives the offload `Drop` queues.
    _owner: Option<Owner>,
}

pub(crate) type RuntimeRef = Arc<RuntimeCore>;

impl RuntimeCore {
    pub(crate) fn id(&self) -> u64 {
        self.id
    }

    /// Close the runtime, once. A later close, or the drop, is a no-op. Calls
    /// of a closed runtime end with `CANCELLED` "runtime closed" (step 1).
    pub(crate) fn close(&self) -> Result<()> {
        if self.closed.swap(true, Ordering::AcqRel) {
            return Ok(());
        }
        manual::runtime_close(self.id)
    }
}

impl Drop for RuntimeCore {
    fn drop(&mut self) {
        // The last owner may be any thread, a consumer's async thread included, and the close
        // joins the runtime's workers. When the bridge has installed an offload, the close runs
        // on its reserved lane instead (CONTRACTS.md, "Dropping a handle that blocks").
        if self.closed.swap(true, Ordering::AcqRel) {
            return;
        }
        let id = self.id;
        let close = move || {
            let _ = manual::runtime_close(id);
        };
        match HOOKS.get() {
            Some(hooks) => (hooks.offload)(Box::new(close)),
            None => close(),
        }
    }
}

/// What a live owner holds so that its release has somewhere to run (a reservation on the
/// bridge's reserve lane).
pub(crate) type Owner = Box<dyn std::any::Any + Send + Sync>;

/// How the bridge runs what the handle layer cannot run inline. Installed once; without it
/// (the handle layer's own tests) a release runs on the dropping thread.
pub(crate) struct Hooks {
    /// Where a blocking release runs: a thread of the bridge, never the dropping one.
    pub(crate) offload: fn(Box<dyn FnOnce() + Send>),
    /// Establish the cleanup path of one live owner, before the owner exists: capacity for its
    /// release on the offload's threads. Fails when that cannot be given.
    pub(crate) enroll: fn() -> std::result::Result<Owner, String>,
}

static HOOKS: OnceLock<Hooks> = OnceLock::new();

/// Install the hooks. The first call wins.
pub(crate) fn set_hooks(hooks: Hooks) {
    let _ = HOOKS.set(hooks);
}

/// The cleanup path for one more live owner (a server), or `None` where no bridge is installed.
pub(crate) fn enroll_owner() -> std::result::Result<Option<Owner>, String> {
    HOOKS.get().map(|h| (h.enroll)()).transpose()
}

/// Run `release` where blocking releases run: on the bridge's reserved lane, or inline when
/// none is installed.
pub(crate) fn offload(release: Box<dyn FnOnce() + Send>) {
    match HOOKS.get() {
        Some(hooks) => (hooks.offload)(release),
        None => release(),
    }
}

/// The library's runtime, as the safe layer holds it.
#[derive(Clone, Debug)]
pub(crate) struct Runtime {
    pub(crate) core: RuntimeRef,
}

impl Runtime {
    /// A runtime with `worker_threads` tokio workers (0 = the library's
    /// default). Refuses a library whose ABI or struct layouts differ from the
    /// ones `aster-sys` was generated for, before any other call.
    pub(crate) fn new(worker_threads: u32) -> Result<Self> {
        Self::with_budget(worker_threads, 0)
    }

    /// [`new`](Runtime::new) with the runtime's operation budget (`max_inflight_operations`,
    /// 0 = the library's default).
    pub(crate) fn with_budget(worker_threads: u32, max_inflight_operations: u32) -> Result<Self> {
        ready()?;
        // The close's cleanup path is established before the runtime exists.
        let owner = enroll_owner().map_err(|message| Error {
            raw: 7,
            status: Status::Internal,
            message,
            required_len: None,
        })?;
        let id = manual::runtime_new(worker_threads, max_inflight_operations)?;
        Ok(Self {
            core: Arc::new(RuntimeCore {
                id,
                closed: AtomicBool::new(false),
                _owner: owner,
            }),
        })
    }

    pub(crate) fn close(&self) -> Result<()> {
        self.core.close()
    }
}

/// The id of an asynchronous operation. Its result arrives as an event
/// carrying the `user_data` the call was given; `aster_operation_cancel` still
/// delivers a terminal event.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) struct Operation(pub(crate) u64);

// ---------------------------------------------------------------- buffers --

/// A byte slice as the library's view of it. Valid while `bytes` is borrowed.
pub(crate) fn bytes_of(bytes: &[u8]) -> sys::aster_bytes_t {
    sys::aster_bytes_t {
        ptr: bytes.as_ptr(),
        len: bytes.len(),
    }
}

/// A list of byte slices as the library's view: the vector holds the item
/// array, so it must stay alive across the call.
pub(crate) fn bytes_list_of(items: &[&[u8]]) -> (Vec<sys::aster_bytes_t>, sys::aster_bytes_list_t) {
    let views: Vec<sys::aster_bytes_t> = items.iter().map(|b| bytes_of(b)).collect();
    let list = sys::aster_bytes_list_t {
        items: views.as_ptr(),
        len: views.len(),
    };
    (views, list)
}

/// A slice length as the ABI's `u32`.
pub(crate) fn len32(bytes: &[u8]) -> Result<u32> {
    u32::try_from(bytes.len()).map_err(|_| Error::invalid("a payload exceeds the ABI's u32 length"))
}

/// The error for a list longer than the ABI's `u32` count.
pub(crate) fn too_many() -> Error {
    Error::invalid("a list exceeds the ABI's u32 count")
}

/// Copy `len` bytes a leased buffer holds.
///
/// # Safety
/// `ptr` is NULL or readable for `len` bytes, and stays so for the call.
pub(crate) unsafe fn copy_leased(ptr: *const u8, len: u32) -> Vec<u8> {
    if ptr.is_null() || len == 0 {
        Vec::new()
    } else {
        // SAFETY: the caller's contract.
        unsafe { std::slice::from_raw_parts(ptr, len as usize) }.to_vec()
    }
}

/// Copy a library-owned `aster_bytes_t` and release it with
/// `aster_string_release`, once, with the `ptr` and `len` the library returned.
pub(crate) fn take_owned(bytes: sys::aster_bytes_t) -> Vec<u8> {
    if bytes.ptr.is_null() || bytes.len == 0 {
        return Vec::new();
    }
    // SAFETY: the library returned `len` readable bytes at `ptr` and keeps them
    // until `aster_string_release`.
    let copy = unsafe { std::slice::from_raw_parts(bytes.ptr, bytes.len) }.to_vec();
    manual::string_release(bytes);
    copy
}

/// Copy a view the library keeps in its own storage and does not hand over (a view the
/// header calls borrowed): never released here.
pub(crate) fn copy_borrowed(bytes: sys::aster_bytes_t) -> Vec<u8> {
    if bytes.ptr.is_null() || bytes.len == 0 {
        Vec::new()
    } else {
        // SAFETY: the view is valid until the call that owns it changes or releases it, which
        // cannot happen while the caller holds the `&` it passed.
        unsafe { std::slice::from_raw_parts(bytes.ptr, bytes.len) }.to_vec()
    }
}

const INITIAL_BUFFER: usize = 256;

/// A caller-buffer call that reports the size needed through `*out_len` on
/// `BUFFER_TOO_SMALL` and takes the capacity separately
/// (`ffi/src/lib.rs` `aster_node_id`). Retried once with the reported size.
pub(crate) fn grow_buffer(
    mut call: impl FnMut(*mut u8, usize, *mut usize) -> i32,
) -> Result<Vec<u8>> {
    let mut buf = vec![0u8; INITIAL_BUFFER];
    for _ in 0..2 {
        let mut len = 0usize;
        match call(buf.as_mut_ptr(), buf.len(), &mut len) {
            0 => {
                buf.truncate(len);
                return Ok(buf);
            }
            5 if len > buf.len() => buf.resize(len, 0),
            raw => return Err(Error::from_status(raw)),
        }
    }
    Err(Error::invalid(
        "the library's reported buffer size changed between two calls",
    ))
}

/// As [`grow_buffer`], for the shape whose `*out_len` carries the capacity in
/// and the length out (`ffi/src/lib.rs` `write_to_caller_buf`).
pub(crate) fn grow_buffer_inout(
    mut call: impl FnMut(*mut u8, *mut usize) -> i32,
) -> Result<Vec<u8>> {
    let mut buf = vec![0u8; INITIAL_BUFFER];
    for _ in 0..2 {
        let mut len = buf.len();
        match call(buf.as_mut_ptr(), &mut len) {
            0 => {
                buf.truncate(len);
                return Ok(buf);
            }
            5 if len > buf.len() => buf.resize(len, 0),
            raw => return Err(Error::from_status(raw)),
        }
    }
    Err(Error::invalid(
        "the library's reported buffer size changed between two calls",
    ))
}

// ------------------------------------------------------------ out structs --

/// A struct the library filled and the caller must release.
pub(crate) trait Release {
    /// Release what the struct owns, once.
    fn release(&mut self);
}

/// A library-filled struct, released on drop. Its pointer fields borrow
/// library memory that lives until then: read them through [`Owned::bytes`].
pub(crate) struct Owned<T: Release>(T);

impl<T: Release> Owned<T> {
    pub(crate) fn new(value: T) -> Self {
        Self(value)
    }

    /// The bytes of a field of the struct, valid while `self` is.
    pub(crate) fn bytes(&self, field: impl Fn(&T) -> sys::aster_bytes_t) -> &[u8] {
        let view = field(&self.0);
        if view.ptr.is_null() || view.len == 0 {
            &[]
        } else {
            // SAFETY: the field points into memory the library keeps until
            // `release`, which only `drop` calls, after this borrow ends.
            unsafe { std::slice::from_raw_parts(view.ptr, view.len) }
        }
    }
}

impl<T: Release> Deref for Owned<T> {
    type Target = T;
    fn deref(&self) -> &T {
        &self.0
    }
}

impl<T: Release> Owned<T> {
    /// The pointer a library call that fills or updates the struct takes. There is
    /// deliberately no `DerefMut`: a caller could overwrite a pointer field the library
    /// owns, and the release on drop would then leak it or free what is not the library's.
    pub(crate) fn as_mut_ptr(&mut self) -> *mut T {
        &mut self.0
    }

    /// Mutable access to the fields, for the one thing a caller sets itself: the views a
    /// config takes from caller memory (`bind_addr`, `alpns`, the numbers), which the library
    /// copies at `aster_node_start`.
    ///
    /// # Safety
    /// Do not overwrite a field the library filled and owns (a storage pointer behind
    /// `aster_config_init`'s result, a byte field a call returned): `Drop` would then leak
    /// what was there or release what is not the library's. Views set here must outlive the
    /// call that reads them.
    pub(crate) unsafe fn fields_mut(&mut self) -> &mut T {
        &mut self.0
    }
}

impl<T: Release> Drop for Owned<T> {
    fn drop(&mut self) {
        self.0.release();
    }
}
