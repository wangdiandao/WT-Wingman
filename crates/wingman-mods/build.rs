fn main() {
    // `unrar_sys` compiles the official UnRAR C++ sources, which reference Windows
    // `OpenProcessToken` and `Crypt*` APIs in `advapi32.lib` on MSVC targets.
    if std::env::var_os("CARGO_CFG_WINDOWS").is_some() {
        println!("cargo:rustc-link-lib=advapi32");
    }
    println!("cargo:rerun-if-changed=build.rs");
}
