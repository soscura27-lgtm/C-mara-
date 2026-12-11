fn main() {
    let target_os = std::env::var("CARGO_CFG_TARGET_OS").unwrap_or_default();
    if target_os == "android" {
        for lib in ["EGL", "GLESv3", "camera2ndk", "mediandk", "aaudio", "jnigraphics", "android", "log"] {
            println!("cargo:rustc-link-lib=dylib={lib}");
        }
    }
    println!("cargo:rerun-if-changed=build.rs");
}
