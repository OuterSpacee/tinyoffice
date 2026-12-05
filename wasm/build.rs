//! A 16 MiB stack (the default is 1 MiB) so that recursive LAMBDA formulas
//! reach the same depth limit as in the native binary.

fn main() {
    if std::env::var("CARGO_CFG_TARGET_ARCH").as_deref() == Ok("wasm32") {
        println!("cargo:rustc-link-arg=-zstack-size={}", 16u32 << 20);
    }
}
