//! Status mapping and the error trailer.

use crate::abi::core::{Error, Retry, Status};
use crate::abi::generated::{canonical_json, contract_id};
use crate::abi::manual::{abi_version, last_error_message, native_version, status_name};

/// `NotFound` -> `ASTER_STATUS_NOT_FOUND`.
fn header_name(status: Status) -> String {
    let debug = format!("{status:?}");
    let mut name = String::from("ASTER_STATUS_");
    for (i, c) in debug.chars().enumerate() {
        if c.is_uppercase() && i > 0 {
            name.push('_');
        }
        name.push(c.to_ascii_uppercase());
    }
    name
}

#[test]
fn the_status_table_is_the_librarys_own() {
    for raw in 1..=21 {
        let status = Status::from_raw(raw);
        assert!(!matches!(status, Status::Other(_)), "{raw}");
        assert_eq!(header_name(status), status_name(raw), "status {raw}");
        assert_eq!(status.name(), status_name(raw), "status {raw}");
    }
    assert_eq!(Status::from_raw(22), Status::Other(22));
    assert_eq!(Status::from_raw(-3), Status::Other(-3));
    assert_eq!(status_name(22), "ASTER_STATUS_UNKNOWN");
    // The library passed the check in this process, so it names a status this crate does not know.
    crate::abi::core::ready().unwrap();
    assert_eq!(Status::Other(22).name(), "ASTER_STATUS_UNKNOWN");
}

#[test]
fn only_the_documented_pending_states_are_retryable() {
    let retry: Vec<(i32, Option<Retry>)> = (1..=21)
        .map(|raw| (raw, Status::from_raw(raw).retry()))
        .collect();
    let retryable: Vec<i32> = retry
        .iter()
        .filter(|(_, r)| r.is_some())
        .map(|(raw, _)| *raw)
        .collect();
    // QUEUE_FULL 4, BUFFER_TOO_SMALL 5, OPERATION_LIMIT 18, UNAVAILABLE 19, CONTENT_PENDING 20.
    assert_eq!(retryable, [4, 5, 18, 19, 20]);
    assert_eq!(Status::Unavailable.retry(), Some(Retry::Later));
    assert_eq!(Status::ContentPending.retry(), Some(Retry::WhenReady));
    // Not enrolled is a refusal, never a pending state.
    assert_eq!(Status::Unauthenticated.retry(), None);
    assert_eq!(Status::PermissionDenied.retry(), None);
}

#[test]
fn a_failing_call_carries_the_librarys_message_for_that_thread() {
    // The pure functions report a failure as INTERNAL with the reason in the message
    // (`ffi/src/lib.rs` `aster_contract_id`: `set_last_error`).
    let error = contract_id(b"not json").unwrap_err();
    assert_eq!(error.status, Status::Internal);
    assert_eq!(error.raw, 7);
    assert!(
        !error.message.is_empty(),
        "the error trailer was not read: {error:?}"
    );
    assert!(
        error.to_string().contains("ASTER_STATUS_INTERNAL"),
        "{error}"
    );
    // The text is the calling thread's: another thread sees its own.
    let other = std::thread::spawn(last_error_message).join().unwrap();
    assert_ne!(other, error.message);
}

#[test]
fn an_error_this_crate_raises_is_an_invalid_argument() {
    let error = Error::invalid("too long");
    assert_eq!(error.status, Status::InvalidArgument);
    assert_eq!(error.message, "too long");
}

#[test]
fn the_loaded_library_is_the_abi_these_bindings_expect() {
    assert_eq!(abi_version() >> 16, aster_sys::ASTER_ABI_VERSION_MAJOR);
    assert!(((abi_version() >> 8) & 0xff) >= aster_sys::ASTER_ABI_VERSION_MINOR);
    assert!(!native_version().is_empty());
    assert!(canonical_json(br#"{"b":1,"a":2}"#).is_ok());
}
