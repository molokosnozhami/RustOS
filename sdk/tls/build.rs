fn main() {
    println!("cargo:rustc-check-cfg=cfg(test_ca)");
    println!("cargo:rerun-if-env-changed=RUSTOS_TLS_TEST_CA");
    if let Some(path) = std::env::var_os("RUSTOS_TLS_TEST_CA") {
        assert!(std::path::Path::new(&path).is_absolute());
        println!("cargo:rustc-cfg=test_ca");
    }
}
