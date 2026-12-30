fn main() {
    println!("cargo::rustc-check-cfg=cfg(feature, values(\"bench\"))");
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../target/xr-preview/lib");
    println!("cargo::rustc-link-search=native={}", dir.display());
    println!(
        "cargo::rerun-if-changed={}",
        dir.join("libpdfium.so").display()
    );
}
