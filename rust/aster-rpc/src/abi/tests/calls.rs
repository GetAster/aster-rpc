//! A loopback server and client through the generated layer: the behaviours aster-cabi's tests
//! check of its wrappers.

use std::sync::Arc;
use std::thread;

use aster_sys as sys;

use crate::abi::core::Status;
use crate::abi::generated::Channel;

use super::support::{next_call, options, Reactor, HANG_GUARD};

const SERVICE: &str = "example.Echo";

/// An RPC status code of the AEv1 trailer, as `aster_rpc_unary` reports it.
const INTERNAL: i32 = 13;
const UNAVAILABLE: i32 = 14;

fn pair(
    reactor: &Reactor,
    methods: &[(&str, &str)],
) -> (
    Arc<crate::abi::generated::Server>,
    Arc<Channel>,
    crate::abi::generated::Connection,
    [crate::abi::generated::Node; 2],
) {
    let listener = reactor.node();
    let dialer = reactor.node();
    let server = reactor.server(&listener, SERVICE, methods);
    let connection = reactor.connect(&dialer, &listener);
    let channel = Arc::new(connection.channel_from_connection(None).expect("channel"));
    (server, channel, connection, [listener, dialer])
}

#[test]
fn a_unary_call_is_answered_and_every_buffer_comes_back() {
    let reactor = Reactor::new();
    let (server, channel, connection, _nodes) = pair(&reactor, &[("echo", "unary")]);

    let client = {
        let channel = channel.clone();
        thread::spawn(move || channel.rpc_unary(&options(SERVICE, "echo", 0), b"ping"))
    };
    let call = next_call(&server);
    assert_eq!(call.request, b"ping");
    server
        .respond(call.call_id, b"pong", None)
        .expect("respond");
    let (response, code, status) = client.join().unwrap().expect("the call");
    assert_eq!(
        (response.as_slice(), code),
        (b"pong".as_slice(), 0),
        "status bytes {status:?}"
    );

    // The call is over: the server's view of it ends with NOT_FOUND, and its identity is gone.
    assert_eq!(
        server
            .respond(call.call_id, b"again", None)
            .unwrap_err()
            .status,
        Status::NotFound
    );
    assert!(server.is_cancelled(call.call_id));
    assert_eq!(
        server.identity(call.call_id).unwrap_err().status,
        Status::NotFound
    );

    // The connection answers about itself; the struct it fills owns an `alpn` buffer, released on drop.
    let info = connection.info().expect("info");
    assert_eq!(info.bytes(|i| i.alpn), b"aster/1");
    drop(info);
    assert_eq!(connection.next_session_id().expect("session id"), 1);
}

#[test]
fn an_abandoned_call_is_internal_and_a_drained_one_is_unavailable() {
    let reactor = Reactor::new();
    let (server, channel, _connection, _nodes) = pair(&reactor, &[("read", "unary")]);

    // The handler drops the call: the caller sees INTERNAL, not a transport error.
    let first = {
        let channel = channel.clone();
        thread::spawn(move || channel.rpc_unary(&options(SERVICE, "read", 0), b"abandon"))
    };
    let call = next_call(&server);
    server.dispatch_abandon(call.call_id).expect("abandon");
    assert_eq!(first.join().unwrap().expect("the call").1, INTERNAL);

    // A drain with no grace refuses the live call with UNAVAILABLE.
    let second = {
        let channel = channel.clone();
        thread::spawn(move || channel.rpc_unary(&options(SERVICE, "read", 0), b"drain"))
    };
    let _live = next_call(&server);
    let report = server.drain(0).expect("drain");
    assert_eq!(report.calls_in_flight, 1, "{report:?}");
    assert_eq!(second.join().unwrap().expect("the call").1, UNAVAILABLE);
    // A drained server keeps refusing; destroying it frees it and the node stays open.
    server.destroy().expect("destroy");
    assert_eq!(server.destroy().unwrap_err().status, Status::NotFound);
}

/// A client stream whose first request has reached the server: `(client call, server call id)`.
fn open_stream(
    channel: &Channel,
    server: &crate::abi::generated::Server,
) -> (crate::abi::generated::Call, u64) {
    let call = channel
        .rpc_open(
            sys::ASTER_METHOD_PATTERN_CLIENT_STREAM as u8,
            &options(SERVICE, "receive", 0),
        )
        .expect("open");
    call.send_payload(b"first", 0).expect("send first");
    let incoming = next_call(server);
    assert_eq!(incoming.request, b"first");
    (call, incoming.call_id)
}

#[test]
fn a_request_stream_ends_cleanly_only_while_its_call_is_live() {
    let reactor = Reactor::new();
    let (server, channel, _connection, _nodes) = pair(&reactor, &[("receive", "client_stream")]);
    let (call, id) = open_stream(&channel, &server);

    // Nothing yet: TIMEOUT, not the end of the stream.
    assert_eq!(
        server.dispatch_recv(id, 1).unwrap_err().status,
        Status::Timeout
    );
    call.send_payload(b"last", 1).expect("send last");
    assert_eq!(
        server.dispatch_recv(id, 30_000).unwrap(),
        Some(b"last".to_vec())
    );
    // The end is `None`, which no payload is, and the call is live: a clean end.
    assert_eq!(server.dispatch_recv(id, 30_000).unwrap(), None);
    assert!(!server.is_cancelled(id));
    server.respond(id, b"complete", None).expect("respond");
    let (payload, is_trailer) = call.recv_payload(30_000).expect("response");
    assert_eq!(
        (payload.as_slice(), is_trailer),
        (b"complete".as_slice(), 0)
    );
    assert_eq!(call.recv_payload(30_000).expect("trailer").1, 1);
    drop(call);

    // A peer that cancels also ends the request stream, but the call is then not live: the end
    // is not clean (bindings/go/rpc_server.go: "Rust also ends the request stream when the peer
    // cancels ... that is not a clean end").
    let (call, id) = open_stream(&channel, &server);
    call.cancel().expect("cancel");
    // The cancel reaches the server asynchronously: a read that wins the race sees the end of
    // the request stream (`None`), one that loses finds the call already gone (NOT_FOUND).
    // Neither is a clean end, and `is_cancelled` says so in both.
    match server.dispatch_recv(id, 30_000) {
        Ok(None) => {}
        Err(error) => assert_eq!(error.status, Status::NotFound, "{error}"),
        Ok(Some(payload)) => panic!("no request was sent, got {payload:?}"),
    }
    assert!(
        server.is_cancelled(id),
        "a cancelled call's end of stream must not look clean"
    );
}

#[test]
fn a_read_sliced_by_timeouts_notices_a_destroyed_server() {
    let reactor = Reactor::new();
    let (server, channel, _connection, _nodes) = pair(&reactor, &[("receive", "client_stream")]);
    let (_call, id) = open_stream(&channel, &server);
    let (started_send, started) = std::sync::mpsc::channel();
    let reader = {
        let server = server.clone();
        thread::spawn(move || {
            started_send.send(()).unwrap();
            // The shape both bindings use: bounded waits, each TIMEOUT a chance to look again
            // (bindings/go/dispatch.go `recvSliceMs`).
            loop {
                match server.dispatch_recv(id, 50) {
                    Err(error) if error.status == Status::Timeout => continue,
                    other => return other,
                }
            }
        })
    };
    started
        .recv_timeout(HANG_GUARD)
        .expect("the reader started");
    server.destroy().expect("destroy");
    // Inside a slice when the destroy lands: CANCELLED "server closed" (ABI 9.21); between two
    // slices: the server is already gone, NOT_FOUND.
    let error = reader.join().unwrap().unwrap_err();
    assert!(
        matches!(error.status, Status::Cancelled | Status::NotFound),
        "{error}"
    );
    assert_eq!(
        server.respond(id, b"late", None).unwrap_err().status,
        Status::NotFound
    );
}

#[test]
fn destroy_ends_an_unlimited_read_with_cancelled_server_closed() {
    // ABI 9.21: `aster_server_destroy` wakes a read waiting without a limit, which returns
    // CANCELLED "server closed". A read that reaches the library only after the destroy
    // removed the server finds nothing: NOT_FOUND. Both are the library's answer for a read
    // that lost to the destroy; which one this thread sees depends on whether it parked
    // first. The parked case is pinned deterministically by the library's own suite
    // (ffi/tests/it/dispatch_server.rs, feature close-race-fixture).
    let reactor = Reactor::new();
    let (server, channel, _connection, _nodes) = pair(&reactor, &[("receive", "client_stream")]);
    let (_call, id) = open_stream(&channel, &server);
    let (started_send, started) = std::sync::mpsc::channel();
    let reader = {
        let server = server.clone();
        thread::spawn(move || {
            started_send.send(()).unwrap();
            server.dispatch_recv(id, sys::ASTER_TIMEOUT_INFINITE)
        })
    };
    started
        .recv_timeout(HANG_GUARD)
        .expect("the reader started");
    server
        .destroy()
        .expect("destroy returns without waiting for the reader");
    // No cancel from the peer: the destroy alone ends the read.
    match reader.join().unwrap() {
        Err(error) if error.status == Status::Cancelled => {
            assert!(error.to_string().contains("server closed"), "{error}")
        }
        Err(error) => assert_eq!(error.status, Status::NotFound, "{error}"),
        other => panic!("a read that lost to the destroy ended with {other:?}"),
    }
}

#[test]
fn a_selected_channel_reports_its_selection_through_the_new_function() {
    let reactor = Reactor::new();
    let target = reactor.node();
    let client = reactor.node();
    let addr = reactor.address(&target);
    let direct = format!(
        "[\"{}\"]",
        String::from_utf8(addr.direct_addresses[0].clone()).unwrap()
    );
    let ticket = crate::abi::generated::ticket_encode(
        &addr.endpoint_id,
        b"",
        direct.as_bytes(),
        b"open",
        b"",
    )
    .expect("ticket");
    let mut config = super::support::owned_config();
    let json = format!(
        r#"{{"endpoint_addrs":["{}"],"retry":{{"attempt_timeout_ms":500}}}}"#,
        String::from_utf8(ticket).unwrap()
    );
    crate::abi::generated::config_set_connect(&mut config, json.as_bytes()).expect("connect");
    let channel = client.channel_select(&config).expect("channel");

    let report = channel
        .selection_report(
            b"example.Echo",
            b"",
            sys::ASTER_SELECTION_REPORT_TARGET | sys::ASTER_SELECTION_REPORT_CONNECTED,
        )
        .expect("report");
    let text = String::from_utf8_lossy(&report);
    assert!(
        text.contains("static") && text.contains("example.Echo"),
        "{text}"
    );
    // The leased buffer was copied and released: a second report is as good as the first.
    assert!(channel
        .selection_report(b"example.Echo", b"", sys::ASTER_SELECTION_REPORT_TARGET)
        .is_ok());
    let error = channel
        .selection_report(b"example.Echo", b"", 0)
        .unwrap_err();
    assert_eq!(error.status, Status::InvalidArgument);
}
