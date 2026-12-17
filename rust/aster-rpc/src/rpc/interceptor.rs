//! Client-side call interceptors.
//!
//! A [`Pipeline`] is attached to an [`RpcConnection`](super::client::RpcConnection)
//! with [`with_interceptor`](super::client::RpcConnection::with_interceptor) and
//! wraps each **unary** call: it runs the [`Interceptor`] chain
//! (`on_request` → invoke → `on_response`, `on_error` reversed) and bounds the
//! call by its deadline. Streaming calls are not intercepted.
//!
//! The retry loop, backoff and breaker of a [`Channel`](crate::connect::Channel) run in the
//! library, so the chain wraps the whole channel call and runs once per call, with
//! `ctx.attempt` always 1, even when the channel retries. `ctx.deadline` is the
//! explicit `CallOptions` deadline (absent when only the channel has a budget), and the timer bounds
//! the invoke portion with the async hooks outside it.

use std::sync::Arc;
use std::time::Duration;

use super::status::StatusCode;
use crate::error::{Error, Result};

/// Per-call context handed to client [`Interceptor`] hooks. (The server-side
/// handler context is [`CallContext`](super::CallContext).)
#[derive(Clone, Debug)]
pub struct ClientCallContext {
    pub service: String,
    pub method: String,
    /// 1-based attempt number. Always 1 here: the library's channel runs retries inside the
    /// call the chain wraps (see the module docs).
    pub attempt: u32,
    /// This attempt's deadline, if any.
    pub deadline: Option<Duration>,
    /// Request metadata (key/value), as carried in the `StreamHeader`.
    pub metadata: Vec<(String, String)>,
}

/// A client interceptor. Default hooks are pass-through; override what you need.
#[async_trait::async_trait]
pub trait Interceptor: Send + Sync + 'static {
    /// Transform/observe the request payload before it is sent.
    async fn on_request(&self, _ctx: &ClientCallContext, request: Vec<u8>) -> Result<Vec<u8>> {
        Ok(request)
    }
    /// Transform/observe the response payload after a successful call.
    async fn on_response(&self, _ctx: &ClientCallContext, response: Vec<u8>) -> Result<Vec<u8>> {
        Ok(response)
    }
    /// Observe/map an error before the attempt returns it.
    async fn on_error(&self, _ctx: &ClientCallContext, error: Error) -> Error {
        error
    }
}

/// The interceptors configured on a connection. Cheap to clone.
#[derive(Clone, Default)]
pub struct Pipeline {
    pub(crate) interceptors: Vec<Arc<dyn Interceptor>>,
}

impl Pipeline {
    /// No interceptors: the call only needs the channel.
    pub(crate) fn is_passthrough(&self) -> bool {
        self.interceptors.is_empty()
    }

    /// Run one unary attempt through the interceptors: `on_request` →
    /// `invoke` (bounded by `ctx.deadline`) → `on_response`; a failure in any
    /// step goes through `on_error`, last interceptor first.
    pub(crate) async fn run_unary<F, Fut>(
        &self,
        ctx: ClientCallContext,
        request: Vec<u8>,
        invoke: F,
    ) -> Result<Vec<u8>>
    where
        F: FnOnce(Vec<u8>) -> Fut,
        Fut: std::future::Future<Output = Result<Vec<u8>>>,
    {
        match self.attempt_once(&ctx, request, invoke).await {
            Ok(resp) => Ok(resp),
            Err(err) => Err(self.apply_on_error(&ctx, err).await),
        }
    }

    async fn attempt_once<F, Fut>(
        &self,
        ctx: &ClientCallContext,
        original: Vec<u8>,
        invoke: F,
    ) -> Result<Vec<u8>>
    where
        F: FnOnce(Vec<u8>) -> Fut,
        Fut: std::future::Future<Output = Result<Vec<u8>>>,
    {
        let mut req = original;
        for i in &self.interceptors {
            req = i.on_request(ctx, req).await?;
        }

        let fut = invoke(req);
        let mut resp = match ctx.deadline {
            Some(d) => match tokio::time::timeout(d, fut).await {
                Ok(r) => r?,
                Err(_) => {
                    return Err(Error::Rpc {
                        code: StatusCode::DeadlineExceeded.as_i32(),
                        message: format!("deadline exceeded after {d:?}"),
                        details: Vec::new(),
                    })
                }
            },
            None => fut.await?,
        };

        for i in &self.interceptors {
            resp = i.on_response(ctx, resp).await?;
        }
        Ok(resp)
    }

    async fn apply_on_error(&self, ctx: &ClientCallContext, mut error: Error) -> Error {
        for i in self.interceptors.iter().rev() {
            error = i.on_error(ctx, error).await;
        }
        error
    }
}
