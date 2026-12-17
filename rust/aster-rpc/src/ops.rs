//! `aster::ops`: the health, readiness and metrics listener (`/healthz`, `/readyz`, `/metrics`).
//!
//! The listener is the library's (`aster_health_start`: an HTTP/1.1 server on a plain TCP port
//! beside the node); this module holds its handle. Its endpoint behaviour is the library's: `GET`/`HEAD` only (`405` with
//! `Allow: GET, HEAD` otherwise), `/healthz` is `200` while healthy and `503` after
//! [`set_healthy(false)`](HealthServer::set_healthy), `/readyz` is `200` once the ready flag is
//! set, the server is healthy and every named check passes (`503` otherwise), `/metrics` serves
//! the Prometheus text exposition (or `503` with no metrics pipeline), anything else `404`.
//!
//! A server built with [`AsterServerBuilder::health`](crate::rpc::AsterServerBuilder::health), or
//! whose configuration enables the listener (`[health]`, `ASTER_HEALTH_*`), has one attached: it
//! is ready once the server serves and not ready from the moment the server stops, and it goes
//! with the server.
//!
//! # Notes
//!
//! * `HealthConfig` has no `peer_label_cap`: the library takes the per-peer metric labels from
//!   the node's `[metrics]` settings ([`AsterConfig::metrics_peer_labels`](crate::AsterConfig))
//!   whatever the listener's own config says.
//! * The library sets the flags and checks and serves the endpoints, but returns no health
//!   state: read `/healthz` and `/readyz`. There is no way to serve the endpoints from a
//!   caller's own HTTP stack, and the audit check is the library's.
//! * [`ReadinessCheck::is_ok`] is what this handle (or another handle of the same name) last set;
//!   a library-side change (the built-in audit check) is not reflected.
//! * [`ReadinessCheck::set`] after the listener stopped does nothing.

use std::collections::HashMap;
use std::net::SocketAddr;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use aster_sys as sys;

use crate::abi::generated::Health;
use crate::bridge::pool::Spec;
use crate::error::{translate, Context, Error, Result};
use crate::node::Node;

/// The default bind host of the listener: localhost only.
pub const DEFAULT_HEALTH_HOST: &str = "127.0.0.1";

/// The `Content-Type` of `/metrics`: the Prometheus text exposition.
pub const PROMETHEUS_CONTENT_TYPE: &str = "text/plain; version=0.0.4; charset=utf-8";

/// Where the health server listens.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HealthConfig {
    /// Bind host (IP literal or resolvable name). Default `127.0.0.1`.
    pub host: String,
    /// TCP port. `0` binds an ephemeral port (read it back with [`HealthServer::addr`]). Note
    /// that in [`AsterConfig`](crate::AsterConfig) a `health_port` of `0` means *disabled* unless
    /// `health_enabled` is set.
    pub port: u16,
}

impl HealthConfig {
    /// A config for `host:port`.
    pub fn new(host: impl Into<String>, port: u16) -> Self {
        Self {
            host: host.into(),
            port,
        }
    }
}

impl Default for HealthConfig {
    fn default() -> Self {
        Self::new(DEFAULT_HEALTH_HOST, 0)
    }
}

/// A named readiness check from [`HealthServer::check`]. Cheap to clone; every clone (and every
/// later `check` with the same name) sets the same flag.
#[derive(Clone)]
pub struct ReadinessCheck {
    name: Arc<str>,
    ok: Arc<AtomicBool>,
    health: Arc<HealthInner>,
}

impl std::fmt::Debug for ReadinessCheck {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ReadinessCheck")
            .field("name", &self.name)
            .field("ok", &self.is_ok())
            .finish()
    }
}

impl ReadinessCheck {
    /// Pass (`true`) or fail (`false`) the check.
    pub fn set(&self, ok: bool) {
        self.ok.store(ok, Ordering::Relaxed);
        if let Some(health) = self.health.handle() {
            // A stopped listener has nothing to report to; the flag above is still this
            // handle's view.
            let _ = health.check_set(self.name.as_bytes(), ok);
        }
    }

    /// Whether the check last passed through this handle.
    pub fn is_ok(&self) -> bool {
        self.ok.load(Ordering::Relaxed)
    }

    /// The check's name, as `/readyz` reports it.
    pub fn name(&self) -> &str {
        &self.name
    }
}

struct HealthInner {
    /// `None` once stopped. The library's handle, released (stopped) on a plain thread.
    health: Mutex<Option<Arc<Health>>>,
    rt: Arc<crate::bridge::rt::Rt>,
    addr: SocketAddr,
    stopped: AtomicBool,
    checks: Mutex<HashMap<String, Arc<AtomicBool>>>,
}

impl HealthInner {
    fn handle(&self) -> Option<Arc<Health>> {
        self.health
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    /// Stop the listener (the port is free on return). Blocks: for a plain thread only.
    fn stop_blocking(&self) {
        self.stopped.store(true, Ordering::Release);
        let taken = self.health.lock().unwrap_or_else(|e| e.into_inner()).take();
        if let Some(health) = taken {
            // `stop` frees the library handle; the `Drop` that follows finds it gone.
            let _ = health.stop();
        }
    }
}

impl Drop for HealthInner {
    fn drop(&mut self) {
        let taken = self
            .health
            .get_mut()
            .unwrap_or_else(|e| e.into_inner())
            .take();
        if let Some(health) = taken {
            // The release blocks and is refused on a library thread: run it where blocking
            // releases run, whichever thread drops the last reference.
            crate::abi::core::offload(Box::new(move || drop(health)));
        }
    }
}

/// A running health/readiness/metrics HTTP listener. Cheap to clone.
///
/// Start one beside a node with [`start`](Self::start); a server started with a health
/// configuration owns one ([`AsterServer::health`](crate::rpc::AsterServer::health)). It stops
/// with [`shutdown`](Self::shutdown), or when the last handle is dropped.
#[derive(Clone)]
pub struct HealthServer {
    inner: Arc<HealthInner>,
}

impl std::fmt::Debug for HealthServer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("HealthServer")
            .field("addr", &self.inner.addr)
            .field("is_shut_down", &self.is_shut_down())
            .finish()
    }
}

impl HealthServer {
    /// Bind `config.host:config.port` and serve the ops endpoints for `node`. Port `0` binds an
    /// ephemeral port. The state starts healthy and not ready: call
    /// [`set_ready(true)`](Self::set_ready) once the process can take traffic (a server with a
    /// health configuration does it itself). A port that cannot be bound is
    /// [`Error::Connection`].
    pub async fn start(node: &Node, config: HealthConfig) -> Result<HealthServer> {
        let rt = node.inner.rt.clone();
        let owner = node.clone();
        let host = config.host.into_bytes();
        let port = config.port;
        let health = rt
            .blocking(Spec::io(0), Context::Connect, move || {
                let cfg = sys::aster_health_config_t {
                    struct_size: std::mem::size_of::<sys::aster_health_config_t>() as u32,
                    port,
                    _p: 0,
                    host: sys::aster_bytes_t {
                        ptr: if host.is_empty() {
                            std::ptr::null()
                        } else {
                            host.as_ptr()
                        },
                        len: host.len(),
                    },
                };
                owner.inner.node.health_start(Some(&cfg))
            })
            .await?;
        let addr = health
            .addr()
            .map_err(|e| translate(e, Context::Connect))
            .and_then(|b| {
                String::from_utf8_lossy(&b)
                    .parse::<SocketAddr>()
                    .map_err(|e| {
                        Error::Connection(format!(
                            "health server local_addr is not an address: {e}"
                        ))
                    })
            })?;
        Ok(HealthServer {
            inner: Arc::new(HealthInner {
                health: Mutex::new(Some(Arc::new(health))),
                rt,
                addr,
                stopped: AtomicBool::new(false),
                checks: Mutex::new(HashMap::new()),
            }),
        })
    }

    /// The bound address (the real port when started with port `0`).
    pub fn addr(&self) -> SocketAddr {
        self.inner.addr
    }

    /// Set the ready flag (`/readyz`).
    pub fn set_ready(&self, ready: bool) {
        if let Some(health) = self.inner.handle() {
            let _ = health.set_ready(ready);
        }
    }

    /// Set liveness (`/healthz`; unhealthy also fails `/readyz`).
    pub fn set_healthy(&self, healthy: bool) {
        if let Some(health) = self.inner.handle() {
            let _ = health.set_healthy(healthy);
        }
    }

    /// The named readiness check `name`, created **failing** on first use (a declared dependency
    /// is not ready until it says so). Readiness requires every check to pass; `/readyz` lists
    /// them under `checks`.
    pub fn check(&self, name: &str) -> ReadinessCheck {
        let mut checks = self.inner.checks.lock().unwrap_or_else(|e| e.into_inner());
        let ok = match checks.get(name) {
            Some(ok) => ok.clone(),
            None => {
                let ok = Arc::new(AtomicBool::new(false));
                checks.insert(name.to_owned(), ok.clone());
                // Registered with the library now, failing, so `/readyz` lists it at once.
                if let Some(health) = self.inner.handle() {
                    let _ = health.check_set(name.as_bytes(), false);
                }
                ok
            }
        };
        ReadinessCheck {
            name: Arc::from(name),
            ok,
            health: self.inner.clone(),
        }
    }

    /// Whether [`shutdown`](Self::shutdown) has completed (or started).
    pub fn is_shut_down(&self) -> bool {
        self.inner.stopped.load(Ordering::Acquire)
    }

    /// Stop listening and wait until the port is released. Idempotent.
    pub async fn shutdown(&self) {
        if self.inner.stopped.swap(true, Ordering::AcqRel) {
            return;
        }
        let inner = self.inner.clone();
        let _ = self
            .inner
            .rt
            .blocking(Spec::io(0), Context::Other, move || {
                inner.stop_blocking();
                Ok(())
            })
            .await;
    }

    /// Attach this listener to a server builder: a successful start sets it ready.
    pub(crate) fn attach_to(&self, builder: &crate::abi::generated::ServerBuilder) -> Result<()> {
        match self.inner.handle() {
            Some(health) => builder
                .attach_health(&health)
                .map_err(|e| translate(e, Context::Start)),
            None => Err(Error::InvalidArgument(
                "the health listener has been shut down".into(),
            )),
        }
    }

    /// Stop the listener from a plain thread (the server's teardown).
    pub(crate) fn stop_blocking(&self) {
        self.inner.stop_blocking();
    }
}
