fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    if std::env::var_os("CARGO_CFG_WINDOWS").is_some() {
        // Work around Rust 1.100 x86_64-pc-windows-msvc linker precedence (#165915)
        // where transitive windows-sys import libs bind std's WaitOnAddress to vertdll.dll
        // instead of api-ms-win-core-synch-l1-2-0.dll, causing 0xC0000005 on thread park.
        println!("cargo:rustc-link-lib=synchronization");
    }
}
