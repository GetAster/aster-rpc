//! The client side of the streaming calls: [`ResponseStream`], [`RequestSink`] and
//! [`ResponseFuture`], over one library call (`aster_rpc_open`, `aster_call_send_payload`,
//! `aster_call_recv_payload`).
//!
//! The library keeps the call; this module is its Rust face. A read waits on the runtime's event
//! poll and holds no thread (the readiness `aster_call_recv_ready`, then a zero-timeout
//! `aster_call_recv_payload` on the Io lane), a send takes an Io worker, a cancel the Reserve
//! lane, so a send on a call whose read is waiting still goes out and a cancel always reaches it
//! ([the blocking pool](crate::guarantees#the-blocking-pool)). A read is held in the stream until it completes,
//! so dropping the future of [`ResponseStream::next`] loses no item: the next `next` resumes the
//! same read.
//!
//! Dropping a stream (or a sink, before `finish`) before the call ends cancels the call.

use std::future::Future;
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::task::{Context as TaskContext, Poll};

use aster_sys as sys;

use super::contract::MethodPattern;
use super::status::{status_to_error, RpcStatus, StatusCode};
use crate::abi::core::Status;
use crate::abi::generated::Call as AbiCall;
use crate::bridge::pool::{pool, Spec};
use crate::bridge::rt::Rt;
use crate::error::{Context, Error, Result};

/// What one read of the call came to.
enum Read {
    /// A response payload.
    Payload(Vec<u8>),
    /// The call's trailer (the AEv1 `RpcStatus` bytes).
    Trailer(Vec<u8>),
    /// The trailer was already handed out: the end.
    Over,
    /// An unknown call or runtime handle.
    Gone,
    /// The call was cancelled.
    Cancelled,
}

type ReadFuture = Pin<Box<dyn Future<Output = Result<Read>> + Send>>;

/// How many times one read may re-arm after a readiness that left nothing to read.
const MAX_REARMS: usize = 16;

/// One open library call, shared by its sink and its stream.
pub(crate) struct CallCore {
    rt: Arc<Rt>,
    call: Arc<AbiCall>,
    sent_any: AtomicBool,
    finished: AtomicBool,
    /// The trailer was read, or the call was cancelled: nothing is left to cancel.
    over: AtomicBool,
}

impl CallCore {
    pub(crate) async fn open(
        rt: &Arc<Rt>,
        channel: Arc<crate::abi::generated::Channel>,
        pattern: MethodPattern,
        args: crate::connect::CallArgs,
    ) -> Result<Arc<CallCore>> {
        let pattern = match pattern {
            MethodPattern::Unary => sys::ASTER_METHOD_PATTERN_UNARY,
            MethodPattern::ServerStream => sys::ASTER_METHOD_PATTERN_SERVER_STREAM,
            MethodPattern::ClientStream => sys::ASTER_METHOD_PATTERN_CLIENT_STREAM,
            MethodPattern::BidiStream => sys::ASTER_METHOD_PATTERN_BIDI_STREAM,
        } as u8;
        let call = rt
            .blocking(Spec::io(0), Context::Call, move || {
                let raw = args.as_raw();
                channel.rpc_open(pattern, &raw.options())
            })
            .await
            .map_err(|e| {
                // A connection the library no longer knows: the call never started.
                if e.abi_failure()
                    .is_some_and(|f| matches!(Status::from_raw(f.raw), Status::NotFound))
                {
                    Error::rpc(StatusCode::Unavailable, "connection closed")
                } else {
                    e
                }
            })?;
        Ok(Arc::new(CallCore {
            rt: rt.clone(),
            call: Arc::new(call),
            sent_any: AtomicBool::new(false),
            finished: AtomicBool::new(false),
            over: AtomicBool::new(false),
        }))
    }

    /// Cancel the call without waiting: the cancel runs on the reserve lane (it blocks), and
    /// wakes a read parked on the call. A no-op once the call is over.
    pub(crate) fn cancel_in_background(&self) {
        if self.over.swap(true, Ordering::AcqRel) {
            return;
        }
        let call = self.call.clone();
        pool().reserve(move || {
            let _ = call.cancel();
        });
    }

    /// Cancel the call and return when it is cancelled.
    pub(crate) async fn cancel(&self) {
        if self.over.swap(true, Ordering::AcqRel) {
            return;
        }
        let call = self.call.clone();
        let (tx, rx) = tokio::sync::oneshot::channel();
        pool().reserve(move || {
            let _ = call.cancel();
            let _ = tx.send(());
        });
        let _ = rx.await;
    }

    /// One send: `payloads` as request frames, `last` ending the request stream with the final
    /// one. Takes an Io worker, so it goes out while a read of the same call is parked.
    async fn send_frames(&self, payloads: Vec<Vec<u8>>, last: bool) -> Result<()> {
        if self.finished.load(Ordering::Acquire) {
            return Err(Error::InvalidArgument(
                "request stream already finished".into(),
            ));
        }
        let call = self.call.clone();
        let end = u8::from(last);
        let sent = self
            .rt
            .blocking(Spec::io(0), Context::Call, move || {
                if payloads.len() == 1 {
                    call.send_payload(&payloads[0], end)
                } else {
                    let views: Vec<&[u8]> = payloads.iter().map(Vec::as_slice).collect();
                    call.send_payloads(&views, end)
                }
            })
            .await;
        match sent {
            Ok(()) => {
                self.sent_any.store(true, Ordering::Release);
                if last {
                    self.finished.store(true, Ordering::Release);
                }
                Ok(())
            }
            Err(e) => Err(self.closed_send(e)),
        }
    }

    /// A send the library refused: the call is over (or the handle gone).
    fn closed_send(&self, e: Error) -> Error {
        let over = e.abi_failure().is_some_and(|f| {
            matches!(
                Status::from_raw(f.raw),
                Status::AlreadyClosed | Status::NotFound
            )
        });
        if over {
            Error::rpc(StatusCode::Cancelled, "call closed")
        } else {
            e
        }
    }

    /// Start one read of the call . The wait for the next item is a
    /// readiness on the runtime's event poll (`aster_call_recv_ready`): it holds no
    /// thread, so any number of idle streams cost the pool nothing. When it fires the item is
    /// in the call, and a zero-timeout `aster_call_recv_payload` on the Io lane hands it out
    /// with the blocking path's ownership (copied here, buffer released). At most one readiness
    /// is outstanding per call because a stream holds at most one read (`pending`).
    ///
    /// Dropping the future cancels the readiness through the reactor (`aster_operation_cancel`),
    /// which consumes nothing; the stream holds the read across a dropped `next`, so that only
    /// happens when the stream is cancelled or dropped, which also cancels the call.
    fn start_read(self: &Arc<Self>) -> ReadFuture {
        let core = self.clone();
        Box::pin(async move {
            // A readiness that fires always leaves an item to read (the library read it ahead),
            // so one pass is the rule and a `TIMEOUT` is a race this loop absorbs; the bound
            // turns a library that kept saying "ready" with nothing to read into an error, not a
            // spin.
            for _ in 0..MAX_REARMS {
                let arm = core.call.clone();
                let ready = core
                    .rt
                    .operation_raw(
                        move |_, user_data| arm.recv_ready(user_data),
                        None,
                        Context::Call,
                    )
                    .await;
                match ready {
                    Ok(completion) => {
                        if completion.kind != sys::ASTER_EVENT_CALL_READY || completion.status != 0
                        {
                            // The operation was cancelled, or the runtime closed under it.
                            return Err(completion
                                .into_result(sys::ASTER_EVENT_CALL_READY, Context::Call)
                                .err()
                                .unwrap_or_else(crate::error::runtime_closed));
                        }
                    }
                    Err(e) => return core.read_start_failed(e),
                }
                let call = core.call.clone();
                let read = core
                    .rt
                    .blocking(Spec::io(0), Context::Call, move || {
                        // Nothing to wait for: the readiness said the item is there.
                        match call.recv_payload(0) {
                            Ok((bytes, 0)) => Ok(Some(Read::Payload(bytes))),
                            Ok((bytes, _)) => Ok(Some(Read::Trailer(bytes))),
                            Err(e) => match e.status {
                                Status::AlreadyClosed => Ok(Some(Read::Over)),
                                Status::NotFound => Ok(Some(Read::Gone)),
                                Status::Cancelled => Ok(Some(Read::Cancelled)),
                                // The item was taken between the readiness and the read: wait
                                // again.
                                Status::Timeout => Ok(None),
                                _ => Err(e),
                            },
                        }
                    })
                    .await?;
                if let Some(read) = read {
                    return Ok(read);
                }
            }
            Err(crate::error::sdk_failure(
                "the library reported a response ready, and had nothing to read, repeatedly",
            ))
        })
    }

    /// The readiness could not start. A call or runtime the library no longer knows ends the
    /// stream the way the blocking read's `NOT_FOUND` did.
    fn read_start_failed(&self, e: Error) -> Result<Read> {
        let gone = e.abi_failure().is_some_and(|f| {
            matches!(
                Status::from_raw(f.raw),
                Status::NotFound | Status::AlreadyClosed
            )
        });
        if gone {
            Ok(Read::Gone)
        } else {
            Err(e)
        }
    }
}

/// A stream of response payloads. Call [`next`](ResponseStream::next) until it returns `None`
/// (the OK trailer) or an `Err` (a non-OK trailer, a transport error). Dropping the stream
/// before it ends cancels the call.
pub struct ResponseStream {
    core: Arc<CallCore>,
    done: bool,
    /// The read in progress: kept across a dropped `next` future, so no item is lost.
    pending: Option<ReadFuture>,
}

impl ResponseStream {
    pub(crate) fn new(core: Arc<CallCore>) -> Self {
        ResponseStream {
            core,
            done: false,
            pending: None,
        }
    }

    /// The next response payload: `Some(Ok(_))` for a data frame, `None` at the OK trailer,
    /// `Some(Err(_))` for a non-OK trailer, a read error, the deadline or a cancel.
    ///
    /// Cancel-safe: dropping the future keeps the read in progress for the next call.
    pub async fn next(&mut self) -> Option<Result<Vec<u8>>> {
        {
            if self.done {
                return None;
            }
            let core = self.core.clone();
            let pending = self.pending.get_or_insert_with(|| core.start_read());
            let read = pending.as_mut().await;
            self.pending = None;
            match read {
                Ok(Read::Payload(bytes)) => Some(Ok(bytes)),
                Ok(Read::Trailer(bytes)) => self.finish_with_trailer(&bytes),
                Ok(Read::Over) => {
                    self.done = true;
                    self.core.over.store(true, Ordering::Release);
                    None
                }
                Ok(Read::Gone) => {
                    self.done = true;
                    Some(Err(Error::rpc(
                        StatusCode::Cancelled,
                        "call or runtime closed",
                    )))
                }
                Ok(Read::Cancelled) => {
                    self.done = true;
                    Some(Err(Error::rpc(StatusCode::Cancelled, "call cancelled")))
                }
                Err(e) => {
                    self.done = true;
                    self.core.cancel_in_background();
                    Some(Err(e))
                }
            }
        }
    }

    fn finish_with_trailer(&mut self, bytes: &[u8]) -> Option<Result<Vec<u8>>> {
        self.done = true;
        self.core.over.store(true, Ordering::Release);
        if bytes.is_empty() {
            return None;
        }
        match RpcStatus::decode(bytes) {
            Ok(status) if status.is_ok() => None,
            Ok(status) => Some(Err(status_to_error(status))),
            Err(e) => Some(Err(e)),
        }
    }

    /// Collect all remaining response payloads, stopping at the first error.
    pub async fn collect(&mut self) -> Result<Vec<Vec<u8>>> {
        let mut out = Vec::new();
        while let Some(item) = self.next().await {
            out.push(item?);
        }
        Ok(out)
    }

    /// Cancel the call: the stream then ends, and a paired sink's sends fail with `CANCELLED`.
    /// A no-op once the trailer has been read.
    pub async fn cancel(&mut self) {
        self.done = true;
        self.pending = None;
        self.core.cancel().await;
    }
}

impl Drop for ResponseStream {
    fn drop(&mut self) {
        if !self.done {
            self.core.cancel_in_background();
        }
    }
}

/// The send half of a client-streaming or bidi call. Each [`send`](RequestSink::send) writes one
/// request frame at once. Methods take `&self`, so share it across tasks with an `Arc`.
///
/// Dropping the sink before [`finish`](RequestSink::finish) cancels the call, unless it already
/// ended.
pub struct RequestSink {
    core: Arc<CallCore>,
}

/// The send half of a bidi call. Same type as [`RequestSink`].
pub type BidiSink = RequestSink;

impl RequestSink {
    pub(crate) fn new(core: Arc<CallCore>) -> Self {
        RequestSink { core }
    }

    /// Send one already-serialized request payload, flushed at once.
    pub async fn send(&self, payload: Vec<u8>) -> Result<()> {
        self.core.send_frames(vec![payload], false).await
    }

    /// Send the last request: it carries the end of the request stream.
    pub async fn send_last(&self, payload: Vec<u8>) -> Result<()> {
        self.core.send_frames(vec![payload], true).await
    }

    /// Send several payloads in as few writes as possible; `last` ends the request stream with
    /// the final one. An empty `payloads` is a no-op unless `last`, which then
    /// [`finish`](RequestSink::finish)es.
    pub async fn send_many(&self, payloads: Vec<Vec<u8>>, last: bool) -> Result<()> {
        if payloads.is_empty() {
            return if last { self.finish().await } else { Ok(()) };
        }
        self.core.send_frames(payloads, last).await
    }

    /// Signal the end of the requests. The response half stays open. Idempotent. Finishing
    /// before any request was sent fails with `INVALID_ARGUMENT` and cancels the call: the
    /// server dispatches a call on its first request.
    pub async fn finish(&self) -> Result<()> {
        if self.core.finished.swap(true, Ordering::AcqRel) {
            return Ok(());
        }
        if !self.core.sent_any.load(Ordering::Acquire) {
            self.core.cancel().await;
            return Err(Error::InvalidArgument(
                "a streaming call requires at least one request".into(),
            ));
        }
        // An empty frame carrying the end of the stream.
        let call = self.core.call.clone();
        let outcome = self
            .core
            .rt
            .blocking(Spec::io(0), Context::Call, move || {
                call.send_payload(&[], 1)
            })
            .await;
        match outcome {
            Ok(()) => Ok(()),
            // The server answered early and the call is over: nothing left to end.
            Err(e) => match self.core.closed_send(e) {
                Error::Rpc { code, .. } if code == StatusCode::Cancelled.as_i32() => Ok(()),
                other => Err(other),
            },
        }
    }

    /// Cancel the call. Pending and later operations on either half fail with `CANCELLED`.
    pub async fn cancel(&self) {
        self.core.cancel().await;
    }
}

impl Drop for RequestSink {
    fn drop(&mut self) {
        if !self.core.finished.load(Ordering::Acquire) {
            self.core.cancel_in_background();
        }
    }
}

/// The single response of a client-streaming call: await it for the response payload.
/// Resolving to an error covers a non-OK trailer; no response frame, or more than one, is an
/// error too. Dropping it unresolved cancels the call.
pub struct ResponseFuture {
    core: Arc<CallCore>,
    state: ResponseState,
}

enum ResponseState {
    Idle(ResponseStream),
    Waiting(Pin<Box<dyn Future<Output = Result<Vec<u8>>> + Send>>),
    Done,
}

impl ResponseFuture {
    pub(crate) fn new(core: Arc<CallCore>) -> Self {
        ResponseFuture {
            state: ResponseState::Idle(ResponseStream::new(core.clone())),
            core,
        }
    }

    /// Cancel the call; awaiting the response then yields `CANCELLED`.
    pub async fn cancel(&self) {
        self.core.cancel().await;
    }
}

async fn single_response(mut stream: ResponseStream) -> Result<Vec<u8>> {
    let first = match stream.next().await {
        Some(Ok(payload)) => payload,
        Some(Err(e)) => return Err(e),
        None => {
            return Err(Error::rpc(
                StatusCode::Internal,
                "client-streaming call received no response",
            ))
        }
    };
    match stream.next().await {
        None => Ok(first),
        Some(Ok(_)) => {
            stream.cancel().await;
            Err(Error::rpc(
                StatusCode::Internal,
                "client-streaming call received more than one response",
            ))
        }
        Some(Err(e)) => Err(e),
    }
}

impl Future for ResponseFuture {
    type Output = Result<Vec<u8>>;

    fn poll(mut self: Pin<&mut Self>, cx: &mut TaskContext<'_>) -> Poll<Self::Output> {
        loop {
            match &mut self.state {
                ResponseState::Idle(_) => {
                    let ResponseState::Idle(stream) =
                        std::mem::replace(&mut self.state, ResponseState::Done)
                    else {
                        unreachable!("matched above");
                    };
                    self.state = ResponseState::Waiting(Box::pin(single_response(stream)));
                }
                ResponseState::Waiting(fut) => {
                    let out = std::task::ready!(fut.as_mut().poll(cx));
                    self.state = ResponseState::Done;
                    return Poll::Ready(out);
                }
                ResponseState::Done => {
                    return Poll::Ready(Err(Error::InvalidArgument(
                        "the response was already taken".into(),
                    )))
                }
            }
        }
    }
}

/// A client-stream send failed: a server that refuses the call, or answers early, stops the
/// request side, so the send fails with a transport error and then sends the real outcome:
/// read it. A deadline or cancel (an RPC status) is already the outcome; so is the send
/// failure when the response half failed for a transport reason too.
pub(crate) async fn settle_failed_send(sent: Error, response: ResponseFuture) -> Result<Vec<u8>> {
    if matches!(sent, Error::Rpc { .. }) {
        // A closed call reads its own trailer: that is the outcome.
        let is_closed = matches!(&sent, Error::Rpc { message, .. } if message == "call closed");
        if !is_closed {
            return Err(sent);
        }
    }
    match response.await {
        Ok(reply) => Ok(reply),
        Err(status @ Error::Rpc { .. }) => Err(status),
        Err(_) => Err(sent),
    }
}
