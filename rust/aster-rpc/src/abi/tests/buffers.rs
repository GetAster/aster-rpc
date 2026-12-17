//! Every buffer the library returns is copied and released by its paired function.

use crate::abi::core::{grow_buffer, grow_buffer_inout, Status};
use crate::abi::generated::{
    blake3_hex, canonical_json, config_connect, config_set_connect, secret_key_generate,
};

use super::support::owned_config;

#[test]
fn an_inout_buffer_grows_to_the_size_the_library_reports() {
    // 600 bytes of canonical JSON do not fit the 256-byte first buffer.
    let big = format!(r#"{{"k":"{}"}}"#, "x".repeat(600));
    let out = canonical_json(big.as_bytes()).expect("grown");
    assert_eq!(out, big.as_bytes());
    // A short one fits at once and is truncated to its length.
    assert_eq!(
        canonical_json(br#"{"b":1,"a":2}"#).unwrap(),
        br#"{"a":2,"b":1}"#
    );
}

#[test]
fn the_buffer_helpers_retry_once_and_surface_other_statuses() {
    // BUFFER_TOO_SMALL reporting a bigger size: retried with it.
    let mut calls = 0;
    let out = grow_buffer(|ptr, cap, len| {
        calls += 1;
        if cap < 1000 {
            // SAFETY: `len` is writable.
            unsafe { *len = 1000 };
            return 5;
        }
        // SAFETY: `ptr` is writable for `cap >= 1000` bytes and `len` is writable.
        unsafe {
            std::ptr::write_bytes(ptr, 7, 1000);
            *len = 1000;
        }
        0
    })
    .unwrap();
    assert_eq!((calls, out.len(), out[999]), (2, 1000, 7));
    // A library that keeps reporting too small is an error, not a loop.
    let error = grow_buffer_inout(|_, len| {
        // SAFETY: `len` is writable.
        unsafe { *len = 99_999 };
        5
    })
    .unwrap_err();
    assert_eq!(error.status, Status::BufferTooSmall);
    // Any other status is the call's own.
    let error = grow_buffer(|_, _, _| 2).unwrap_err();
    assert_eq!(error.status, Status::NotFound);
}

#[test]
fn a_hash_is_exact_and_a_key_is_fresh() {
    // BLAKE3 of the empty input.
    assert_eq!(
        blake3_hex(b"").unwrap(),
        b"af1349b9f5f9a1a6a0404dea36dcc9499bcb25c9adc112b7cc9a93cae41f3262"
    );
    let (a, b) = (
        secret_key_generate().unwrap(),
        secret_key_generate().unwrap(),
    );
    assert_eq!((a.len(), b.len()), (32, 32));
    assert_ne!(a, b);
}

#[test]
fn a_library_owned_string_is_copied_and_released() {
    let mut config = owned_config();
    let json = br#"{"endpoint_addrs":["aster1x"],"retry":{"max_attempts":4}}"#;
    config_set_connect(&mut config, json).expect("set");
    // `aster_config_connect` returns an owned `aster_bytes_t`: copied, then released.
    let back = config_connect(&config).expect("get");
    let back: String = String::from_utf8(back).unwrap();
    assert!(
        back.contains("aster1x") && back.contains("max_attempts"),
        "{back}"
    );
    // A key the library does not know is refused with its reason.
    let error = config_set_connect(&mut config, br#"{"nope":1}"#).unwrap_err();
    assert_eq!(error.status, Status::InvalidArgument);
    assert!(!error.message.is_empty());
    // The first setting is still there after the refused one.
    assert!(String::from_utf8(config_connect(&config).unwrap())
        .unwrap()
        .contains("aster1x"));
}
