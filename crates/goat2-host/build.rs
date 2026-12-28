fn main() {
    println!("cargo:rerun-if-changed=windows.manifest");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows")
        && std::env::var("CARGO_CFG_TARGET_ENV").as_deref() == Ok("msvc")
    {
        let dir = std::env::var("CARGO_MANIFEST_DIR").expect("Cargo package directory");
        println!("cargo:rustc-link-arg-bin=goat2-host=/MANIFEST:EMBED");
        println!("cargo:rustc-link-arg-bin=goat2-host=/MANIFESTINPUT:{dir}/windows.manifest");
    }
    // The macOS release keeps goat2-host's debug symbols (.github/workflows/goat2-release.yml, desktop_mac). kache links
    // every macOS program with -oso_prefix <profile folder>, which shortens the object paths in the debug map to
    // "deps/...". For split-debuginfo=packed, rustc runs dsymutil itself, from a folder where those paths do not exist, so
    // the .dSYM got names but no lines, without an error. kache adds no prefix when the link already has one, and this one
    // matches no path, so the object paths stay whole. The shipped program is stripped and keeps its size.
    // scripts/release/check-host-dsym.sh fails a release whose symbols have no lines.
    println!("cargo:rerun-if-env-changed=GOAT2_KEEP_HOST_DSYM");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("macos")
        && std::env::var("GOAT2_KEEP_HOST_DSYM").as_deref() == Ok("1")
    {
        println!("cargo:rustc-link-arg-bin=goat2-host=-Wl,-oso_prefix,/goat2-no-prefix/");
    }
}
