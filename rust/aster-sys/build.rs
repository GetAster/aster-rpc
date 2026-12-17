//! Finds the prebuilt Aster library and links it dynamically.
//!
//! `ASTER_LIBRARY_DIR` names a directory holding the library (and on Windows
//! its import library); otherwise the archive pinned in `release.rs` is
//! downloaded and checked against its pinned SHA-256 before anything links.
//! With the `external-link` feature nothing is linked or downloaded: another
//! package in the build links a composed library that exports the C ABI.

use std::path::PathBuf;

// Shared with tests/fetch.rs, which uses parts the build script does not.
#[allow(dead_code)]
#[path = "fetch.rs"]
mod fetch;
#[path = "release.rs"]
mod release;

use sha2::{Digest, Sha256};

fn sha256(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

fn fail(error: fetch::FetchError) -> ! {
    println!("cargo::error={error}");
    std::process::exit(1)
}

/// A path without Windows' verbatim `\\?\` prefix, which linkers and the
/// `DEP_*` consumers' build scripts do not all accept.
fn plain(path: PathBuf) -> PathBuf {
    let text = path.to_string_lossy();
    if let Some(rest) = text.strip_prefix(r"\\?\UNC\") {
        PathBuf::from(format!(r"\\{rest}"))
    } else if let Some(rest) = text.strip_prefix(r"\\?\") {
        PathBuf::from(rest)
    } else {
        path
    }
}

fn main() {
    // Set when the build links the library; this package's tests need it and
    // compile out without it (a workspace-wide `cargo test` has no library).
    println!("cargo::rustc-check-cfg=cfg(aster_sys_linked)");
    println!("cargo:rerun-if-env-changed=ASTER_LIBRARY_DIR");
    println!("cargo:rerun-if-changed=release.rs");
    println!("cargo:rerun-if-changed=fetch.rs");
    // `external-link`: another package links the one native library (a composed artifact).
    // Nothing is linked or downloaded here, so this crate's own tests compile out, and
    // dependents see DEP_ASTER_TRANSPORT_FFI_EXTERNAL_LINK instead of a LIB_DIR.
    if std::env::var_os("CARGO_FEATURE_EXTERNAL_LINK").is_some() {
        if std::env::var_os("ASTER_LIBRARY_DIR").is_some() {
            println!(
                "cargo:warning=aster-sys: the external-link feature is on, so ASTER_LIBRARY_DIR \
                 is ignored: the composed library's package links the native library"
            );
        }
        println!("cargo:external_link=1");
        return;
    }
    // docs.rs builds without network access and links nothing.
    if std::env::var_os("DOCS_RS").is_some() {
        return;
    }
    let target = std::env::var("TARGET").unwrap();
    let files = fetch::target_files(&target);
    let dir = match std::env::var_os("ASTER_LIBRARY_DIR") {
        Some(dir) => {
            let dir = PathBuf::from(dir);
            if let Err(error) = fetch::check_dir(&dir, &files) {
                fail(error)
            }
            dir
        }
        None => {
            let pinned = release::RELEASE.and_then(|release| {
                release::ARCHIVES
                    .iter()
                    .find(|(t, _, _)| *t == target)
                    .map(|(_, archive, sha)| (release, *archive, *sha))
            });
            let Some((release, archive, sha)) = pinned else {
                // In Aster's own checkout, workspace-wide check and clippy
                // runs compile this crate without linking; anything that
                // links needs ASTER_LIBRARY_DIR. A published crate has no
                // ../ffi and fails here instead.
                let manifest = PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").unwrap());
                if manifest.join("../ffi/Cargo.toml").is_file() {
                    println!(
                        "cargo:warning=aster-sys links nothing: set ASTER_LIBRARY_DIR to a built \
                         Aster library (target/<profile>) to link and run it"
                    );
                    return;
                }
                fail(fetch::FetchError::NotPinned { target })
            };
            let out = PathBuf::from(std::env::var("OUT_DIR").unwrap());
            fetch::fetch(
                release::BASE_URL,
                release,
                archive,
                sha,
                &files,
                &out,
                sha256,
            )
            .unwrap_or_else(|error| fail(error))
        }
    };
    let dir = plain(dir.canonicalize().unwrap_or(dir));
    println!("cargo::rustc-cfg=aster_sys_linked");
    println!("cargo:rustc-link-search=native={}", dir.display());
    println!("cargo:rustc-link-lib=dylib={}", files.link_name);
    // Dependents read this as DEP_ASTER_TRANSPORT_FFI_LIB_DIR to set their
    // own rpath or copy the library next to their binaries.
    println!("cargo:lib_dir={}", dir.display());
    // This package's own tests and examples find the library at run time.
    if !target.contains("windows") {
        println!("cargo:rustc-link-arg=-Wl,-rpath,{}", dir.display());
    }
}
