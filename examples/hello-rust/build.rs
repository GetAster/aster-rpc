// build.rs
fn main() {
    let target = std::env::var("TARGET").unwrap();
    // Windows finds the DLL beside the executable, or on PATH.
    if target.contains("windows") {
        return;
    }
    // A deployed program: the library in the executable's own directory.
    let beside = if target.contains("apple") { "@executable_path" } else { "$ORIGIN" };
    println!("cargo:rustc-link-arg=-Wl,-rpath,{beside}");
    // During development: the copy aster-sys downloaded for this build.
    if let Ok(dir) = std::env::var("DEP_ASTER_TRANSPORT_FFI_LIB_DIR") {
        println!("cargo:rustc-link-arg=-Wl,-rpath,{dir}");
    }
}
