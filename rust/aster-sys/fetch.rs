// Finding, downloading and verifying the prebuilt library. Shared by
// build.rs and tests/fetch.rs; std only, with curl and tar from the system.

use std::fmt;
use std::path::{Path, PathBuf};
use std::process::Command;

/// The files a target links: the shared library, and on Windows the import
/// library the linker needs. `rid` names the published archive, for the
/// targets Aster publishes a library for.
pub struct TargetFiles {
    pub rid: Option<&'static str>,
    pub library: &'static str,
    pub import_library: Option<&'static str>,
    /// The name `cargo:rustc-link-lib=dylib=` takes.
    pub link_name: &'static str,
}

/// Every target has file names (a library from `ASTER_LIBRARY_DIR` links on
/// any of them); only the published ones have a `rid`.
pub fn target_files(target: &str) -> TargetFiles {
    let rid = match target {
        "x86_64-unknown-linux-gnu" => Some("linux-x64"),
        "aarch64-unknown-linux-gnu" => Some("linux-arm64"),
        "aarch64-apple-darwin" => Some("osx-arm64"),
        "x86_64-pc-windows-msvc" => Some("win-x64"),
        _ => None,
    };
    let unix = |library| TargetFiles {
        rid,
        library,
        import_library: None,
        link_name: "aster_transport_ffi",
    };
    if target.contains("windows") {
        TargetFiles {
            rid,
            library: "aster_transport_ffi.dll",
            import_library: Some("aster_transport_ffi.dll.lib"),
            link_name: "aster_transport_ffi.dll",
        }
    } else if target.contains("apple") {
        unix("libaster_transport_ffi.dylib")
    } else {
        unix("libaster_transport_ffi.so")
    }
}

pub fn archive_name(rid: &str) -> String {
    format!("libaster_transport_ffi-{rid}.tar.gz")
}

#[derive(Debug)]
pub enum FetchError {
    /// No published library for this target or this crate version.
    NotPinned { target: String },
    /// The release is no longer served (unpinned releases are pruned to the
    /// newest few; a release a published crate pins is kept); `newest` is what
    /// `latest.json` names, when it could be read.
    Pruned {
        release: String,
        url: String,
        newest: Option<String>,
    },
    /// The download failed for another reason.
    Download { url: String, detail: String },
    /// The archive's bytes are not the pinned ones.
    Checksum {
        url: String,
        expected: String,
        actual: String,
    },
    /// The archive lacks a file the target needs.
    MissingFile { file: String },
    /// `ASTER_LIBRARY_DIR` lacks a file the target needs.
    LibraryDir { dir: PathBuf, file: String },
    /// curl or tar could not run.
    Tool { tool: &'static str, detail: String },
}

const OVERRIDE: &str =
    "set ASTER_LIBRARY_DIR to a directory holding the Aster library for this target";

impl fmt::Display for FetchError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NotPinned { target } => write!(
                f,
                "aster-sys: this version pins no prebuilt Aster library for {target}; {OVERRIDE}"
            ),
            Self::Pruned { release, url, newest } => {
                write!(
                    f,
                    "aster-sys: Aster library release {release} is no longer served ({url}): \
                     only the newest releases are kept"
                )?;
                match newest {
                    Some(newest) => write!(
                        f,
                        ". The newest is {newest}: upgrade aster-sys to a version that pins it, or {OVERRIDE}"
                    ),
                    None => write!(f, ". Upgrade aster-sys, or {OVERRIDE}"),
                }
            }
            Self::Download { url, detail } => {
                write!(f, "aster-sys: downloading {url} failed: {detail}; {OVERRIDE}")
            }
            Self::Checksum { url, expected, actual } => write!(
                f,
                "aster-sys: {url} has SHA-256 {actual}, but this version pins {expected}; refusing to link it"
            ),
            Self::MissingFile { file } => {
                write!(f, "aster-sys: the downloaded archive has no {file}")
            }
            Self::LibraryDir { dir, file } => write!(
                f,
                "aster-sys: ASTER_LIBRARY_DIR={} has no {file}",
                dir.display()
            ),
            Self::Tool { tool, detail } => write!(
                f,
                "aster-sys: running {tool} failed: {detail}; install {tool}, or {OVERRIDE}"
            ),
        }
    }
}

/// Check that `dir` holds what the target links.
pub fn check_dir(dir: &Path, files: &TargetFiles) -> Result<(), FetchError> {
    for file in std::iter::once(files.library).chain(files.import_library) {
        if !dir.join(file).is_file() {
            return Err(FetchError::LibraryDir {
                dir: dir.to_path_buf(),
                file: file.into(),
            });
        }
    }
    Ok(())
}

/// curl's protocol restriction for `url`: HTTPS only, except plain HTTP to
/// the loopback address (the tests' fixture server).
fn protocols(url: &str) -> &'static str {
    if url.starts_with("http://127.0.0.1:") {
        "=http"
    } else {
        "=https"
    }
}

/// Download `url` to `dest`; `Ok(None)` for a 404.
fn download(url: &str, dest: &Path) -> Result<Option<()>, FetchError> {
    let output = Command::new("curl")
        .args(["--silent", "--show-error", "--location", "--retry", "3"])
        .args(["--connect-timeout", "30", "--max-time", "300"])
        .args(["--proto", protocols(url), "--proto-redir", protocols(url)])
        .args(["--write-out", "%{http_code}", "--output"])
        .arg(dest)
        .arg(url)
        .output()
        .map_err(|e| FetchError::Tool {
            tool: "curl",
            detail: e.to_string(),
        })?;
    let code = String::from_utf8_lossy(&output.stdout).trim().to_string();
    if !output.status.success() {
        return Err(FetchError::Download {
            url: url.into(),
            detail: String::from_utf8_lossy(&output.stderr).trim().to_string(),
        });
    }
    match code.as_str() {
        "200" => Ok(Some(())),
        "404" => Ok(None),
        other => Err(FetchError::Download {
            url: url.into(),
            detail: format!("HTTP {other}"),
        }),
    }
}

/// The release `latest.json` names (`"version": "…"`), if it can be read.
fn newest(base_url: &str, scratch: &Path) -> Option<String> {
    let path = scratch.join("latest.json");
    download(&format!("{base_url}/latest.json"), &path).ok()??;
    let text = std::fs::read_to_string(path).ok()?;
    let rest = &text[text.find("\"version\"")? + "\"version\"".len()..];
    let rest = &rest[rest.find('"')? + 1..];
    Some(rest[..rest.find('"')?].to_string())
}

/// Download the pinned archive into `out_dir`, verify its SHA-256, and
/// unpack it; returns the directory holding the library.
pub fn fetch(
    base_url: &str,
    release: &str,
    archive: &str,
    sha256: &str,
    files: &TargetFiles,
    out_dir: &Path,
    digest: impl Fn(&[u8]) -> String,
) -> Result<PathBuf, FetchError> {
    let url = format!("{base_url}/{release}/{archive}");
    let path = out_dir.join(archive);
    if download(&url, &path)?.is_none() {
        return Err(FetchError::Pruned {
            release: release.into(),
            url,
            newest: newest(base_url, out_dir),
        });
    }
    let bytes = std::fs::read(&path).map_err(|e| FetchError::Download {
        url: url.clone(),
        detail: e.to_string(),
    })?;
    let actual = digest(&bytes);
    if !actual.eq_ignore_ascii_case(sha256) {
        let _ = std::fs::remove_file(&path);
        return Err(FetchError::Checksum {
            url,
            expected: sha256.into(),
            actual,
        });
    }
    let dir = out_dir.join("aster-library");
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).map_err(|e| FetchError::Tool {
        tool: "tar",
        detail: e.to_string(),
    })?;
    // Relative paths: GNU tar under a Windows POSIX shell reads `C:` as a
    // remote host.
    let status = Command::new("tar")
        .current_dir(out_dir)
        .arg("-xzf")
        .arg(archive)
        .arg("-C")
        .arg("aster-library")
        .status()
        .map_err(|e| FetchError::Tool {
            tool: "tar",
            detail: e.to_string(),
        })?;
    if !status.success() {
        return Err(FetchError::Tool {
            tool: "tar",
            detail: format!("exit {status}"),
        });
    }
    for file in std::iter::once(files.library).chain(files.import_library) {
        if !dir.join(file).is_file() {
            return Err(FetchError::MissingFile { file: file.into() });
        }
    }
    Ok(dir)
}
