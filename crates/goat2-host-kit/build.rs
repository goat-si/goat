fn main() {
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("macos") {
        cc::Build::new()
            .file("src/pressure_events_macos.m")
            .flag("-fobjc-arc")
            .flag("-fblocks")
            .compile("goat2_pressure_events");
        println!("cargo:rustc-link-lib=framework=Foundation");
        println!("cargo:rustc-link-lib=framework=IOKit");
        println!("cargo:rerun-if-changed=src/pressure_events_macos.m");
    }
}
