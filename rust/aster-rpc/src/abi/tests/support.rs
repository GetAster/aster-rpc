//! A test-only reactor: one thread polls the runtime's events and routes each to the
//! test that started its operation, by `user_data`.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{mpsc, Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::Duration;

use aster_sys as sys;

use crate::abi::core::{ready, Operation, Owned, Result, Runtime};
use crate::abi::generated::{config_init, Connection, Node, Server, ServerBuilder};
use crate::abi::manual::{poll_events, release_event_buffer, NodeAddr};

/// How long a test waits for a result before it reports the hang.
pub(super) const HANG_GUARD: Duration = Duration::from_secs(30);

/// A completed operation, copied out of the library's event.
#[derive(Debug)]
pub(super) struct Event {
    pub(super) kind: u32,
    pub(super) status: u32,
    pub(super) handle: u64,
    pub(super) related: u64,
    pub(super) data: Vec<u8>,
}

type Routes = Arc<Mutex<HashMap<u64, mpsc::Sender<Event>>>>;

pub(super) struct Reactor {
    pub(super) rt: Runtime,
    routes: Routes,
    next: AtomicU64,
    stop: Arc<AtomicBool>,
    poller: Option<JoinHandle<()>>,
}

impl Reactor {
    pub(super) fn new() -> Self {
        let rt = Runtime::new(2).expect("runtime");
        let routes: Routes = Arc::default();
        let stop = Arc::new(AtomicBool::new(false));
        let poller = {
            let (core, routes, stop) = (rt.core.clone(), routes.clone(), stop.clone());
            thread::spawn(move || {
                while !stop.load(Ordering::Acquire) {
                    for ev in poll_events(core.id(), 32, 25) {
                        let data = if ev.data_ptr.is_null() || ev.data_len == 0 {
                            Vec::new()
                        } else {
                            // SAFETY: the library keeps `data_len` bytes at `data_ptr` until the
                            // event's buffer is released, which happens after this copy.
                            unsafe { std::slice::from_raw_parts(ev.data_ptr, ev.data_len) }.to_vec()
                        };
                        if ev.buffer != 0 {
                            release_event_buffer(core.id(), ev.buffer);
                        }
                        let route = routes.lock().unwrap().remove(&ev.user_data);
                        if let Some(route) = route {
                            let _ = route.send(Event {
                                kind: ev.kind,
                                status: ev.status,
                                handle: ev.handle,
                                related: ev.related,
                                data,
                            });
                        }
                    }
                }
            })
        };
        Self {
            rt,
            routes,
            next: AtomicU64::new(1),
            stop,
            poller: Some(poller),
        }
    }

    /// Start an operation with `start(user_data)` and wait for its event.
    pub(super) fn run(&self, start: impl FnOnce(u64) -> Result<Operation>) -> Event {
        let id = self.next.fetch_add(1, Ordering::Relaxed);
        let (send, receive) = mpsc::channel();
        self.routes.lock().unwrap().insert(id, send);
        start(id).expect("the operation starts");
        receive
            .recv_timeout(HANG_GUARD)
            .expect("the operation never completed")
    }

    /// A loopback node that serves `aster/1`.
    pub(super) fn node(&self) -> Node {
        let mut config = owned_config();
        let alpn: &'static [sys::aster_bytes_t] = Box::leak(Box::new([view(b"aster/1")]));
        // SAFETY: only caller-set views are written (relay mode, bind address, ALPNs), all of
        // `'static` data; the library copies them at `node_start`.
        unsafe {
            let fields = config.fields_mut();
            fields.relay_mode = sys::ASTER_RELAY_MODE_DISABLED;
            fields.bind_addr = view(b"127.0.0.1:0");
            fields.alpns = sys::aster_bytes_list_t {
                items: alpn.as_ptr(),
                len: 1,
            };
        }
        let event = self.run(|id| self.rt.node_start(Some(&config), None, id));
        assert_eq!(event.kind, sys::ASTER_EVENT_NODE_CREATED, "{event:?}");
        assert_eq!(event.status, 0, "{event:?}");
        Node::from_raw(self.rt.core.clone(), event.handle)
    }

    /// `node`'s address, once it has a direct one.
    pub(super) fn address(&self, node: &Node) -> NodeAddr {
        loop {
            let addr = node.addr_info().expect("address");
            if !addr.direct_addresses.is_empty() {
                return addr;
            }
            thread::yield_now();
        }
    }

    /// A connection from `from` to `to`'s `aster/1` address.
    pub(super) fn connect(&self, from: &Node, to: &Node) -> Connection {
        let addr = self.address(to);
        let direct: Vec<sys::aster_bytes_t> =
            addr.direct_addresses.iter().map(|a| view(a)).collect();
        let native = sys::aster_node_addr_t {
            endpoint_id: view(&addr.endpoint_id),
            relay_url: view(addr.relay_url.as_deref().unwrap_or(&[])),
            direct_addresses: sys::aster_bytes_list_t {
                items: direct.as_ptr(),
                len: direct.len(),
            },
        };
        let config = sys::aster_connect_config_t {
            struct_size: std::mem::size_of::<sys::aster_connect_config_t>() as u32,
            flags: 0,
            node_id: view(&addr.endpoint_id),
            alpn: view(b"aster/1"),
            addr: &native,
        };
        let event = self.run(|id| from.connect(&config, id));
        assert_eq!(event.kind, sys::ASTER_EVENT_CONNECTED, "{event:?}");
        assert_eq!(event.status, 0, "{event:?}");
        Connection::from_raw(self.rt.core.clone(), event.handle)
    }

    /// A started server on `node` serving one service whose methods are `methods`
    /// (`(name, pattern)`); every hash is a placeholder because the server does not
    /// decode payloads.
    pub(super) fn server(
        &self,
        node: &Node,
        service: &str,
        methods: &[(&str, &str)],
    ) -> Arc<Server> {
        let hash = "b3".repeat(32);
        let methods: Vec<String> = methods
            .iter()
            .map(|(name, pattern)| {
                format!(r#"{{"name":"{name}","pattern":"{pattern}","request":{{"hash":"{hash}"}},"response":{{"hash":"{hash}"}}}}"#)
            })
            .collect();
        let json = format!(
            r#"{{"name":"{service}","version":1,"methods":[{}]}}"#,
            methods.join(",")
        );
        let builder: ServerBuilder = node.server_builder_new().expect("builder");
        builder
            .set_option(sys::ASTER_SERVER_OPTION_BUILTIN_NODE_INFO, 0)
            .expect("option");
        builder.add_service_json(json.as_bytes()).expect("service");
        Arc::new(self.rt.server_start(builder, 64).expect("server"))
    }
}

impl Drop for Reactor {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        if let Some(poller) = self.poller.take() {
            let _ = poller.join();
        }
    }
}

/// The library's view of a static byte string.
pub(super) fn view(bytes: &[u8]) -> sys::aster_bytes_t {
    sys::aster_bytes_t {
        ptr: bytes.as_ptr(),
        len: bytes.len(),
    }
}

/// A call as the server sees it.
#[derive(Debug)]
pub(super) struct Incoming {
    pub(super) call_id: u64,
    pub(super) request: Vec<u8>,
}

/// The next `CALL` event of `server`.
pub(super) fn next_call(server: &Server) -> Incoming {
    let deadline = std::time::Instant::now() + HANG_GUARD;
    loop {
        assert!(
            std::time::Instant::now() < deadline,
            "no call reached the server"
        );
        for ev in server.poll(8, 50) {
            if ev.kind == sys::ASTER_DISPATCH_EVENT_CALL as u8 {
                let request = if ev.request_ptr.is_null() || ev.request_len == 0 {
                    Vec::new()
                } else {
                    // SAFETY: the event's buffer holds `request_len` bytes at `request_ptr` until
                    // it is released below.
                    unsafe { std::slice::from_raw_parts(ev.request_ptr, ev.request_len as usize) }
                        .to_vec()
                };
                if ev.buffer != 0 {
                    server.release_buffer(ev.buffer);
                }
                return Incoming {
                    call_id: ev.call_id,
                    request,
                };
            }
            if ev.buffer != 0 {
                server.release_buffer(ev.buffer);
            }
        }
    }
}

/// `aster_call_options_t` for `service.method`.
pub(super) fn options(
    service: &'static str,
    method: &'static str,
    session_id: u32,
) -> sys::aster_call_options_t {
    sys::aster_call_options_t {
        struct_size: std::mem::size_of::<sys::aster_call_options_t>() as u32,
        version: 1,
        deadline_ms: 30_000,
        service: view(service.as_bytes()),
        method: view(method.as_bytes()),
        session_id,
        ..Default::default()
    }
}

pub(super) fn owned_config() -> Owned<sys::aster_config_t> {
    ready().expect("the library is usable");
    config_init().expect("config")
}
