# aster-sys

Raw Rust bindings to the Aster C ABI (`aster_ffi.h`), linked dynamically
against the prebuilt Aster library `aster_transport_ffi`. Most code should use
the safe crate, `aster-rpc`, instead.

## Linking

The build script downloads the library release pinned in `release.rs` from
`downloads.getaster.now` and verifies its SHA-256 before linking. A release
pinned by a published `aster-sys` stays served; offline, set
`ASTER_LIBRARY_DIR` to a directory holding the library (`libaster_transport_ffi.so`,
`libaster_transport_ffi.dylib`, or on Windows `aster_transport_ffi.dll` with its
import library `aster_transport_ffi.dll.lib`).

Supported targets: `x86_64-unknown-linux-gnu`, `aarch64-unknown-linux-gnu`,
`aarch64-apple-darwin`, `x86_64-pc-windows-msvc`.

The library is loaded at run time, so ship it beside your binary. The build
script exports its directory as `DEP_ASTER_TRANSPORT_FFI_LIB_DIR` for a
dependent build script that sets an rpath or copies the library; `aster-rpc`'s
README gives one that finds the library beside the executable once deployed
and in that directory during development.

### A composed library: the `external-link` feature

A library composed into the same artifact (for example Portal transfer's
static composite, which contains the Aster C ABI) links the one native
library itself. Enable `external-link` on this crate (or on `aster-rpc`) and
this build script links nothing, downloads nothing and ignores
`ASTER_LIBRARY_DIR`; it exports `DEP_ASTER_TRANSPORT_FFI_EXTERNAL_LINK=1`
instead of a library directory. The composed library's package must provide
every symbol these bindings use: a missing one fails the link. Exactly one
package may provide them, because two native libraries carrying the C ABI
would mean two runtime registries in one process. `aster_sys::verify()` still
checks the ABI version and layouts of whatever library was linked.

## Start-up check

Call `aster_sys::verify()` once, before any other call. It refuses a library
with another ABI major, an older ABI minor, or any struct layout different
from the ones these bindings were generated with (`aster_abi_layouts`).
A struct that opens with a `struct_size` field may be larger in a newer
minor (its known fields must keep their offsets and sizes); every other
struct must match exactly. A library older than ABI 9.19 has no
`aster_abi_layouts`, which this crate links directly, so the dynamic loader
refuses it before `verify()` can run.

## Versions

`MAJOR.MINOR` is the C ABI version the bindings were generated for; the patch
is the number of the library release it pins (`9.34.2424` pins release
`0.3.2424`), so each pinned release is its own crate version.

## Maintaining

- `generate.py` regenerates `src/bindings.rs` and `src/layouts.rs` from the
  header with bindgen 0.72.1; `generate.py --check` fails if they are stale.
- `pin-release.py <version> <FFI-SHA256SUMS> <FFI-RECEIPT.json>` pins a release, refusing one built for another ABI.

Licensed under Apache-2.0. The Aster library itself is distributed in binary
form under Apache-2.0; its source is not published.
