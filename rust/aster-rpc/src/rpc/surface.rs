//! The deferred surface: a server started with no application services, to which a set of them
//! is activated later in one step and withdrawn again (`AsterServerBuilder::deferred_surface`,
//! `AsterServer::activate`, `deactivate`, `surface_state`), over `aster_server_builder_defer_surface`,
//! `aster_server_activate` and `aster_server_deactivate`.
//!
//! There is no publication policy, and `SurfaceActivation` reports only the services served.
//! Activation takes the service descriptors and nothing else; what it publishes to a registry
//! is the library's (best effort), and `activate` does not report it.

use std::sync::Arc;

use super::server::ServiceDispatch;

/// Builds the instance of a session-scoped service.
pub(crate) type Factory = Arc<dyn Fn() -> Arc<dyn ServiceDispatch> + Send + Sync>;

/// One immutable set of application services, activated on a running deferred
/// [`AsterServer`](super::AsterServer) in one step. Build it with [`RpcSurface::builder`].
pub struct RpcSurface {
    pub(crate) services: Vec<Arc<dyn ServiceDispatch>>,
    pub(crate) sessions: Vec<(Arc<dyn ServiceDispatch>, Factory)>,
}

impl RpcSurface {
    pub fn builder() -> RpcSurfaceBuilder {
        RpcSurfaceBuilder::default()
    }
}

/// Builder for an [`RpcSurface`].
#[derive(Default)]
pub struct RpcSurfaceBuilder {
    services: Vec<Arc<dyn ServiceDispatch>>,
    sessions: Vec<(Arc<dyn ServiceDispatch>, Factory)>,
}

impl RpcSurfaceBuilder {
    /// Add a shared service (chainable; once per service).
    pub fn service(mut self, svc: impl ServiceDispatch) -> Self {
        self.services.push(Arc::new(svc));
        self
    }

    /// Add a **session-scoped** service: `factory` builds one instance per session, as
    /// [`AsterServerBuilder::register_session`](super::AsterServerBuilder::register_session).
    pub fn register_session<S, F>(mut self, factory: F) -> Self
    where
        S: ServiceDispatch,
        F: Fn() -> S + Send + Sync + 'static,
    {
        let factory = Arc::new(factory);
        let probe: Arc<dyn ServiceDispatch> = Arc::new(factory());
        let make: Factory = Arc::new(move || Arc::new(factory()) as Arc<dyn ServiceDispatch>);
        self.sessions.push((probe, make));
        self
    }

    pub fn build(self) -> RpcSurface {
        RpcSurface {
            services: self.services,
            sessions: self.sessions,
        }
    }
}

/// Whether a deferred server's surface is serving.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SurfaceState {
    /// No surface: calls to non-host services answer `UNAVAILABLE`.
    Inactive,
    /// A surface is installed and callable.
    Active,
}

/// The result of a successful [`activate`](super::AsterServer::activate).
#[derive(Debug, Clone)]
pub struct SurfaceActivation {
    /// Every `(name, version)` the surface serves.
    pub services: Vec<(String, i32)>,
}
