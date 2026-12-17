//! RPC status codes and the envelope's trailer.
//!
//! The trailer's bytes are encoded and decoded by the
//! library (`aster_rpc_status_encode` / `_decode`), so the envelope format has one
//! implementation. `status_to_error` and [`status_from_error`] map a trailer to the
//! [`Error`] a caller sees and back.

use aster_sys as sys;

use crate::abi::core::Owned;
use crate::abi::generated::{rpc_status_decode, rpc_status_encode};
use crate::error::{Error, Result};

/// RPC status codes. 0-16 follow gRPC; 100+ are application or
/// Aster-native.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(i32)]
pub enum StatusCode {
    Ok = 0,
    Cancelled = 1,
    Unknown = 2,
    InvalidArgument = 3,
    DeadlineExceeded = 4,
    NotFound = 5,
    AlreadyExists = 6,
    PermissionDenied = 7,
    ResourceExhausted = 8,
    FailedPrecondition = 9,
    Aborted = 10,
    OutOfRange = 11,
    Unimplemented = 12,
    Internal = 13,
    Unavailable = 14,
    DataLoss = 15,
    Unauthenticated = 16,
    /// Wire payload doesn't match the published contract (Aster-native).
    ContractViolation = 101,
}

impl StatusCode {
    /// The on-the-wire `i32` value.
    pub fn as_i32(self) -> i32 {
        self as i32
    }

    /// Map a wire code back; unrecognised codes map to [`StatusCode::Unknown`].
    pub fn from_i32(code: i32) -> StatusCode {
        use StatusCode::*;
        match code {
            0 => Ok,
            1 => Cancelled,
            2 => Unknown,
            3 => InvalidArgument,
            4 => DeadlineExceeded,
            5 => NotFound,
            6 => AlreadyExists,
            7 => PermissionDenied,
            8 => ResourceExhausted,
            9 => FailedPrecondition,
            10 => Aborted,
            11 => OutOfRange,
            12 => Unimplemented,
            13 => Internal,
            14 => Unavailable,
            15 => DataLoss,
            16 => Unauthenticated,
            101 => ContractViolation,
            _ => Unknown,
        }
    }
}

impl std::fmt::Display for StatusCode {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.as_i32())
    }
}

/// Trailing status frame (`FLAG_TRAILER`).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct RpcStatus {
    pub code: i32,
    pub message: String,
    pub detail_keys: Vec<String>,
    pub detail_values: Vec<String>,
}

impl RpcStatus {
    /// A success status (`OK`, empty message).
    pub fn ok() -> Self {
        RpcStatus::default()
    }

    /// An error status with `code` and a human-readable `message`.
    pub fn error(code: StatusCode, message: impl Into<String>) -> Self {
        RpcStatus {
            code: code.as_i32(),
            message: message.into(),
            detail_keys: Vec::new(),
            detail_values: Vec::new(),
        }
    }

    /// A server refusal issued before dispatch; safe to retry on another node.
    pub fn not_dispatched(code: StatusCode, message: impl Into<String>) -> Self {
        let mut status = Self::error(code, message);
        status
            .detail_keys
            .push(crate::error::NOT_DISPATCHED_DETAIL_KEY.into());
        status.detail_values.push("true".into());
        status
    }

    /// The code as a [`StatusCode`].
    pub fn status_code(&self) -> StatusCode {
        StatusCode::from_i32(self.code)
    }

    /// Whether the status is `OK`.
    pub fn is_ok(&self) -> bool {
        self.code == 0
    }

    /// The trailer's AEv1 bytes, encoded by the library.
    pub(crate) fn encode(&self) -> Result<Vec<u8>> {
        let keys: Vec<&[u8]> = self.detail_keys.iter().map(|k| k.as_bytes()).collect();
        let values: Vec<&[u8]> = self.detail_values.iter().map(|v| v.as_bytes()).collect();
        let (_key_views, key_list) = crate::abi::core::bytes_list_of(&keys);
        let (_value_views, value_list) = crate::abi::core::bytes_list_of(&values);
        let raw = sys::aster_rpc_status_t {
            struct_size: std::mem::size_of::<sys::aster_rpc_status_t>() as u32,
            code: self.code,
            message: crate::abi::core::bytes_of(self.message.as_bytes()),
            detail_keys: key_list,
            detail_values: value_list,
            storage: std::ptr::null_mut(),
        };
        rpc_status_encode(&raw).map_err(Error::from)
    }

    /// Decode the AEv1 bytes of a trailer with the library.
    pub(crate) fn decode(bytes: &[u8]) -> Result<RpcStatus> {
        let raw: Owned<sys::aster_rpc_status_t> = rpc_status_decode(bytes).map_err(Error::from)?;
        let text = |b: &[u8]| String::from_utf8_lossy(b).into_owned();
        let list = |list: sys::aster_bytes_list_t| -> Vec<String> {
            if list.items.is_null() || list.len == 0 {
                return Vec::new();
            }
            // SAFETY: the library points `items` at `len` views into its decode storage, which
            // lives until `raw` is released at the end of this function.
            unsafe { std::slice::from_raw_parts(list.items, list.len) }
                .iter()
                .map(|view| {
                    if view.ptr.is_null() || view.len == 0 {
                        String::new()
                    } else {
                        // SAFETY: as above; each view is `len` readable bytes.
                        text(unsafe { std::slice::from_raw_parts(view.ptr, view.len) })
                    }
                })
                .collect()
        };
        Ok(RpcStatus {
            code: raw.code,
            message: text(raw.bytes(|s| s.message)),
            detail_keys: list(raw.detail_keys),
            detail_values: list(raw.detail_values),
        })
    }
}

/// Convert a non-OK [`RpcStatus`] into an [`Error::Rpc`], zipping detail key/value pairs.
pub(crate) fn status_to_error(status: RpcStatus) -> Error {
    let details = status
        .detail_keys
        .into_iter()
        .zip(status.detail_values)
        .collect();
    Error::Rpc {
        code: status.code,
        message: status.message,
        details,
    }
}

/// Build an [`RpcStatus`] from an [`Error`] returned by a handler: an `Error::Rpc` keeps its
/// code, message and details; anything else maps to `INTERNAL`. Used by
/// `#[aster::service]`-generated dispatchers.
pub fn status_from_error(e: &Error) -> RpcStatus {
    match e {
        Error::Rpc {
            code,
            message,
            details,
        } => RpcStatus {
            code: *code,
            message: message.clone(),
            detail_keys: details.iter().map(|(k, _)| k.clone()).collect(),
            detail_values: details.iter().map(|(_, v)| v.clone()).collect(),
        },
        other => RpcStatus::error(StatusCode::Internal, other.to_string()),
    }
}

#[cfg(all(test, aster_sdk_linked))]
mod tests {
    use super::*;

    #[test]
    fn a_trailer_round_trips_through_the_library() {
        let status = RpcStatus {
            code: 5,
            message: "not found".into(),
            detail_keys: vec![
                "resource".into(),
                crate::error::NOT_DISPATCHED_DETAIL_KEY.into(),
            ],
            detail_values: vec!["task/9".into(), "true".into()],
        };
        let bytes = status.encode().expect("encode");
        assert_eq!(RpcStatus::decode(&bytes).expect("decode"), status);
        // The native facade's golden bytes (`aster/src/rpc/codec.rs`, `golden_bytes`, also the
        // cross-binding vector in `conformance/vectors/envelope.json`).
        let native = RpcStatus {
            code: 5,
            message: "not found".into(),
            detail_keys: vec!["resource".into()],
            detail_values: vec!["task/9".into()],
        };
        let hex: String = native
            .encode()
            .unwrap()
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect();
        assert_eq!(
            hex,
            "a3010a266e6f7420666f756e64010c227265736f75726365010c1a7461736b2f39"
        );
        let ok = RpcStatus::ok();
        assert_eq!(RpcStatus::decode(&ok.encode().unwrap()).unwrap(), ok);
    }

    #[test]
    fn handler_errors_keep_their_code_and_details() {
        let rpc = Error::Rpc {
            code: 8,
            message: "busy".into(),
            details: vec![("k".into(), "v".into())],
        };
        let s = status_from_error(&rpc);
        assert_eq!((s.code, s.message.as_str()), (8, "busy"));
        assert_eq!(s.detail_keys, ["k"]);
        let other = status_from_error(&Error::InvalidArgument("x".into()));
        assert_eq!(other.status_code(), StatusCode::Internal);
        assert!(status_to_error(s).to_string().contains("busy"));
    }
}
