//! Linux with ONNX Runtime linked statically (`semantic-onnx` without `semantic-onnx-dynamic`): the prebuilt archive
//! needs glibc 2.38 or newer. src/static_ort_glibc.rs decides from this host's glibc whether the link would fail, and
//! the build then stops at once with a `cargo::error` naming `semantic-onnx-dynamic` (goat-si/goat#5544), instead of
//! failing to link after the whole crate graph compiled.
//!
//! macOS with ONNX Runtime linked statically (`semantic-onnx` without `semantic-onnx-dynamic`): ORT's CoreML
//! objects call `__isPlatformVersionAtLeast` (Objective-C `@available`). Without LTO Rust's std supplies it as a
//! weak symbol; with the release profile's thin LTO (P4-F) rustc internalizes that copy, and rustc links with
//! `-nodefaultlibs`, so clang's runtime archive is not on the line and `goat2-host` fails to link. Linking
//! `libclang_rt.osx.a` here resolves it the way a clang link would; the archive only fills symbols still undefined.
//! The archive is found in the Xcode developer folders without starting a process (spawn ratchets).
use std::path::{Path, PathBuf};

#[path = "src/static_ort_glibc.rs"]
mod static_ort_glibc;

fn developer_dirs() -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    if let Some(dir) = std::env::var_os("DEVELOPER_DIR") {
        dirs.push(PathBuf::from(dir));
    }
    // What `xcode-select -p` prints.
    if let Ok(dir) = std::fs::read_link("/var/db/xcode_select_link") {
        dirs.push(dir);
    }
    dirs.push("/Applications/Xcode.app/Contents/Developer".into());
    dirs.push("/Library/Developer/CommandLineTools".into());
    dirs
}

/// `<usr>/lib/clang/<version>/lib/darwin` holding the archive, newest clang version first.
fn runtime_dir(usr: &Path) -> Option<PathBuf> {
    let major = |dir: &Path| -> u32 {
        let name = dir.file_name().and_then(|n| n.to_str()).unwrap_or_default();
        name.split('.')
            .next()
            .and_then(|m| m.parse().ok())
            .unwrap_or(0)
    };
    std::fs::read_dir(usr.join("lib/clang"))
        .ok()?
        .flatten()
        .map(|entry| entry.path())
        .filter(|version| version.join("lib/darwin/libclang_rt.osx.a").is_file())
        .max_by_key(|version| major(version))
        .map(|version| version.join("lib/darwin"))
}

/// `gnu_get_libc_version()` of the host this script runs on; on a native build that is the C library the linker
/// uses. No process is started (spawn ratchets).
#[cfg(all(target_os = "linux", target_env = "gnu"))]
fn host_glibc_version() -> Option<String> {
    unsafe extern "C" {
        fn gnu_get_libc_version() -> *const std::ffi::c_char;
    }
    // SAFETY: glibc returns a pointer to its static, NUL-terminated version string.
    let version = unsafe { gnu_get_libc_version() };
    if version.is_null() {
        return None;
    }
    // SAFETY: the pointer is non-null, NUL-terminated and valid for the whole process.
    let version = unsafe { std::ffi::CStr::from_ptr(version) };
    version.to_str().ok().map(str::to_owned)
}

/// A host without glibc has no version to compare, so the check lets the build through.
#[cfg(not(all(target_os = "linux", target_env = "gnu")))]
fn host_glibc_version() -> Option<String> {
    None
}

/// Stops the build with `cargo::error` lines when it would link the static ONNX Runtime against a glibc too old for it.
fn refuse_static_ort_on_old_glibc() {
    let build = static_ort_glibc::static_ort_build_from_env(
        |name| std::env::var(name).ok(),
        host_glibc_version(),
    );
    // Only a build that would link the static archive depends on these variables; others need not rebuild for them.
    if build.semantic_onnx && !build.semantic_onnx_dynamic {
        for name in static_ort_glibc::WATCHED_ENV {
            println!("cargo:rerun-if-env-changed={name}");
        }
    }
    if let Some(lines) = static_ort_glibc::static_ort_glibc_error(&build) {
        for line in lines {
            println!("cargo::error={line}");
        }
    }
}

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=src/static_ort_glibc.rs");
    println!("cargo:rerun-if-env-changed=DEVELOPER_DIR");
    refuse_static_ort_on_old_glibc();
    let macos = std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("macos");
    let static_ort = std::env::var_os("CARGO_FEATURE_SEMANTIC_ONNX").is_some()
        && std::env::var_os("CARGO_FEATURE_SEMANTIC_ONNX_DYNAMIC").is_none();
    if !macos || !static_ort {
        return;
    }
    let found = developer_dirs().into_iter().find_map(|dev| {
        [
            dev.join("Toolchains/XcodeDefault.xctoolchain/usr"),
            dev.join("usr"),
        ]
        .iter()
        .find_map(|usr| runtime_dir(usr))
    });
    match found {
        Some(dir) => {
            println!("cargo:rustc-link-search=native={}", dir.display());
            println!("cargo:rustc-link-lib=static=clang_rt.osx");
        }
        None => println!(
            "cargo:warning=libclang_rt.osx.a not found in the Xcode developer folders; a release (thin LTO) build with static ONNX Runtime may fail to link ___isPlatformVersionAtLeast"
        ),
    }
}
