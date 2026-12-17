//! Network paths of a connection: [`PathInfo`] and [`PathRemote`], read from the library's
//! `aster_path_list_t` (`aster_connection_selected_path`).
//!
//! [`PathInfo`] has no `stats` field: the library reports the kind, the remote, the selected
//! flag and the RTT, and no transport counters.

use std::net::{IpAddr, SocketAddr};

use aster_sys as sys;

/// The remote address of a single network path.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PathRemote {
    /// A direct UDP path to the peer's socket address.
    Direct(SocketAddr),
    /// A relay path via this relay URL. The peer's own IP is not visible.
    Relay(String),
    /// A custom or future transport; carries the library's description.
    Other(String),
}

/// One network path of a connection at one instant.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PathInfo {
    /// The remote address of this path.
    pub remote: PathRemote,
    /// Whether this path currently carries application data.
    pub is_selected: bool,
    /// RTT estimate for this path in microseconds. `None` if not yet measured.
    pub rtt_micros: Option<u64>,
}

/// Read `len` bytes the library lent for as long as its path list lives.
///
/// # Safety
/// `bytes` is a view the library filled (`{NULL, 0}` or a pointer into the list's storage).
unsafe fn text(bytes: sys::aster_bytes_t) -> String {
    if bytes.ptr.is_null() || bytes.len == 0 {
        return String::new();
    }
    // SAFETY: the caller's contract: the view is live while the list is.
    String::from_utf8_lossy(unsafe { std::slice::from_raw_parts(bytes.ptr, bytes.len) })
        .into_owned()
}

impl PathInfo {
    /// Copy every entry of `list` (the caller keeps the list and releases it).
    pub(crate) fn from_list(list: &sys::aster_path_list_t) -> Vec<PathInfo> {
        if list.items.is_null() || list.len == 0 {
            return Vec::new();
        }
        // SAFETY: the library filled `items`/`len`; the entries stay valid until the list is
        // released, which the caller does after this copy.
        let items = unsafe { std::slice::from_raw_parts(list.items, list.len) };
        items
            .iter()
            .map(|item| {
                // SAFETY: the views point into the list's storage (see `text`).
                let remote = unsafe {
                    match item.path_kind {
                        sys::ASTER_PATH_KIND_DIRECT => text(item.peer_host)
                            .parse::<IpAddr>()
                            .map(|ip| PathRemote::Direct(SocketAddr::new(ip, item.peer_port)))
                            .unwrap_or_else(|_| PathRemote::Other(text(item.peer_host))),
                        sys::ASTER_PATH_KIND_RELAY => PathRemote::Relay(text(item.relay_url)),
                        _ => PathRemote::Other(text(item.other)),
                    }
                };
                PathInfo {
                    remote,
                    is_selected: item.is_selected != 0,
                    rtt_micros: (item.rtt_micros != u64::MAX).then_some(item.rtt_micros),
                }
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bytes(text: &'static str) -> sys::aster_bytes_t {
        sys::aster_bytes_t {
            ptr: text.as_ptr(),
            len: text.len(),
        }
    }

    #[test]
    fn a_list_reads_each_kind_and_an_unmeasured_rtt() {
        let none = sys::aster_bytes_t {
            ptr: std::ptr::null(),
            len: 0,
        };
        let item = |kind, selected, port, host, relay, other, rtt| sys::aster_path_info_t {
            struct_size: std::mem::size_of::<sys::aster_path_info_t>() as u32,
            path_kind: kind,
            is_selected: selected,
            peer_port: port,
            _pad: 0,
            peer_host: host,
            relay_url: relay,
            other,
            rtt_micros: rtt,
        };
        let items = [
            item(
                sys::ASTER_PATH_KIND_DIRECT,
                1,
                4433,
                bytes("127.0.0.1"),
                none,
                none,
                250,
            ),
            item(
                sys::ASTER_PATH_KIND_DIRECT,
                0,
                9,
                bytes("::1"),
                none,
                none,
                u64::MAX,
            ),
            item(
                sys::ASTER_PATH_KIND_RELAY,
                0,
                0,
                none,
                bytes("https://relay.example"),
                none,
                7,
            ),
            item(
                sys::ASTER_PATH_KIND_OTHER,
                0,
                0,
                none,
                none,
                bytes("custom"),
                u64::MAX,
            ),
            item(
                sys::ASTER_PATH_KIND_DIRECT,
                0,
                1,
                bytes("not an ip"),
                none,
                none,
                1,
            ),
        ];
        let list = sys::aster_path_list_t {
            struct_size: std::mem::size_of::<sys::aster_path_list_t>() as u32,
            _pad: 0,
            items: items.as_ptr(),
            len: items.len(),
            storage: std::ptr::null_mut(),
        };
        let paths = PathInfo::from_list(&list);
        assert_eq!(
            paths,
            [
                PathInfo {
                    remote: PathRemote::Direct("127.0.0.1:4433".parse().unwrap()),
                    is_selected: true,
                    rtt_micros: Some(250),
                },
                PathInfo {
                    remote: PathRemote::Direct("[::1]:9".parse().unwrap()),
                    is_selected: false,
                    rtt_micros: None,
                },
                PathInfo {
                    remote: PathRemote::Relay("https://relay.example".into()),
                    is_selected: false,
                    rtt_micros: Some(7),
                },
                PathInfo {
                    remote: PathRemote::Other("custom".into()),
                    is_selected: false,
                    rtt_micros: None,
                },
                // A host that is not an address is kept as text, never dropped or guessed.
                PathInfo {
                    remote: PathRemote::Other("not an ip".into()),
                    is_selected: false,
                    rtt_micros: Some(1),
                },
            ]
        );
        let empty = sys::aster_path_list_t {
            items: std::ptr::null(),
            len: 0,
            ..list
        };
        assert!(PathInfo::from_list(&empty).is_empty());
    }
}
