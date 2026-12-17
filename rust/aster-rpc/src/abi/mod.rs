//! The handle layer: one RAII type per library handle and one safe function per
//! header function, generated from `ffi/aster_ffi.h` and
//! `ffi/abi-annotations.toml` by `aster-sdk/generate.py`; the functions the
//! annotations mark `hand` are in `manual.rs`. Nothing above this layer calls the
//! library directly.

pub(crate) mod core;
#[rustfmt::skip]
pub(crate) mod generated;
pub(crate) mod manual;

#[cfg(all(test, aster_sdk_linked))]
mod tests;
