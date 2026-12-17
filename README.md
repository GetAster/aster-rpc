# Aster RPC

Define a service in one process and call it from another, even when the two run on different machines or use different languages. The [first service walkthrough](https://sdk.getaster.now/docs/quickstart/python/) shows how to start a service, pass its address to a client and get a reply.

## Try it

Pick a language and follow the setup guide for your platform. The examples use preview packages. Keep the binding and its native library at the versions in the guide.

| Language | Setup | Example |
| --- | --- | --- |
| Rust | [Cargo](https://sdk.getaster.now/docs/quickstart/rust/) | [Hello service](examples/hello-rust) |
| Python | [Python environment](https://sdk.getaster.now/docs/quickstart/python/) | [Hello service](examples/hello-python) |
| TypeScript | [Node.js and TypeScript](https://sdk.getaster.now/docs/quickstart/python/) | [Hello service](examples/hello-typescript) |
| Go | [Go, cgo and the native library](https://sdk.getaster.now/docs/quickstart/go/) | [Hello service](examples/hello-go) |
| Java | [Maven](https://sdk.getaster.now/docs/quickstart/java/) | [Hello service](examples/hello-jvm) |
| .NET | [NuGet](https://sdk.getaster.now/docs/quickstart/dotnet/) | [Hello service](examples/hello-dotnet) |

For a longer example, run [Mission Control](examples/python/mission_control). The client checks that two sessions on one connection keep their state separate. The example simulates commands and runs without enrolment. Use it in a test environment.

## What's here

This repository contains the [Rust SDK](rust), [Go](bindings/go) and [Python](bindings/python/aster) bindings, the [C header](ffi/aster_ffi.h) and the [JavaScript and type declarations](bindings/typescript/packages) distributed for TypeScript. Java and .NET have sample projects and release notes. The setup guides use published packages so you can run the examples without building the engine.

The SDK code here is licensed under [Apache 2.0](LICENSE). The Aster RPC engine is distributed as a compiled library. Its implementation stays private.

[Report an SDK issue](https://github.com/GetAster/aster-rpc/issues) with your platform, package versions and a minimal example. Remove credentials and private addresses before posting.
