use std::env;
use std::fs;
use std::path::PathBuf;

fn main() {
    let out = PathBuf::from(env::var_os("OUT_DIR").expect("OUT_DIR must be set"));
    // Not named `memory.x` in this directory: the linker looks in its working
    // directory before the search path and would always pick that one.
    let memory = if env::var_os("CARGO_FEATURE_XIAO_BLE").is_some() {
        "memory/xiao_ble.x"
    } else {
        "memory/nice_nano.x"
    };
    fs::copy(memory, out.join("memory.x")).expect("copy memory.x");
    println!("cargo:rustc-link-search={}", out.display());
    println!("cargo:rerun-if-changed=memory");
}
