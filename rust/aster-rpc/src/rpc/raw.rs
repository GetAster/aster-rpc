//! Raw-payload services: a service that handles its own bytes and has no typed contract.
//!
//! A hand-written [`ServiceDispatch`](super::ServiceDispatch) opts in by returning a
//! [`RawDescriptor`] from [`raw_descriptor`](super::ServiceDispatch::raw_descriptor) instead of
//! [`contract_artifacts`](super::ServiceDispatch::contract_artifacts). The two are exclusive: a
//! service with both, or with neither, is refused when the server starts (or a surface
//! activates). A raw service has no contract identity: no type hashes, no manifest, nothing
//! published, and it is not offered as a typed contract to clients. Its payloads are whatever
//! bytes the caller and the handler agree on, on the same wire tag typed services use.
//!
//! The descriptor is lowered to the library's raw registration form
//! (`{"raw_payloads": true, ...}`, `aster_server_add_service_json`), which the library
//! validates: the same checks as the native facade's `DynamicService`.

use std::time::Duration;

use super::contract::MethodPattern;

/// One method of a raw service: its name, its call pattern, and its runtime limits.
///
/// The pattern is explicit because there is no contract to read it from. The library routes a
/// call by it (a unary method answers once, a server stream sends many) and a call that does
/// not fit it is the library's to refuse.
#[derive(Clone, Debug, PartialEq)]
pub struct RawMethod {
    pub(crate) name: String,
    pub(crate) pattern: MethodPattern,
    pub(crate) default_timeout: Option<Duration>,
    pub(crate) max_frame_size: Option<u32>,
}

impl RawMethod {
    /// A method called `name` with call pattern `pattern`, and no default timeout or frame
    /// limit of its own.
    pub fn new(name: impl Into<String>, pattern: MethodPattern) -> Self {
        RawMethod {
            name: name.into(),
            pattern,
            default_timeout: None,
            max_frame_size: None,
        }
    }

    /// A unary method.
    pub fn unary(name: impl Into<String>) -> Self {
        Self::new(name, MethodPattern::Unary)
    }

    /// A server-streaming method.
    pub fn server_stream(name: impl Into<String>) -> Self {
        Self::new(name, MethodPattern::ServerStream)
    }

    /// The server-side timeout of a call that carries no deadline of its own (the native
    /// `method_timeout`; the descriptor's `default_timeout`). Zero means none. A call's
    /// effective deadline is the least of this, the caller's and the server's handler timeout.
    pub fn default_timeout(mut self, timeout: Duration) -> Self {
        self.default_timeout = Some(timeout);
        self
    }

    /// The most bytes one request body frame of this method may hold (the native
    /// `max_frame_size`; the descriptor's `limits.max_frame_size`). The frame is its one flags
    /// byte and its payload, so the longest payload is `bytes - 1`. The limit bounds the frame
    /// as it arrives (a compressed payload counts compressed) and also the request after
    /// decompression: a request that inflates past `bytes - 1` fails the call with
    /// `INVALID_ARGUMENT`, for every frame of a streaming call. The library refuses a larger
    /// frame before reading its body, whether the service was registered at start or activated
    /// later. Outside `1..=MAX_FRAME_SIZE` is
    /// refused at start.
    pub fn max_frame_size(mut self, bytes: u32) -> Self {
        self.max_frame_size = Some(bytes);
        self
    }

    /// The method's name.
    pub fn name(&self) -> &str {
        &self.name
    }

    /// The method's call pattern.
    pub fn pattern(&self) -> MethodPattern {
        self.pattern
    }
}

/// What a raw service declares: its methods and whether it refuses calls that did not arrive
/// over an authenticated Iroh connection. The rest of what the library enforces comes from the
/// service's other [`ServiceDispatch`](super::ServiceDispatch) methods: `name`, `version`,
/// `service_requires`, `method_requires` and `response_buffer_bytes`. Scope is the
/// registration's: [`service`](super::AsterServerBuilder::service) is shared,
/// [`register_session`](super::AsterServerBuilder::register_session) is session.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct RawDescriptor {
    pub(crate) methods: Vec<RawMethod>,
    pub(crate) iroh_only: bool,
}

impl RawDescriptor {
    /// A descriptor with no methods yet.
    pub fn new() -> Self {
        Self::default()
    }

    /// Add a method. The order is the library's method index.
    pub fn method(mut self, method: RawMethod) -> Self {
        self.methods.push(method);
        self
    }

    /// Refuse a call whose peer id the Iroh handshake did not authenticate, before the handler
    /// runs (the native `iroh_only`). The caller sees `NOT_FOUND`: the service's existence is
    /// not confirmed over another transport. The C ABI serves only Iroh connections, so every
    /// call it routes is authenticated and this never refuses one there; it is declared so the
    /// library enforces it wherever the same descriptor is served.
    pub fn iroh_only(mut self, on: bool) -> Self {
        self.iroh_only = on;
        self
    }

    /// The declared methods, in index order.
    pub fn methods(&self) -> &[RawMethod] {
        &self.methods
    }

    /// Whether calls must be Iroh-authenticated.
    pub fn is_iroh_only(&self) -> bool {
        self.iroh_only
    }
}
