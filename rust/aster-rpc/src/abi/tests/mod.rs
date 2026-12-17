//! The handle layer against the real Aster library (`ASTER_LIBRARY_DIR`).
//!
//! These tests carry the behaviours `bindings/rust` (aster-cabi) tests of its
//! handle wrappers: a loopback server and client, a call answered and abandoned,
//! a drain, a read blocked when the server is destroyed, a document write and
//! read, and what each wrapper must release. They use a small test-only reactor;
//! the SDK's own async bridge comes later.

mod buffers;
mod calls;
mod errors;
mod lifecycle;
mod support;
