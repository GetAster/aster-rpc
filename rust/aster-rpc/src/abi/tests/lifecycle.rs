//! Ownership and close: what a drop releases, and what a closed runtime does to the handles
//! that outlive it.

use aster_sys as sys;

use crate::abi::core::Status;
use crate::abi::generated::Channel;

use super::support::{owned_config, Reactor};

#[test]
fn a_node_reports_its_identity_and_closes_by_operation() {
    let reactor = Reactor::new();
    let node = reactor.node();
    let id = node.id().expect("id");
    assert_eq!(id.len(), 64);
    assert!(id.iter().all(u8::is_ascii_hexdigit));
    let addr = reactor.address(&node);
    assert_eq!(addr.endpoint_id, id);
    let event = reactor.run(|user_data| node.close(user_data));
    assert_eq!(event.kind, sys::ASTER_EVENT_CLOSED, "{event:?}");
    assert_eq!(event.status, 0);
}

#[test]
fn a_document_value_is_written_and_read_back() {
    let reactor = Reactor::new();
    let node = reactor.node();
    let author = reactor.run(|id| node.docs_import_author(&[0x41; 32], id));
    assert_eq!(author.kind, sys::ASTER_EVENT_AUTHOR_CREATED, "{author:?}");
    let doc = reactor.run(|id| node.docs_import_write_namespace(&[0x42; 32], id));
    assert_eq!(doc.kind, sys::ASTER_EVENT_DOC_OPENED, "{doc:?}");
    let doc = crate::abi::generated::Doc::from_raw(reactor.rt.core.clone(), doc.handle);
    let set = reactor.run(|id| doc.set_bytes(&author.data, b"known", b"value", id));
    assert_eq!(set.kind, sys::ASTER_EVENT_DOC_SET, "{set:?}");
    let got = reactor.run(|id| doc.get_exact(&author.data, b"known", id));
    assert_eq!(
        (got.kind, got.status, got.data.as_slice()),
        (sys::ASTER_EVENT_DOC_GET, 0, b"value".as_slice())
    );
    // An absent key is NOT_FOUND on the same event kind, not an error of the call.
    let missing = reactor.run(|id| doc.get_exact(&author.data, b"absent", id));
    assert_eq!(
        (missing.kind, missing.status),
        (sys::ASTER_EVENT_DOC_GET, sys::ASTER_STATUS_NOT_FOUND),
        "{missing:?}"
    );
}

#[test]
fn handles_outlive_a_closed_runtime_without_crashing_and_fail_with_a_status() {
    let reactor = Reactor::new();
    let node = reactor.node();
    let listener = reactor.node();
    let connection = reactor.connect(&node, &listener);
    let channel: Channel = connection.channel_from_connection(None).expect("channel");
    let rt = reactor.rt.clone();

    rt.close().expect("close");
    // A second close is a no-op for this handle; the library already unregistered the runtime.
    rt.close().expect("close twice");
    // Calls on the closed runtime fail with a status, never a panic or a stale answer.
    let error = node.id().unwrap_err();
    assert!(
        matches!(
            error.status,
            Status::NotFound | Status::Cancelled | Status::AlreadyClosed
        ),
        "{error}"
    );
    let error = channel.connection().unwrap_err();
    assert!(!matches!(error.status, Status::Panic), "{error}");
    // Dropping every handle afterwards releases into a closed runtime: NOT_FOUND, ignored.
    drop((channel, connection, node, listener));
}

#[test]
fn a_handle_keeps_its_runtime_open_after_every_other_owner_is_gone() {
    let reactor = Reactor::new();
    let node = reactor.node();
    drop(reactor);
    // The node holds the runtime: it still answers, and the runtime closes with the node.
    assert_eq!(node.id().expect("open").len(), 64);
    drop(node);
}

#[test]
fn an_owned_config_can_be_released_while_its_node_runs() {
    // `aster_config_init` fills a struct whose storage `aster_config_release` frees; a started
    // node copied what it needed, so releasing right after the start is safe.
    let reactor = Reactor::new();
    let node = reactor.node();
    drop(owned_config());
    assert_eq!(node.id().unwrap().len(), 64);
}

#[test]
fn an_input_struct_with_no_size_is_sized_by_the_layer() {
    // An input struct versioned by `struct_size` that arrives with size 0 would be
    // INVALID_ARGUMENT at the library. The generated function sets the size on a copy, so
    // the call works, and the caller's value is left as it was.
    let mut config = owned_config();
    let metrics = sys::aster_metrics_config_t::default();
    assert_eq!(metrics.struct_size, 0);
    crate::abi::generated::config_set_metrics(&mut config, Some(&metrics))
        .expect("the layer sizes the input struct");
    assert_eq!(metrics.struct_size, 0, "the caller's struct is untouched");
    // A refusal the library makes for a real reason is still the library's: a size smaller
    // than any version it knows is not something this layer can produce, so nothing to
    // assert there; `None` is "nothing configured".
    crate::abi::generated::config_set_metrics(&mut config, None).expect("none is allowed");
}
