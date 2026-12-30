fn main() {
    println!("cargo:rustc-check-cfg=cfg(loader)");
    println!("cargo:rerun-if-changed=kernel.ld");
}
