//! Finding the program to start on Windows, where std appends only `.exe` to a bare name.
//!
//! The usual Windows install, `npm i -g @openai/codex`, puts `codex`, `codex.cmd` and `codex.ps1`
//! (npm shims that start Node, which then starts the native binary) in `%APPDATA%\npm` on PATH, with
//! no `codex.exe` there, so a bare `codex` was never found (live on Windows 11, 2026-12-05:
//! "program not found"). A bare name is searched on PATH with each PATHEXT extension, in PATH order,
//! as v1 `packages/shared/src/shell.ts:378-423` (PATHEXT candidates) and `:778-850`
//! (`resolveSpawnCommand`, used for Codex by `apps/server/src/provider/CodexProvider.ts:423` and
//! `orchestration-v2/Adapters/CodexAppServerClientFactory.ts:86`) do at 905c3e48af9. Where v1 runs a
//! `.cmd` hit through cmd.exe, a hit beside Codex's npm package starts the package's native
//! `codex.exe` instead, so the app-server is GOAT's direct child. The places are those `bin/codex.js`
//! of `@openai/codex` 0.174.0 looks in (`<platform package>/vendor/<triple>/bin/codex.exe`, else the
//! package's own `vendor`), plus `vendor/<triple>/codex/codex.exe` of older packages.
//!
//! Pure: platform facts come in as arguments, so the tests run on any host against a fake tree.

use std::ffi::OsStr;
use std::path::{Path, PathBuf};

/// v1 `shell.ts:378-394`: PATHEXT upper-cased with a leading dot, duplicates dropped; unset or
/// empty is `.COM;.EXE;.BAT;.CMD`.
fn path_extensions(pathext: Option<&OsStr>) -> Vec<String> {
    let raw = pathext.map(OsStr::to_string_lossy).unwrap_or_default();
    let mut parsed: Vec<String> = Vec::new();
    for entry in raw.split(';') {
        let entry = entry.trim();
        if entry.is_empty() {
            continue;
        }
        let ext = if entry.starts_with('.') {
            entry.to_uppercase()
        } else {
            format!(".{}", entry.to_uppercase())
        };
        if !parsed.contains(&ext) {
            parsed.push(ext);
        }
    }
    if parsed.is_empty() {
        [".COM", ".EXE", ".BAT", ".CMD"].map(String::from).to_vec()
    } else {
        parsed
    }
}

/// The upper-cased extension of a file name (`.CMD`); a leading dot alone is none.
fn extension(name: &str) -> Option<String> {
    match name.rfind('.') {
        Some(0) | None => None,
        Some(i) => Some(name[i..].to_uppercase()),
    }
}

/// Codex's npm platform package and Rust target triple for a `std::env::consts::ARCH`.
fn codex_target(arch: &str) -> Option<(&'static str, &'static str)> {
    match arch {
        "x86_64" => Some(("codex-win32-x64", "x86_64-pc-windows-msvc")),
        "aarch64" => Some(("codex-win32-arm64", "aarch64-pc-windows-msvc")),
        _ => None,
    }
}

/// The native `codex.exe` of the `@openai/codex` package whose npm shims are in `shim_dir`.
fn npm_native_codex(
    shim_dir: &Path,
    arch: &str,
    is_file: &dyn Fn(&Path) -> bool,
) -> Option<PathBuf> {
    let (platform_package, triple) = codex_target(arch)?;
    let scope = shim_dir.join("node_modules").join("@openai");
    let package = scope.join("codex");
    let vendors = [
        // npm nests the optional platform package (0.174.0) or hoists it beside the package.
        package
            .join("node_modules")
            .join("@openai")
            .join(platform_package)
            .join("vendor"),
        scope.join(platform_package).join("vendor"),
        package.join("vendor"),
    ];
    vendors
        .iter()
        .flat_map(|vendor| {
            [
                vendor.join(triple).join("bin").join("codex.exe"),
                vendor.join(triple).join("codex").join("codex.exe"),
            ]
        })
        .find(|candidate| is_file(candidate))
}

/// The file to start for a bare `program` on Windows: the first PATH entry holding `program`
/// with a PATHEXT extension (or as named, when its own extension is one), extensions in PATHEXT
/// order. A script hit (`.cmd`, `.bat`, ...) beside Codex's npm package is the package's native
/// `codex.exe`; any other hit is itself (std starts `.cmd`/`.bat` through cmd.exe, as v1 did).
/// None: a program with a directory or drive, or found nowhere; the caller then hands std the
/// program as given.
pub fn resolve_windows_program(
    program: &Path,
    path: Option<&OsStr>,
    pathext: Option<&OsStr>,
    arch: &str,
    is_file: &dyn Fn(&Path) -> bool,
) -> Option<PathBuf> {
    let name = program.to_str()?;
    if name.is_empty() || name.contains(['/', '\\', ':']) {
        return None;
    }
    let extensions = path_extensions(pathext);
    // v1 shell.ts:396-423: each extension upper- and lower-cased (a case-sensitive folder).
    let candidates: Vec<String> = match extension(name) {
        Some(ext) if extensions.contains(&ext) => vec![name.to_owned()],
        _ => extensions
            .iter()
            .flat_map(|ext| {
                [
                    format!("{name}{ext}"),
                    format!("{name}{}", ext.to_lowercase()),
                ]
            })
            .collect(),
    };
    let path = path?.to_string_lossy().into_owned();
    for entry in path.split(';') {
        let entry = entry.trim().trim_matches('"');
        if entry.is_empty() {
            continue;
        }
        let dir = Path::new(entry);
        for candidate in &candidates {
            let hit = dir.join(candidate);
            if !is_file(&hit) {
                continue;
            }
            if matches!(extension(candidate).as_deref(), Some(".EXE" | ".COM")) {
                return Some(hit);
            }
            return Some(npm_native_codex(dir, arch, is_file).unwrap_or(hit));
        }
    }
    None
}

/// [resolve_windows_program] on this host: the child's PATH, this process's PATHEXT and arch.
pub fn resolve_on_host(program: &Path, path: Option<&OsStr>) -> Option<PathBuf> {
    let pathext = std::env::var_os("PATHEXT");
    resolve_windows_program(
        program,
        path,
        pathext.as_deref(),
        std::env::consts::ARCH,
        &|candidate: &Path| candidate.is_file(),
    )
}

#[cfg(test)]
#[path = "windows_program_tests.rs"]
mod tests;
