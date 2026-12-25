fn main() {
    println!("cargo:rerun-if-changed=deploy/Info.plist");
    // macOS chiude i programmi che usano microfono o webcam senza dire perché.
    if std::env::var("CARGO_CFG_TARGET_OS").is_ok_and(|o| o == "macos") {
        let dir = std::env::var("CARGO_MANIFEST_DIR").unwrap();
        println!("cargo:rustc-link-arg-bins=-Wl,-sectcreate,__TEXT,__info_plist,{dir}/deploy/Info.plist");
    }
}
