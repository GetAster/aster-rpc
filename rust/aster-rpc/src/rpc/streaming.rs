//! Typed stream handles for streaming RPC methods.
//!
//! Server handlers receive a [`RequestStream<Req>`] (client-stream and bidi input) and a
//! [`ResponseSink<Resp>`] (server-stream and bidi output); clients get a
//! [`MessageStream<Resp>`] (server-stream and bidi output) and a [`BidiCall<Req>`] for
//! incremental sending. Each wraps the byte-level transport with the service's payload `Fory`
//! for typed encode and decode. Constructed by `#[aster::service]`-generated code.

use std::future::Future;
use std::marker::PhantomData;
use std::pin::Pin;
use std::sync::Arc;

use fory_core::{Fory, Serializer};

use super::client_stream::{BidiSink, ResponseStream};
use super::server::ServerCore;
use super::status::{RpcStatus, StatusCode};
use crate::error::{Error, Result};

fn encode_err(e: impl std::fmt::Display) -> Error {
    Error::InvalidArgument(format!("payload encode: {e}"))
}

fn decode_err(e: impl std::fmt::Display) -> Error {
    Error::InvalidArgument(format!("payload decode: {e}"))
}

/// Server-side output sink for streaming responses (server-stream and bidi). Send items with
/// [`send`](ResponseSink::send); the generated dispatcher writes the terminal trailer once the
/// handler returns.
pub struct ResponseSink<T> {
    core: Arc<ServerCore>,
    call_id: u64,
    fory: Arc<Fory>,
    _t: PhantomData<fn() -> T>,
}

impl<T> ResponseSink<T> {
    pub(crate) fn new(core: Arc<ServerCore>, call_id: u64, fory: Arc<Fory>) -> Self {
        ResponseSink {
            core,
            call_id,
            fory,
            _t: PhantomData,
        }
    }
}

impl<T: Serializer<Target = T>> ResponseSink<T> {
    /// Encode and send one streaming response item. Waits while the response channel is full
    /// (the library reserves capacity and signals when it is writable).
    pub async fn send(&self, item: &T) -> Result<()> {
        let bytes = self.fory.serialize(item).map_err(encode_err)?;
        self.core.send_response(self.call_id, bytes).await
    }
}

/// Client-side send half of a bidi call, typed (see the generated `*_streaming` stub).
/// Encode-and-send each request as it is produced; read the paired [`MessageStream`]
/// concurrently. `&self` methods, so share it across tasks with an `Arc`.
pub struct BidiCall<T> {
    sink: BidiSink,
    fory: Arc<Fory>,
    _t: PhantomData<fn() -> T>,
}

impl<T> BidiCall<T> {
    /// Wrap a raw [`BidiSink`] with a payload `Fory`. Called by generated stubs.
    pub fn new(sink: BidiSink, fory: Arc<Fory>) -> Self {
        BidiCall {
            sink,
            fory,
            _t: PhantomData,
        }
    }

    /// Signal the end of the requests.
    pub async fn finish(&self) -> Result<()> {
        self.sink.finish().await
    }
}

impl<T: Serializer<Target = T>> BidiCall<T> {
    /// Encode and send one request, flushed at once.
    pub async fn send(&self, item: &T) -> Result<()> {
        let bytes = self.fory.serialize(item).map_err(encode_err)?;
        self.sink.send(bytes).await
    }
}

type RequestRead = Pin<Box<dyn Future<Output = Result<Option<Vec<u8>>>> + Send>>;

/// Server-side input stream of decoded requests (client-stream and bidi). Pull with
/// [`recv`](RequestStream::recv) until it returns `Ok(None)`.
///
/// A request that is not a valid payload (bytes that do not decode as `T`) fails the call: the
/// server sends `INVALID_ARGUMENT` to the caller itself and `recv` returns that status as
/// [`Error::Rpc`]. The stream ends there; later `recv`s return `Ok(None)`.
pub struct RequestStream<T> {
    first: Option<Vec<u8>>,
    core: Arc<ServerCore>,
    call_id: u64,
    /// The request stream ended (or the call failed): nothing more to read.
    ended: bool,
    fory: Arc<Fory>,
    /// The read in progress, kept across a dropped `recv` future so no request is lost.
    pending: Option<RequestRead>,
    _t: PhantomData<fn() -> T>,
}

impl<T> RequestStream<T> {
    pub(crate) fn new(
        first: Option<Vec<u8>>,
        core: Arc<ServerCore>,
        call_id: u64,
        fory: Arc<Fory>,
    ) -> Self {
        RequestStream {
            first,
            core,
            call_id,
            ended: false,
            fory,
            pending: None,
            _t: PhantomData,
        }
    }

    async fn recv_bytes(&mut self) -> Result<Option<Vec<u8>>> {
        if self.ended {
            return Ok(None);
        }
        if let Some(first) = self.first.take() {
            return Ok(Some(first));
        }
        let core = self.core.clone();
        let call_id = self.call_id;
        let pending = self
            .pending
            .get_or_insert_with(|| Box::pin(async move { core.recv_request(call_id).await }));
        let read = pending.as_mut().await;
        self.pending = None;
        match read {
            Ok(Some(bytes)) => Ok(Some(bytes)),
            Ok(None) => {
                self.ended = true;
                Ok(None)
            }
            Err(e) => {
                self.ended = true;
                Err(e)
            }
        }
    }
}

impl<T: Serializer<Target = T>> RequestStream<T> {
    /// Receive and decode the next request, or `None` at the end of the stream. A request that
    /// does not decode fails the call and returns
    /// `Err(Error::Rpc { code: INVALID_ARGUMENT, .. })`.
    pub async fn recv(&mut self) -> Result<Option<T>> {
        let Some(bytes) = self.recv_bytes().await? else {
            return Ok(None);
        };
        match self.fory.deserialize::<T>(&bytes) {
            Ok(v) => Ok(Some(v)),
            Err(e) => {
                self.ended = true;
                self.pending = None;
                let status =
                    RpcStatus::error(StatusCode::InvalidArgument, format!("request decode: {e}"));
                // The server ends the call itself, with this status, and the handler sees it.
                self.core.fail_call(self.call_id, &status).await;
                Err(super::status::status_to_error(status))
            }
        }
    }
}

/// Client-side stream of decoded responses (server-stream and bidi). Read with
/// [`recv`](MessageStream::recv), or gather everything with [`collect`](MessageStream::collect).
pub struct MessageStream<T> {
    inner: ResponseStream,
    fory: Arc<Fory>,
    _t: PhantomData<fn() -> T>,
}

impl<T> MessageStream<T> {
    /// Wrap a raw response stream with a payload `Fory` for typed decoding. Called by
    /// `#[aster::service]`-generated client stubs.
    pub fn new(inner: ResponseStream, fory: Arc<Fory>) -> Self {
        MessageStream {
            inner,
            fory,
            _t: PhantomData,
        }
    }
}

impl<T: Serializer<Target = T>> MessageStream<T> {
    /// The next decoded response: `Some(Ok(_))` per item, `None` at the OK trailer, and
    /// `Some(Err(_))` on a non-OK trailer or a decode error. Cancel-safe.
    pub async fn recv(&mut self) -> Option<Result<T>> {
        match self.inner.next().await {
            Some(Ok(bytes)) => Some(self.fory.deserialize::<T>(&bytes).map_err(decode_err)),
            Some(Err(e)) => Some(Err(e)),
            None => None,
        }
    }

    /// Collect all responses, stopping at the first error.
    pub async fn collect(&mut self) -> Result<Vec<T>> {
        let mut out = Vec::new();
        while let Some(item) = self.recv().await {
            out.push(item?);
        }
        Ok(out)
    }
}
