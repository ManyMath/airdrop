// Link-time stripping that replaces cargo's post-link strip (see the
// [profile.release] comment in Cargo.toml). Apple's ld and GNU/lld pad the
// symbol tables correctly, llvm-objcopy does not.
fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    let vendor = std::env::var("CARGO_CFG_TARGET_VENDOR").unwrap_or_default();
    let os = std::env::var("CARGO_CFG_TARGET_OS").unwrap_or_default();
    if vendor == "apple" {
        // Drop local symbols; the exported C ABI stays.
        println!("cargo:rustc-link-arg-cdylib=-Wl,-x");
    } else if os == "linux" || os == "android" {
        // What strip = "debuginfo" used to remove on ELF targets.
        println!("cargo:rustc-link-arg-cdylib=-Wl,--strip-debug");
    }
    // Windows (MSVC) keeps debug info in the PDB, the DLL is unaffected.
}
