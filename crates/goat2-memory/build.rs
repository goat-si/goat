//! macOS with ONNX Runtime linked statically (`semantic-onnx` without `semantic-onnx-dynamic`): ORT's CoreML
//! objects call `__isPlatformVersionAtLeast` (Objective-C `@available`). Without LTO Rust's std supplies it as a
//! weak symbol; with the release profile's thin LTO (P4-F) rustc internalizes that copy, and rustc links with
//! `-nodefaultlibs`, so clang's runtime archive is not on the line and `goat2-host` fails to link. Linking
//! `libclang_rt.osx.a` here resolves it the way a clang link would; the archive only fills symbols still undefined.
use std::path::Path;
use std::process::Command;

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    let macos = std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("macos");
    let static_ort = std::env::var_os("CARGO_FEATURE_SEMANTIC_ONNX").is_some()
        && std::env::var_os("CARGO_FEATURE_SEMANTIC_ONNX_DYNAMIC").is_none();
    if !macos || !static_ort {
        return;
    }
    // The target's C compiler, as cc-rs picks it: CC_<target>, CC_<target_with_underscores>, CC, cc.
    let target = std::env::var("TARGET").unwrap_or_default();
    let names = [
        format!("CC_{target}"),
        format!("CC_{}", target.replace('-', "_")),
        "CC".to_owned(),
    ];
    for name in &names {
        println!("cargo:rerun-if-env-changed={name}");
    }
    let cc = names
        .iter()
        .find_map(|name| std::env::var(name).ok())
        .unwrap_or_else(|| "cc".to_owned());
    let archive = Command::new(&cc)
        .arg("-print-file-name=libclang_rt.osx.a")
        .output()
        .ok()
        .filter(|out| out.status.success())
        .map(|out| String::from_utf8_lossy(&out.stdout).trim().to_owned());
    match archive.as_deref().map(Path::new) {
        Some(path) if path.is_absolute() && path.is_file() => {
            let dir = path.parent().expect("an absolute file path has a parent");
            println!("cargo:rustc-link-search=native={}", dir.display());
            println!("cargo:rustc-link-lib=static=clang_rt.osx");
        }
        _ => println!(
            "cargo:warning=libclang_rt.osx.a not found through {cc}; a release (thin LTO) build with static ONNX Runtime may fail to link ___isPlatformVersionAtLeast"
        ),
    }
}
