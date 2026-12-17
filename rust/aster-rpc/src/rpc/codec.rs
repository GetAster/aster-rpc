//! RPC codec: the envelope types a call carries, and the payload Fory runtime.
//!
//! The envelope's byte format (AEv1) is written and read by the library:
//! the SDK builds the call's header from [`StreamHeader`] fields the C ABI takes as call
//! options, and turns a trailer's bytes into an [`RpcStatus`] with `aster_rpc_status_decode`
//! ([`RpcStatus`]). Payloads remain Apache Fory XLANG, built here with the cross-binding
//! standard options (xlang on, compatible on, reference tracking off).

use std::time::Duration;

pub use super::status::{RpcStatus, StatusCode};
pub use fory_core::Fory;

/// How a payload is serialized. The values are the wire's `i8`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[repr(i8)]
pub enum SerializationMode {
    Xlang = 0,
    Native = 1,
    Row = 2,
}

impl SerializationMode {
    /// The on-the-wire `i8` value.
    pub fn as_i8(self) -> i8 {
        self as i8
    }
}

/// The header a call opens with. A generated client builds one per call; the library frames
/// it (`aster_call_options_t`).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct StreamHeader {
    pub service: String,
    pub method: String,
    pub version: i32,
    pub call_id: i32,
    /// Relative seconds; `0` = no deadline.
    pub deadline: i16,
    /// XLANG=0, NATIVE=1, ROW=2.
    pub serialization_mode: i8,
    pub metadata_keys: Vec<String>,
    pub metadata_values: Vec<String>,
    /// `0` = stateless shared-pool stream; non-zero = session-bound.
    pub session_id: i32,
}

/// Build a fresh `Fory` runtime configured for Aster *payloads*. A service registers its own
/// `#[derive(ForyStruct)]` contract types into the returned runtime (`register_by_name`) and
/// then calls `serialize`/`deserialize`.
///
/// Never call this per message or request: build once behind a `OnceLock`. The generated
/// clients and servers do.
pub fn new_payload_fory() -> Fory {
    Fory::builder()
        .xlang(true)
        .compatible(true)
        .track_ref(false)
        .build()
}

/// Encode a caller's time budget as `StreamHeader.deadline`: whole seconds, rounded **up** and
/// clamped to `i16::MAX`. Rounding up keeps the server's deadline (which starts at receipt)
/// from firing before the caller's own. A zero budget stays 0, which means "no deadline".
pub fn deadline_header_secs(budget: Duration) -> i16 {
    let secs = budget.as_secs() + u64::from(budget.subsec_nanos() > 0);
    secs.min(i16::MAX as u64) as i16
}

/// Envelope encode/decode failure.
#[derive(Debug, thiserror::Error)]
pub enum CodecError {
    #[error("encode error: {0}")]
    Encode(String),
    #[error("decode error: {0}")]
    Decode(String),
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn deadline_header_secs_rounds_up_and_clamps() {
        assert_eq!(deadline_header_secs(Duration::ZERO), 0);
        assert_eq!(deadline_header_secs(Duration::from_millis(1)), 1);
        assert_eq!(deadline_header_secs(Duration::from_millis(1500)), 2);
        assert_eq!(deadline_header_secs(Duration::from_secs(30)), 30);
        assert_eq!(deadline_header_secs(Duration::from_secs(1 << 40)), i16::MAX);
    }

    #[test]
    fn the_payload_runtime_has_the_cross_binding_options() {
        let f = new_payload_fory();
        assert!(f.is_xlang());
        assert!(f.is_compatible());
        assert!(!f.config().track_ref);
    }
}
