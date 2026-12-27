fn main() {
    // Explorer loads the COM entry points dynamically. Do not expose them
    // through an import library that client programs could link against.
    if std::env::var("CARGO_CFG_TARGET_ENV").as_deref() == Ok("msvc") {
        println!("cargo::rerun-if-changed=thumbnail.def");
        let root = std::env::var("CARGO_MANIFEST_DIR").unwrap();
        println!("cargo::rustc-link-arg-cdylib=/DEF:{root}/thumbnail.def");
    }
}
