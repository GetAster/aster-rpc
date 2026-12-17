//! Raw bindings to the Aster C ABI (`aster_ffi.h`), linked against the
//! prebuilt shared library `aster_transport_ffi`.
//!
//! Everything here is generated from the header except [`verify`], which a
//! caller runs once before any other call: it refuses a library whose ABI
//! version or struct layouts differ from the ones these bindings were
//! generated with. The safe crate (`aster-rpc`) calls it for you.
//!
//! The crate's version is the ABI version it was generated for
//! (`MAJOR.MINOR`); its patch is the number of the library release it pins
//! (`9.34.2431` pins release `0.3.2431`).

#![allow(non_camel_case_types, non_snake_case, non_upper_case_globals)]

mod bindings {
    #![allow(missing_docs, rustdoc::all, unnecessary_transmutes, clippy::all)]
    include!("bindings.rs");
}
pub use bindings::*;

mod check;
pub use check::{check_layouts, check_version, verify, AbiError};
