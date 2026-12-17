//! Lets this package's own tests and examples find the Aster shared library.
//!
//! `aster-sys` links the library and exports its directory as
//! `DEP_ASTER_TRANSPORT_FFI_LIB_DIR`. Cargo applies link arguments only to the
//! package that emits them, so a consumer's own build script does the same
//! (README.md gives the consumer's build script).

fn main() {
    // Set when `aster-sys` linked a library; the tests that call it compile out
    // without one (a workspace-wide `cargo test` in Aster's checkout has none).
    println!("cargo::rustc-check-cfg=cfg(aster_sdk_linked)");
    // The composition test needs a library built with the `catalog-fixture` feature (a stand-in
    // for the composed Portal catalog); set when the test library is such a build.
    println!("cargo::rustc-check-cfg=cfg(aster_sdk_catalog_fixture)");
    println!("cargo:rerun-if-env-changed=ASTER_SDK_CATALOG_FIXTURE");
    println!("cargo:rerun-if-env-changed=DEP_ASTER_TRANSPORT_FFI_LIB_DIR");
    println!("cargo:rerun-if-env-changed=ASTER_SDK_REQUIRE_LIBRARY");
    println!("cargo:rerun-if-env-changed=DEP_ASTER_TRANSPORT_FFI_EXTERNAL_LINK");
    let Ok(dir) = std::env::var("DEP_ASTER_TRANSPORT_FFI_LIB_DIR") else {
        // CI sets ASTER_SDK_REQUIRE_LIBRARY: a build that links no library would compile every
        // SDK tests out and pass with "0 passed", so it fails instead.
        if std::env::var_os("ASTER_SDK_REQUIRE_LIBRARY").is_some() {
            if std::env::var_os("DEP_ASTER_TRANSPORT_FFI_EXTERNAL_LINK").is_some() {
                panic!("ASTER_SDK_REQUIRE_LIBRARY is set but the external-link feature is on: another package links the library, so this package's own tests cannot");
            }
            panic!("ASTER_SDK_REQUIRE_LIBRARY is set but aster-sys linked no library (is ASTER_LIBRARY_DIR set?)");
        }
        return;
    };
    println!("cargo::rustc-cfg=aster_sdk_linked");
    if std::env::var_os("ASTER_SDK_CATALOG_FIXTURE").is_some() {
        println!("cargo::rustc-cfg=aster_sdk_catalog_fixture");
    }
    // Windows has no rpath: the DLL must be on PATH or beside the executable.
    if !std::env::var("TARGET").unwrap().contains("windows") {
        println!("cargo:rustc-link-arg=-Wl,-rpath,{dir}");
    }
}
