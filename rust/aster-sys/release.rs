// The Aster library release these bindings link, and each target's archive
// checksum. Written by aster-sys/pin-release.py from a release receipt; a
// build verifies the download against these before linking.

/// Where releases are served: `<BASE_URL>/<RELEASE>/<archive>`, and
/// `<BASE_URL>/latest.json` names the newest release still served.
pub const BASE_URL: &str = "https://downloads.getaster.now/aster-ffi";

/// The pinned release, or `None` before one is published: a build then
/// needs `ASTER_LIBRARY_DIR`.
pub const RELEASE: Option<&str> = Some("0.3.2575");

/// `(Rust target, archive file name, archive SHA-256)`.
pub const ARCHIVES: &[(&str, &str, &str)] = &[
    ("x86_64-unknown-linux-gnu", "libaster_transport_ffi-linux-x64.tar.gz", "27886c19625911f1ce2dbc1f6b5afc92f44ba7db1deafd56f87760e452696265"),
    ("aarch64-unknown-linux-gnu", "libaster_transport_ffi-linux-arm64.tar.gz", "3d13862001dc1a48465d9246c9fc3af3bb56cb565cb43edda560c304f5670999"),
    ("aarch64-apple-darwin", "libaster_transport_ffi-osx-arm64.tar.gz", "0e626c84044ea03a9ea14025b1eafd1ea2dcfcb7ad5463e7c1a655e5208c7375"),
    ("x86_64-pc-windows-msvc", "libaster_transport_ffi-win-x64.tar.gz", "fb4ee9fe318b271772d4b5caba0befaa07b41d1d51dd3eb097e74163d9dbfd84"),
];
