# aster-rpc

The Rust SDK for [Aster](https://getaster.now): peer-to-peer RPC over QUIC with
typed services, streaming, sessions and credential-based access control. It is
a safe layer over the prebuilt Aster library, which `aster-sys` downloads and
links. **Preview:** the API can change between releases; pin an exact version.

## Install

```toml
[dependencies]
aster = { package = "aster-rpc", version = "=0.3.2575" }
aster-sys = "=9.38.2575"
fory-core = "=1.7.8"
fory-derive = "=1.7.8"
tokio = { version = "1", features = ["macros", "rt-multi-thread"] }
```

The library name is `aster`, so code writes `use aster::...`, and the
`#[aster::service]` and `#[derive(aster::AsterType)]` macros find it.

Your program loads the Aster library when it starts, so it needs to know where
the library is. Add this build script next to your `Cargo.toml`:

```rust,no_run
// build.rs
fn main() {
    let target = std::env::var("TARGET").unwrap();
    // Windows finds the DLL beside the executable, or on PATH.
    if target.contains("windows") {
        return;
    }
    // A deployed program: the library in the executable's own directory.
    let beside = if target.contains("apple") { "@executable_path" } else { "$ORIGIN" };
    println!("cargo:rustc-link-arg=-Wl,-rpath,{beside}");
    // During development: the copy aster-sys downloaded for this build.
    if let Ok(dir) = std::env::var("DEP_ASTER_TRANSPORT_FFI_LIB_DIR") {
        println!("cargo:rustc-link-arg=-Wl,-rpath,{dir}");
    }
}
```

Cargo passes `DEP_ASTER_TRANSPORT_FFI_LIB_DIR` only to packages that depend on
`aster-sys` directly, which is why it is listed above.

## Quickstart

A server and a client in one program. `cargo run` prints `Hello, Rust!`.
`AsterServer` serves the `Echo` service and `AsterClient` connects to its address; the client
is also where a node presents its credential once the server requires enrollment.

```rust,no_run
use aster::rpc::{AsterClient, AsterServer};
use fory_derive::ForyStruct;

#[derive(ForyStruct, aster::AsterType, Debug, Default, Clone)]
#[aster(wire = "hello/Request")]
struct Request {
    name: String,
}

#[derive(ForyStruct, aster::AsterType, Debug, Default, Clone)]
#[aster(wire = "hello/Response")]
struct Response {
    message: String,
}

#[aster::service(name = "Echo", version = 1)]
trait Echo {
    async fn hello(&self, request: Request) -> aster::Result<Response>;
}

struct EchoImpl;

#[aster::rpc::async_trait]
impl Echo for EchoImpl {
    async fn hello(&self, request: Request) -> aster::Result<Response> {
        Ok(Response { message: format!("Hello, {}!", request.name) })
    }
}

#[tokio::main]
async fn main() -> aster::Result<()> {
    let server = AsterServer::builder()
        .service(EchoServer::new(EchoImpl))
        .start()
        .await?;
    let client = AsterClient::builder()
        .address(server.address()?)
        .connect()
        .await?;

    let echo = EchoClient::new(&client);
    let response = echo.hello(Request { name: "Rust".into() }).await?;
    println!("{}", response.message);

    client.close().await;
    server.shutdown().await;
    Ok(())
}
```

## Deploying

Ship the Aster library in the same directory as your executable:
`libaster_transport_ffi.so` on Linux, `libaster_transport_ffi.dylib` on macOS,
`aster_transport_ffi.dll` on Windows. With the build script above, the
executable looks there first, and it no longer needs the Cargo build directory.

Take the library from the directory a build script sees as
`DEP_ASTER_TRANSPORT_FFI_LIB_DIR`, or download the same release from
`https://downloads.getaster.now/aster-ffi/0.3.2575/`: one archive per target
(`libaster_transport_ffi-linux-x64.tar.gz`, `-linux-arm64`, `-osx-arm64`,
`-win-x64`), with their SHA-256 sums in `FFI-SHA256SUMS`.

To build against a library you already have (offline, or a local build), set
`ASTER_LIBRARY_DIR` to its directory; `aster-sys` then downloads nothing.

Supported targets: `x86_64-unknown-linux-gnu`, `aarch64-unknown-linux-gnu`,
`aarch64-apple-darwin`, `x86_64-pc-windows-msvc`.

## What the crate guarantees

The [`guarantees`](https://docs.rs/aster-rpc/0.3.2575/aster/guarantees/index.html)
page states what you can rely on: when objects are released and what closing
them does, which calls wait and on which threads, what each error means and
which are worth retrying, and how the crate checks the library it loads.

## License

Apache-2.0. The Aster library itself is distributed in binary form under
Apache-2.0; its source is not published.
