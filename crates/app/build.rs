fn main() {
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("android") {
        // Google Play requires 16 KB pages, and NDK 27 still defaults to 4 KB.
        println!("cargo:rustc-link-arg-cdylib=-Wl,-z,max-page-size=16384");
        // llama.cpp's debug info alone would make a test build about 200 MB.
        println!("cargo:rustc-link-arg-cdylib=-Wl,--strip-debug");
    }
    tauri_build::build();
}
