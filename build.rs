fn main() {
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("android") {
        // Android 15+ 16 KB page-size compatibility (ELF LOAD p_align = 0x4000)
        println!("cargo:rustc-link-arg=-Wl,-z,max-page-size=16384");
        println!("cargo:rustc-link-arg=-Wl,-z,common-page-size=16384");
    }
    slint_build::compile("ui/main.slint").expect("Slint UI compilation failed");
}
