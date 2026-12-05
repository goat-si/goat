//! What a GOAT 2 server archive must hold and how its folder becomes a version folder.
//!
//! Mirrors `scripts/release/release-types.ts` `requiredServerArchiveEntries` (the packager, the
//! release verifier and both installers check that list; `install-goat2-server.sh` keeps it as
//! `linux_server_pieces` and `install-goat2-server.ps1` as `$windowsServerPieces`, and
//! `scripts/release/fetch-server-runtime.test.ts` keeps those equal to the TS list). This crate's
//! test [tests::the_required_entries_match_both_installers] keeps the Rust copy equal to both
//! installers, so a piece cannot go missing in one place only.
//!
//! goat2-host finds every piece beside itself (the helpers under the bundled Node, the MCP bridge,
//! screen cells, hc, the Pen 2 node goat2-pen), so the whole archive folder becomes the version
//! folder, as the installers do.

use std::fs;
use std::path::Path;

/// `GOAT2_CLI_BINARIES` (release-types.ts): the binaries of every server archive.
pub const CLI_BINARIES: [&str; 4] = [
    "goat2-host",
    "goat2",
    "goat2-acp-mcp-bridge",
    "goat2-screen-cell",
];
/// `GOAT2_SERVER_HELPERS` (release-types.ts): Node helpers the host runs beside itself.
const SERVER_HELPERS: [&str; 3] = ["engine-helper", "forge-helper", "browser-helper"];
/// `GOAT2_PEN_BINARY` (release-types.ts): the release-channel Pen 2 node every server archive
/// ships beside goat2-host (`.exe` on Windows).
pub const PEN_BINARY: &str = "goat2-pen";

/// Targets whose server archive bundles the pinned `cua-driver` files (`CUA_DRIVER_BUNDLE_PLATFORMS`,
/// scripts/release/server-archive-layout.ts). Linux needs a cua-driver-rs build within the glibc 2.28
/// release floor (scripts/release/verify-abi-floor.ts): goat-cu cua-driver-rs-v0.73.1-goat.3 and later.
pub const CUA_BUNDLED_OSES: [&str; 2] = ["linux", "windows"];
/// Linux `cua-driver` binaries and Wayland helper files (shipped only when [CUA_BUNDLED_OSES] has "linux").
pub const LINUX_CUA_ENTRIES: [&str; 5] = [
    "cua-driver",
    "cua-cursor-theme",
    "wayland-helper/install.sh",
    "wayland-helper/winrects@cua/metadata.json",
    "wayland-helper/winrects@cua/extension.js",
];
/// Windows `cua-driver` binaries shipped beside `goat2-host.exe`.
pub const WINDOWS_CUA_ENTRIES: [&str; 3] = [
    "cua-driver.exe",
    "cua-cursor-theme.exe",
    "cua-driver-uia.exe",
];

/// `requiredServerArchiveEntries` (release-types.ts) for Rust's `os` and `arch`
/// (`std::env::consts`), relative to the archive folder; folders end with `/`.
pub fn required_entries(os: &str, arch: &str) -> Option<Vec<String>> {
    let target = match (os, arch) {
        ("linux", "x86_64" | "aarch64") => "linux",
        ("windows", "x86_64" | "aarch64") => "windows",
        ("macos", "aarch64") => "macos",
        _ => return None,
    };
    let windows = target == "windows";
    let exe = if windows { ".exe" } else { "" };
    let mut entries: Vec<String> = CLI_BINARIES
        .iter()
        .map(|name| format!("{name}{exe}"))
        .collect();
    entries.push(format!("{PEN_BINARY}{exe}"));
    match target {
        "linux" => entries.push("libonnxruntime.so".to_owned()),
        "windows" => entries.push("onnxruntime.dll".to_owned()),
        _ => {}
    }
    entries.extend(
        [
            "LICENSE",
            "NOTICE",
            "runtime-manifest.json",
            "release-public-key.pem",
        ]
        .map(str::to_owned),
    );
    entries.push(
        if windows {
            "node/node.exe"
        } else {
            "node/bin/node"
        }
        .to_owned(),
    );
    entries.push("node/LICENSE".to_owned());
    for helper in SERVER_HELPERS {
        entries.push(format!("{helper}/package.json"));
        entries.push(format!("{helper}/dist/main.js"));
        entries.push(format!("{helper}/node_modules/"));
    }
    match target {
        "windows" => {
            entries.extend(
                [
                    "hc.exe",
                    "conpty/conpty.dll",
                    "conpty/x64/OpenConsole.exe",
                    "herdr-core/LICENSE",
                    "herdr-core/THIRD-PARTY-NOTICES/",
                ]
                .map(str::to_owned),
            );
            if CUA_BUNDLED_OSES.contains(&target) {
                entries.extend(WINDOWS_CUA_ENTRIES.map(str::to_owned));
            }
        }
        "linux" => {
            entries.extend(
                ["hc", "herdr-core/LICENSE", "herdr-core/THIRD-PARTY-NOTICES"].map(str::to_owned),
            );
            if CUA_BUNDLED_OSES.contains(&target) {
                entries.extend(LINUX_CUA_ENTRIES.map(str::to_owned));
            }
        }
        _ => entries.extend(
            ["hc", "herdr-core/LICENSE", "herdr-core/THIRD-PARTY-NOTICES"].map(str::to_owned),
        ),
    }
    if !(windows && arch == "aarch64") {
        entries.extend(
            [
                "speech-helper/package.json",
                "speech-helper/dist/main.js",
                "speech-helper/node_modules/",
            ]
            .map(str::to_owned),
        );
    }
    Some(entries)
}

/// [required_entries] for the machine this host runs on.
pub fn required_entries_here() -> Option<Vec<String>> {
    required_entries(std::env::consts::OS, std::env::consts::ARCH)
}

/// For tests that build update archives (here and in goat2-host's `goat2 update` tests): stubs of
/// every piece a server archive must hold on this machine beside goat2-host, in `folder` (the
/// sidecars, and on Linux and Windows every required entry; a folder entry gets one file). Every
/// stub is a runnable `#!/bin/sh` script that exits 0. Returns the top-level names written.
#[doc(hidden)]
pub fn write_test_server_pieces(folder: &Path) -> std::io::Result<Vec<String>> {
    let mut pieces = vec![
        "goat2-acp-mcp-bridge".to_owned(),
        "goat2-screen-cell".to_owned(),
    ];
    pieces.extend(required_entries_here().unwrap_or_default());
    let mut top: Vec<String> = Vec::new();
    for piece in pieces
        .iter()
        .filter(|piece| *piece != "goat2-host" && *piece != "goat2-host.exe")
    {
        let file = match piece.strip_suffix('/') {
            Some(dir) => folder.join(dir).join("pkg/index.js"),
            None => folder.join(piece),
        };
        fs::create_dir_all(file.parent().unwrap_or(folder))?;
        fs::write(&file, b"#!/bin/sh\nexit 0\n")?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&file, fs::Permissions::from_mode(0o755))?;
        }
        let first = piece.split('/').next().unwrap_or(piece).to_owned();
        if !top.contains(&first) {
            top.push(first);
        }
    }
    Ok(top)
}

/// Every entry is in `root`: a file is a regular file, a folder (`/` at the end) a folder; neither
/// may be a link. Err names the first missing piece.
pub fn check_required(root: &Path, entries: &[String]) -> Result<(), String> {
    for entry in entries {
        let (path, folder) = match entry.strip_suffix('/') {
            Some(folder) => (root.join(folder), true),
            None => (root.join(entry), false),
        };
        let present = fs::symlink_metadata(&path).is_ok_and(|meta| {
            !meta.file_type().is_symlink()
                && if folder {
                    meta.is_dir()
                } else {
                    meta.is_file()
                }
        });
        if !present {
            return Err(format!(
                "archive lacks {entry}; it is not a complete GOAT 2 server archive"
            ));
        }
    }
    Ok(())
}

/// Copy the folder `from` into the existing folder `to`: folders and regular files only (file
/// modes kept), any link or special file refused.
pub fn copy_tree(from: &Path, to: &Path) -> Result<(), String> {
    for entry in fs::read_dir(from).map_err(|e| e.to_string())? {
        let entry = entry.map_err(|e| e.to_string())?;
        let meta = fs::symlink_metadata(entry.path()).map_err(|e| e.to_string())?;
        let dest = to.join(entry.file_name());
        if meta.file_type().is_symlink() {
            return Err("unsafe archive entry".into());
        } else if meta.is_dir() {
            fs::create_dir(&dest).map_err(|e| e.to_string())?;
            copy_tree(&entry.path(), &dest)?;
        } else if meta.is_file() {
            fs::copy(entry.path(), &dest).map_err(|e| e.to_string())?;
        } else {
            return Err("unsafe archive entry".into());
        }
    }
    Ok(())
}

/// The first path (relative to the folders) where the two trees differ in names, kinds, file
/// bytes, execute bits (Unix) or link targets, either way (`diff -r` in install-goat2-server.sh,
/// plus the execute bits a program needs to run). None: the same tree.
pub fn first_difference(a: &Path, b: &Path) -> Result<Option<std::path::PathBuf>, String> {
    let names = |dir: &Path| -> Result<Vec<std::ffi::OsString>, String> {
        let mut names = fs::read_dir(dir)
            .map_err(|e| e.to_string())?
            .map(|entry| entry.map(|e| e.file_name()).map_err(|e| e.to_string()))
            .collect::<Result<Vec<_>, _>>()?;
        names.sort();
        Ok(names)
    };
    let a_names = names(a)?;
    let b_names = names(b)?;
    if let Some(name) = a_names
        .iter()
        .find(|name| !b_names.contains(name))
        .or_else(|| b_names.iter().find(|name| !a_names.contains(name)))
    {
        return Ok(Some(name.into()));
    }
    for name in a_names {
        let (pa, pb) = (a.join(&name), b.join(&name));
        let ma = fs::symlink_metadata(&pa).map_err(|e| e.to_string())?;
        let mb = fs::symlink_metadata(&pb).map_err(|e| e.to_string())?;
        if ma.is_dir()
            && mb.is_dir()
            && !ma.file_type().is_symlink()
            && !mb.file_type().is_symlink()
        {
            if let Some(inner) = first_difference(&pa, &pb)? {
                return Ok(Some(Path::new(&name).join(inner)));
            }
            continue;
        }
        let same = if ma.file_type().is_symlink() || mb.file_type().is_symlink() {
            ma.file_type().is_symlink()
                && mb.file_type().is_symlink()
                && fs::read_link(&pa).map_err(|e| e.to_string())?
                    == fs::read_link(&pb).map_err(|e| e.to_string())?
        } else {
            ma.is_file()
                && mb.is_file()
                && ma.len() == mb.len()
                && execute_bits(&ma) == execute_bits(&mb)
                && fs::read(&pa).map_err(|e| e.to_string())?
                    == fs::read(&pb).map_err(|e| e.to_string())?
        };
        if !same {
            return Ok(Some(name.into()));
        }
    }
    Ok(None)
}

/// A file's execute bits (none off Unix).
fn execute_bits(meta: &fs::Metadata) -> u32 {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        meta.permissions().mode() & 0o111
    }
    #[cfg(not(unix))]
    {
        let _ = meta;
        0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scripts() -> std::path::PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../scripts")
    }

    /// The pieces an installer lists in its quoted literal(s) after `start`, in order.
    fn installer_list(file: &str, start: &str, quote: char) -> Vec<String> {
        let text = fs::read_to_string(scripts().join(file)).unwrap();
        let line = text
            .lines()
            .find_map(|line| line.trim_start().strip_prefix(start))
            .unwrap_or_else(|| panic!("{file} lists {start}"));
        line.split(quote)
            .enumerate()
            .filter(|(i, _)| i % 2 == 1)
            .flat_map(|(_, quoted)| {
                quoted
                    .split_whitespace()
                    .map(str::to_owned)
                    .collect::<Vec<_>>()
            })
            .collect()
    }

    /// The Rust list equals what both installers check (and, through
    /// scripts/release/fetch-server-runtime.test.ts, release-types.ts).
    #[test]
    fn the_required_entries_match_both_installers() {
        let linux = installer_list("install-goat2-server.sh", "linux_server_pieces=", '\'');
        for arch in ["x86_64", "aarch64"] {
            assert_eq!(
                required_entries("linux", arch).unwrap(),
                linux,
                "linux {arch}"
            );
        }
        let windows = installer_list(
            "install-goat2-server.ps1",
            "$windowsServerPieces = @(",
            '\'',
        );
        let speech = installer_list("install-goat2-server.ps1", "$speechServerPieces = @(", '\'');
        for arch in ["x86_64", "aarch64"] {
            let mut expected = windows.clone();
            if arch == "x86_64" {
                expected.extend(speech.clone());
            }
            assert_eq!(
                required_entries("windows", arch).unwrap(),
                expected,
                "windows {arch}"
            );
        }
        let darwin = installer_list("install-goat2-server.sh", "darwin_server_pieces=", '\'');
        assert_eq!(
            required_entries("macos", "aarch64").unwrap(),
            darwin,
            "macos aarch64"
        );
        assert_eq!(required_entries("macos", "x86_64"), None);
    }

    #[test]
    fn the_required_entries_match_canonical_platform_lists() {
        let linux_expected = vec![
            "goat2-host",
            "goat2",
            "goat2-acp-mcp-bridge",
            "goat2-screen-cell",
            "goat2-pen",
            "libonnxruntime.so",
            "LICENSE",
            "NOTICE",
            "runtime-manifest.json",
            "release-public-key.pem",
            "node/bin/node",
            "node/LICENSE",
            "engine-helper/package.json",
            "engine-helper/dist/main.js",
            "engine-helper/node_modules/",
            "forge-helper/package.json",
            "forge-helper/dist/main.js",
            "forge-helper/node_modules/",
            "browser-helper/package.json",
            "browser-helper/dist/main.js",
            "browser-helper/node_modules/",
            "hc",
            "herdr-core/LICENSE",
            "herdr-core/THIRD-PARTY-NOTICES",
            "cua-driver",
            "cua-cursor-theme",
            "wayland-helper/install.sh",
            "wayland-helper/winrects@cua/metadata.json",
            "wayland-helper/winrects@cua/extension.js",
        ];
        let mut linux_expected = linux_expected;
        linux_expected.extend([
            "speech-helper/package.json",
            "speech-helper/dist/main.js",
            "speech-helper/node_modules/",
        ]);
        for arch in ["x86_64", "aarch64"] {
            assert_eq!(required_entries("linux", arch).unwrap(), linux_expected);
        }

        let windows_expected = vec![
            "goat2-host.exe",
            "goat2.exe",
            "goat2-acp-mcp-bridge.exe",
            "goat2-screen-cell.exe",
            "goat2-pen.exe",
            "onnxruntime.dll",
            "LICENSE",
            "NOTICE",
            "runtime-manifest.json",
            "release-public-key.pem",
            "node/node.exe",
            "node/LICENSE",
            "engine-helper/package.json",
            "engine-helper/dist/main.js",
            "engine-helper/node_modules/",
            "forge-helper/package.json",
            "forge-helper/dist/main.js",
            "forge-helper/node_modules/",
            "browser-helper/package.json",
            "browser-helper/dist/main.js",
            "browser-helper/node_modules/",
            "hc.exe",
            "conpty/conpty.dll",
            "conpty/x64/OpenConsole.exe",
            "herdr-core/LICENSE",
            "herdr-core/THIRD-PARTY-NOTICES/",
            "cua-driver.exe",
            "cua-cursor-theme.exe",
            "cua-driver-uia.exe",
        ];
        for arch in ["x86_64", "aarch64"] {
            let mut expected = windows_expected.clone();
            if arch == "x86_64" {
                expected.extend([
                    "speech-helper/package.json",
                    "speech-helper/dist/main.js",
                    "speech-helper/node_modules/",
                ]);
            }
            assert_eq!(required_entries("windows", arch).unwrap(), expected);
        }

        let macos_expected = vec![
            "goat2-host",
            "goat2",
            "goat2-acp-mcp-bridge",
            "goat2-screen-cell",
            "goat2-pen",
            "LICENSE",
            "NOTICE",
            "runtime-manifest.json",
            "release-public-key.pem",
            "node/bin/node",
            "node/LICENSE",
            "engine-helper/package.json",
            "engine-helper/dist/main.js",
            "engine-helper/node_modules/",
            "forge-helper/package.json",
            "forge-helper/dist/main.js",
            "forge-helper/node_modules/",
            "browser-helper/package.json",
            "browser-helper/dist/main.js",
            "browser-helper/node_modules/",
            "hc",
            "herdr-core/LICENSE",
            "herdr-core/THIRD-PARTY-NOTICES",
        ];
        let mut macos_expected = macos_expected;
        macos_expected.extend([
            "speech-helper/package.json",
            "speech-helper/dist/main.js",
            "speech-helper/node_modules/",
        ]);
        assert_eq!(
            required_entries("macos", "aarch64").unwrap(),
            macos_expected
        );
    }

    #[test]
    fn write_test_server_pieces_satisfies_check_required_here() {
        let dir = tempfile::tempdir().unwrap();
        let host = if cfg!(windows) {
            "goat2-host.exe"
        } else {
            "goat2-host"
        };
        fs::write(dir.path().join(host), b"#!/bin/sh\nexit 0\n").unwrap();
        let top = write_test_server_pieces(dir.path()).unwrap();
        assert!(!top.is_empty());
        if let Some(entries) = required_entries_here() {
            check_required(dir.path(), &entries).unwrap();
        }
    }

    #[cfg(unix)]
    #[test]
    fn trees_compare_names_kinds_bytes_and_links_both_ways() {
        let dir = tempfile::tempdir().unwrap();
        let (a, b) = (dir.path().join("a"), dir.path().join("b"));
        for root in [&a, &b] {
            fs::create_dir_all(root.join("x/y")).unwrap();
            fs::write(root.join("x/y/f"), b"same").unwrap();
            std::os::unix::fs::symlink("goat2-host", root.join("goat2")).unwrap();
        }
        assert_eq!(first_difference(&a, &b).unwrap(), None);
        fs::write(b.join("x/y/f"), b"diff").unwrap();
        assert_eq!(first_difference(&a, &b).unwrap(), Some("x/y/f".into()));
        fs::write(b.join("x/y/f"), b"same").unwrap();
        fs::write(b.join("x/extra"), b"").unwrap();
        assert_eq!(first_difference(&a, &b).unwrap(), Some("x/extra".into()));
        assert_eq!(first_difference(&b, &a).unwrap(), Some("x/extra".into()));
        fs::remove_file(b.join("x/extra")).unwrap();
        fs::remove_file(b.join("goat2")).unwrap();
        std::os::unix::fs::symlink("other", b.join("goat2")).unwrap();
        assert_eq!(first_difference(&a, &b).unwrap(), Some("goat2".into()));
        fs::remove_file(b.join("goat2")).unwrap();
        fs::create_dir(b.join("goat2")).unwrap();
        assert_eq!(first_difference(&a, &b).unwrap(), Some("goat2".into()));
    }

    #[cfg(unix)]
    #[test]
    fn copy_tree_refuses_links() {
        let dir = tempfile::tempdir().unwrap();
        let (from, to) = (dir.path().join("from"), dir.path().join("to"));
        fs::create_dir_all(from.join("d")).unwrap();
        fs::create_dir_all(&to).unwrap();
        std::os::unix::fs::symlink("/etc/passwd", from.join("d/l")).unwrap();
        assert!(copy_tree(&from, &to).is_err());
    }
}
